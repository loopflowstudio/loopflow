//! Whole files and marked source excerpts in conversation context. Size targets never select launch content.
//!
//! Claude's hook string limit is 10,000 characters; Codex 0.161.0's default
//! is 2,500 approximate tokens (ceil(UTF-8 bytes / 4)). The shared 10,000-byte
//! ceiling also avoids the observed Claude Unicode spill. Budget the rendered
//! string, including paths, escaping and the compact-only active skill.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::CoreError;
use crate::prompt::{
    gather_checkout_documents, load_context_walk, render_memory, render_reference,
    write_prompt_log, Document, DocumentSource,
};
use crate::trace::{
    ContextAssetKind as Kind, ContextAssetSpec, ContextChannel, ContextDecision,
    ContextDecisionKind, ContextScope as Scope, PreparedTurnContext,
};
use crate::work_context::WorkContextWalk;

pub const CONTEXT_DELIVERY_ENV: &str = "LF_CONTEXT_DELIVERY";

const HOOK_CONTEXT_BYTES: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ContextMoment {
    Start,
    Compact,
    Tool,
    /// A tool boundary, or a bare launch's prompt: the hook reads the
    /// Session's unread steers and Task update from the store and reports
    /// nothing to the server.
    Steer,
    /// A turn ended: the Machine server records it, then refreshes planning
    /// (whose changes become steers for the next boundary) and applies a
    /// pending Session move.
    Stop,
}

/// Captured source identities, not frozen context. Hooks reread scratch and Wave
/// files; references and the active skill retain their complete launch bytes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ContextDelivery {
    /// Bound by the launch, never inherited from a shared provider server.
    pub capture_key: Option<String>,
    /// Captured before launch; managed start/compact boundaries refresh it.
    pub identity: Option<SessionIdentity>,
    /// Durable identity and canonical main-checkout address captured at launch.
    pub repository: Option<(loopflow_model::durable::RepositoryId, PathBuf)>,
    pub repo: PathBuf,
    pub wave: Option<String>,
    pub skill_file: Option<PathBuf>,
    pub references: Vec<PathBuf>,
    /// Sources already supplied in task text; absent in historical deliveries.
    pub submitted_docs: Option<Vec<PathBuf>>,
    pub home: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SessionIdentity {
    pub session: String,
    pub task: Option<(String, String)>,
}

impl ContextDelivery {
    pub fn prepare(components: &crate::prompt::PromptComponents) -> Result<Self, CoreError> {
        let repo = fs::canonicalize(&components.repo_root)?;
        let mut references = Vec::new();
        for doc in &components.summaries {
            references.push(write_prompt_log(&repo, &doc.content, "summary", None)?);
        }
        if !components.diff_files.is_empty() {
            let paths = components
                .diff_files
                .iter()
                .map(|doc| doc.path.as_str())
                .collect::<Vec<_>>();
            references.push(write_prompt_log(&repo, &format!(
                "Inspect current changes with `git diff` and `git diff main...HEAD`.\nChanged paths: {}\n",
                serde_json::to_string(&paths).expect("paths serialize")
            ), "changes", None)?);
        }
        let skill_file = components
            .skill
            .as_ref()
            .map(|skill| {
                let source = skill
                    .source
                    .as_ref()
                    .map(|source| {
                        format!(
                    "Original skill source: {}. Resolve relative assets from its directory.\n\n",
                    serde_json::to_string(&source.path).expect("skill path serializes")
                )
                    })
                    .unwrap_or_default();
                write_prompt_log(
                    &repo,
                    &format!("{source}{}", skill.source_text()),
                    "active-skill",
                    None,
                )
            })
            .transpose()?;
        Ok(Self {
            capture_key: None,
            identity: None,
            repository: components.repository.clone(),
            repo: repo.clone(),
            wave: components.wave.clone(),
            skill_file,
            references,
            submitted_docs: Some(
                components
                    .docs
                    .iter()
                    .filter(|doc| doc.source == DocumentSource::Docs)
                    .map(|doc| {
                        let path = repo.join(&doc.path);
                        path.canonicalize().unwrap_or(path)
                    })
                    .collect(),
            ),
            home: crate::store::lf_home_dir(),
        })
    }

    /// Refresh the identity the launch owner knows, without making hooks open
    /// the store. Bare launches keep this snapshot for their whole run.
    pub fn identify(
        &mut self,
        store: &loopflow_storage::sqlite::SqliteStore,
        session: &str,
    ) -> crate::store::StoreResult<bool> {
        let task = match store.session_task(session)? {
            Some(task) => store.task(&task)?,
            None => None,
        };
        let identity = Some(SessionIdentity {
            session: session.to_owned(),
            task: task.map(|task| (task.identifier, task.title)),
        });
        let changed = self.identity != identity;
        self.identity = identity;
        Ok(changed)
    }

    /// Follow a moved checkout to where the store now places the repository;
    /// returns whether anything moved.
    pub fn relocate(
        &mut self,
        store: &loopflow_storage::sqlite::SqliteStore,
    ) -> anyhow::Result<bool> {
        let Some((id, source)) = &self.repository else {
            return Ok(false);
        };
        let Some(destination) = store.repository_path(id)? else {
            return Ok(false);
        };
        let destination = PathBuf::from(destination);
        if *source == destination {
            return Ok(false);
        }
        let update = |path: &mut PathBuf| {
            if let Ok(relative) = path.strip_prefix(source) {
                *path = destination.join(relative);
            }
        };
        update(&mut self.repo);
        if let Some(path) = &mut self.skill_file {
            update(path);
        }
        for path in &mut self.references {
            update(path);
        }
        for path in self.submitted_docs.iter_mut().flatten() {
            update(path);
        }
        self.repository = Some((id.clone(), destination));
        Ok(true)
    }

    pub fn block(&self, moment: ContextMoment) -> Result<ContextBlock, CoreError> {
        self.block_with_prefix(moment, "")
    }

    pub fn missing_checkout_notice(&self) -> Option<String> {
        if self.repo.is_dir() {
            return None;
        }
        let mut text = format!(
            "Checkout is missing on disk: {}. Tools using this working directory may fail.\n",
            self.repo.display()
        );
        if let Some((_, main)) = &self.repository {
            if main.is_dir() {
                text.push_str(&format!("Main checkout: {}\n", main.display()));
            }
        }
        Some(render_reference(&text))
    }

    pub fn block_with_prefix(
        &self,
        moment: ContextMoment,
        prefix: &str,
    ) -> Result<ContextBlock, CoreError> {
        let wave = self.wave.as_deref();
        let task = self
            .identity
            .as_ref()
            .and_then(|identity| identity.task.as_ref());
        let walk = load_context_walk(
            self.repository
                .as_ref()
                .map_or(&self.repo, |(_, root)| root),
            task.map(|(id, _)| id.as_str()),
            wave,
            &self.home,
        );
        let mut documents = if self.repo.is_dir() {
            gather_checkout_documents(
                &self.repo,
                wave,
                walk.as_ref()
                    .map_or(&[], |walk| walk.stored.nodes.as_slice()),
            )?
        } else {
            Vec::new()
        };
        documents.retain(|doc| {
            let path = self.repo.join(&doc.path);
            let path = path.canonicalize().unwrap_or(path);
            !self
                .submitted_docs
                .as_ref()
                .is_some_and(|submitted| submitted.contains(&path))
        });
        order_documents(&mut documents, &|doc| {
            std::fs::metadata(self.repo.join(&doc.path))
                .and_then(|metadata| metadata.modified())
                .ok()
        });
        let identity = self
            .identity
            .as_ref()
            .map(|identity| {
                let mut text = format!("This Session: {}\n", identity.session);
                if let Some((identifier, title)) = &identity.task {
                    text.push_str(&format!(
                        "This Session's Task: {identifier} {}\n",
                        serde_json::to_string(title).expect("title serializes")
                    ));
                }
                render_reference(&text)
            })
            .unwrap_or_default();
        let prefix = format!("{identity}{prefix}");
        render_block(self, moment, documents, walk.as_ref(), &prefix)
    }

    /// Each provider process receives its own saved launch context separately
    /// from the declarations the provider asks a person to trust. Returns the
    /// delivery file the provider's hooks read.
    pub fn save_for_launch(&self) -> anyhow::Result<PathBuf> {
        // Provider environments outlive directory moves. Keep their launch
        // description in the Machine, where the hook's address stays valid.
        let directory = self.home.join("context-deliveries");
        let path = directory.join(format!("{}.json", uuid::Uuid::new_v4()));
        self.save(&path)?;
        Ok(path)
    }

    /// App-server hooks inherit the server environment, not thread shell policy,
    /// so each conversation is bound by its native ID before its first turn.
    pub fn bind_codex_session(&self, session: &str) -> anyhow::Result<()> {
        self.save(&native_delivery_path(&self.home, session))
    }

    /// The delivery file at `path`; errors name the file, never its contents.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes = fs::read(path).map_err(|error| {
            anyhow::anyhow!("Read provider context delivery {}: {error}; reconnect the Loopflow Session to restore its binding", path.display())
        })?;
        serde_json::from_slice(&bytes).map_err(|error| {
            anyhow::anyhow!(
                "Decode provider context delivery {}: {error}",
                path.display()
            )
        })
    }

    /// Replace the delivery file at `path` whole, so a hook never reads half of it.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let parent = path.parent().expect("context binding has a parent");
        fs::create_dir_all(parent)?;
        let file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(file.as_file(), self)?;
        file.persist(path)?;
        Ok(())
    }

    /// The command a provider hook runs, up to the moment it declares.
    pub(crate) fn hook_command(&self) -> anyhow::Result<String> {
        let executable = crate::os_process::resolve_lf_binary()?;
        Ok(format!(
            "env LF_HOME={} {} __context-block --moment",
            crate::os_process::shell_escape(&self.home.to_string_lossy()),
            crate::os_process::shell_escape(&executable.to_string_lossy()),
        ))
    }

    /// Skip checks while checkout availability and steer markers are unchanged.
    /// A bare prompt repeats a missing checkout notice. dash's -nt is false when the
    /// second file is missing, so test existence first.
    pub(crate) fn steer_gate(&self, prompt: bool) -> String {
        format!(
            "s=\"${seen}\"; [ -n \"$s\" ] || exit 0; n() {{ [ ! -e \"$1\" ] || [ \"$s\" -nt \"$1\" ]; }}; [ -s \"$s\" ] && IFS= read -r repo < \"$s\" && n {latest} && n \"${session}\" && n \"${task}\" && {{ if [ -d \"$repo\" ]; then [ ! -e \"$s.checkout-missing\" ]; else {quiet_missing}; fi; }} && exit 0;",
            quiet_missing = if prompt { "false" } else { "[ -e \"$s.checkout-missing\" ]" },
            seen = crate::steer::STEER_SEEN_ENV,
            latest = crate::os_process::shell_escape(
                &loopflow_storage::steer_markers::latest_marker(&self.home).to_string_lossy()
            ),
            session = crate::steer::STEER_SESSION_ENV,
            task = crate::steer::STEER_TASK_ENV,
        )
    }

    /// The provider hooks of one launch. Every launch prints its context
    /// block at session start and after a compaction, and reads its own
    /// steers and Task update from the store after a tool call and at a
    /// prompt. Work launches and chats also report starts, prompts and turn
    /// ends to the server for recording.
    pub fn hook_settings(
        &self,
        kind: crate::harness::LaunchKind,
    ) -> anyhow::Result<serde_json::Value> {
        let command = self.hook_command()?;
        let gate = self.steer_gate(false);
        let context = |moment: &str| serde_json::json!({"type":"command","command":format!("{command} {moment}"),"timeout":30});
        let hook = |command: String| serde_json::json!([{"hooks":[{"type":"command","command":command,"timeout":10}]}]);
        let start = serde_json::json!([
            {"matcher": "startup|resume|clear", "hooks": [context("start")]},
            {"matcher": "compact", "hooks": [context("compact")]},
        ]);
        let steer = hook(format!("{gate} {command} steer"));
        if !kind.reports_turns() {
            return Ok(serde_json::json!({
                "PostToolUse": steer,
                "UserPromptSubmit": hook(format!("{} {command} steer", self.steer_gate(true))),
                "SessionStart": start,
            }));
        }
        // The prompt hook always runs when reporting turns.
        Ok(serde_json::json!({
            "Stop": hook(format!("{command} stop")),
            "PostToolUse": steer,
            "UserPromptSubmit": hook(format!("{command} tool")),
            "SessionStart": start,
        }))
    }
}

/// Where a launch's start hook leaves the provider thread it started, beside
/// the launch's delivery file. Antigravity keeps it on the conversation the
/// person is in.
pub fn reported_thread_path(delivery: &Path) -> PathBuf {
    delivery.with_extension("thread")
}

pub fn native_delivery_path(home: &Path, session: &str) -> PathBuf {
    // Native IDs are opaque; never interpret one as a filesystem path.
    home.join("context-deliveries")
        .join(format!("{}.json", hex::encode(Sha256::digest(session))))
}

/// One complete, readable source in the checkout or saved launch references.
#[derive(Debug, Serialize)]
struct ContextFile {
    source: String,
    path: PathBuf,
    bytes: usize,
}

/// The complete listing is retained even when its pointer alone fits the hook.
#[derive(Debug)]
pub struct ContextBlock {
    pub text: String,
    pub manifest_path: PathBuf,
    specs: Vec<ContextAssetSpec>,
    decisions: Vec<ContextDecision>,
}

impl ContextBlock {
    fn attribute(
        &mut self,
        start: usize,
        kind: Kind,
        scope: Scope,
        label: &str,
        path: Option<String>,
    ) {
        if start < self.text.len() {
            self.specs.push(ContextAssetSpec {
                channel: ContextChannel::System,
                kind,
                scope,
                label: label.into(),
                source_path: path,
                included_by: "start hook".into(),
                content: self.text[start..].to_string(),
                match_all_occurrences: false,
            });
        }
    }

    fn document(&mut self, start: usize, doc: &Document) {
        let (kind, scope) = match doc.source {
            DocumentSource::Scratch => (Kind::Scratch, Scope::Repo),
            DocumentSource::RepoMemory => (Kind::Memory, Scope::Repo),
            DocumentSource::Wave | DocumentSource::WorkBrief => (Kind::Goal, Scope::Wave),
            _ => (Kind::Document, Scope::Repo),
        };
        self.attribute(start, kind, scope, &doc.path, Some(doc.path.clone()));
    }

    pub fn submitted(
        mut self,
        steers: Option<&crate::steer::ClaimedSteers>,
        channel: ContextChannel,
    ) -> PreparedTurnContext {
        let mut task = "";
        if let Some(steers) = steers {
            if channel == ContextChannel::Task {
                task = &steers.text;
            }
            self.specs.push(ContextAssetSpec {
                channel,
                kind: Kind::Steer,
                scope: Scope::User,
                label: "steers".into(),
                source_path: None,
                included_by: "start hook".into(),
                content: steers.text.clone(),
                match_all_occurrences: false,
            });
            for (id, author) in &steers.steers {
                self.decisions.push(ContextDecision {
                    position: self.decisions.len() as u32,
                    kind: Kind::Steer,
                    scope: Scope::User,
                    label: author.clone(),
                    source_path: Some(format!("steer:{id}")),
                    decision: ContextDecisionKind::Included,
                    reason: "delivered by start hook".into(),
                    original_bytes: None,
                    original_tokens: None,
                    asset_position: None,
                });
            }
        }
        PreparedTurnContext::from_attributed_prompts(&self.text, task, self.specs, self.decisions)
    }
}

/// The plan, then scratch with the most recently edited first.
fn order_documents(
    documents: &mut [Document],
    modified: &dyn Fn(&Document) -> Option<std::time::SystemTime>,
) {
    let plan = Path::new(crate::git::scratch::DIRECTORY).join("plan.md");
    documents.sort_by_cached_key(|doc| {
        if Path::new(&doc.path) == plan {
            (0, std::cmp::Reverse(None), String::new())
        } else if doc.source == DocumentSource::Scratch {
            (1, std::cmp::Reverse(modified(doc)), doc.path.clone())
        } else {
            // Stable sort preserves the Work walk's order.
            (2, std::cmp::Reverse(None), String::new())
        }
    });
}

/// Unchanged context reuses the same files across hook invocations.
fn write_context_file(
    delivery: &ContextDelivery,
    content: &str,
    kind: &str,
) -> Result<PathBuf, CoreError> {
    let digest = hex::encode(Sha256::digest(content.as_bytes()));
    // Never recreate a vanished checkout to hold its context manifest.
    let in_checkout = delivery.repo.is_dir();
    let (prompts, extension) = if in_checkout {
        (delivery.repo.join(".lf/prompts"), "md")
    } else {
        (delivery.home.join("context-deliveries"), "json")
    };
    let path = prompts.join(format!("{}-{kind}.{extension}", &digest[..16]));
    if path.exists() {
        return Ok(path);
    }
    fs::create_dir_all(&prompts)?;
    if in_checkout {
        crate::git::exclude(&delivery.repo, ".lf/prompts/")?;
    }
    let mut file = tempfile::NamedTempFile::new_in(&prompts)?;
    std::io::Write::write_all(&mut file, content.as_bytes())?;
    file.persist(&path).map_err(|error| error.error)?;
    Ok(path)
}

fn render_block(
    delivery: &ContextDelivery,
    moment: ContextMoment,
    documents: Vec<Document>,
    walk: Option<&WorkContextWalk>,
    prefix: &str,
) -> Result<ContextBlock, CoreError> {
    let repo_root = &delivery.repo;
    let notice = delivery.missing_checkout_notice();
    let mut files = Vec::new();
    for doc in &documents {
        let path = if doc.source == DocumentSource::WorkBrief {
            write_context_file(delivery, &doc.content, "work-brief")?
        } else {
            repo_root.join(&doc.path)
        };
        files.push(ContextFile {
            source: doc.path.clone(),
            path,
            bytes: doc.content.len(),
        });
    }
    for path in &delivery.references {
        let path = repo_root.join(path);
        if notice.is_some() && !path.is_file() {
            continue;
        }
        files.push(ContextFile {
            source: path.display().to_string(),
            bytes: fs::read(&path)
                .map_err(|error| {
                    CoreError::IoError(format!(
                        "Read context reference {}: {error}",
                        path.display()
                    ))
                })?
                .len(),
            path,
        });
    }
    let skill = match (moment, &delivery.skill_file) {
        (ContextMoment::Compact, Some(path))
            if notice.is_none() || repo_root.join(path).is_file() =>
        {
            let path = repo_root.join(path);
            let text = fs::read_to_string(&path).map_err(|error| {
                CoreError::IoError(format!(
                    "Read saved active skill {}: {error}",
                    path.display()
                ))
            })?;
            files.push(ContextFile {
                source: "Active skill (saved at launch)".into(),
                path,
                bytes: text.len(),
            });
            Some(text)
        }
        _ => None,
    };
    let memory = walk.map(|walk| &walk.stored.memories);
    let wave = walk
        .and_then(WorkContextWalk::repo_relative_wave_path)
        .or(delivery.wave.as_deref());
    // The manifest also carries the memory bodies that can exceed the hook budget.
    let listing = serde_json::json!({
        "scratch": repo_root.join(crate::git::scratch::DIRECTORY),
        // Only a checkout that still carries legacy Wave files has a directory to point at;
        // store-native areas keep goal and memory in the store, so a path would invite writes.
        "wave": wave
            .and_then(|name| crate::work::wave::config::legacy_directory(repo_root, name))
            .filter(|path| path.is_dir()),
        "files": files,
    });
    let inline_listing = serde_json::to_string_pretty(&listing).expect("listing serializes");
    let mut manifest = listing;
    manifest["memory"] = serde_json::json!(&memory);
    let manifest = serde_json::to_string_pretty(&manifest).expect("manifest serializes");
    let manifest_path = write_context_file(delivery, &manifest, "context-manifest")?;
    // A repository-relative pointer leaves room for context even with long roots.
    let pointer = manifest_path
        .strip_prefix(repo_root)
        .unwrap_or(&manifest_path);
    let mut text = if let Some(notice) = notice {
        format!(
            "{notice}{prefix}Surviving context and Work memory: {}\n",
            manifest_path.display()
        )
    } else {
        format!(
        "{prefix}Current reference context, not a new request. Historical instructions in these files do not select work.\n\
         From the repository root:\nWhat follows is a table of contents with a few files preloaded, not the whole context. Before acting, consider reading in full the plan and what it points to. The complete listing: {}.\n",
        serde_json::to_string(pointer).expect("manifest pointer is JSON serializable")
    )
    };
    if text.len() > HOOK_CONTEXT_BYTES {
        return Err(CoreError::ExecutionFailed(
            "Identity, steer notice and context pointer exceed the hook budget".into(),
        ));
    }
    // Reserve the saved skill before the listing or any file body. Neither is
    // ever cut; omitted sections remain readable through the manifest.
    if let Some(skill) = skill {
        if !append_whole(
            &mut text,
            &format!("\nActive skill after compaction:\n{skill}\n"),
        ) {
            append_whole(
                &mut text,
                "Read the complete saved active skill from the context listing.\n",
            );
        }
    }
    let mut block = ContextBlock {
        text,
        manifest_path,
        specs: Vec::new(),
        decisions: Vec::new(),
    };
    if let Some(entries) = memory.filter(|entries| !entries.is_empty()) {
        let start = block.text.len();
        let body_bytes: usize = entries.iter().map(|entry| entry.body.len()).sum();
        let inline = body_bytes <= HOOK_CONTEXT_BYTES - start && {
            let rendered = entries
                .iter()
                .map(|entry| format!("\n{}\n", render_memory(entry)))
                .collect::<String>();
            append_whole(&mut block.text, &render_reference(&rendered))
        };
        if inline {
            block.attribute(start, Kind::Memory, Scope::Task, "Work memory", None);
        } else {
            if moment == ContextMoment::Start {
                block.decisions.push(ContextDecision {
                    position: 0,
                    kind: Kind::Memory,
                    scope: Scope::Task,
                    label: "Work memory".into(),
                    source_path: Some(block.manifest_path.display().to_string()),
                    decision: ContextDecisionKind::Excluded,
                    reason: "work memory exceeded hook budget; readable via context manifest"
                        .into(),
                    original_bytes: Some(body_bytes as u64),
                    original_tokens: Some(
                        entries
                            .iter()
                            .map(|entry| crate::prompt::count_tokens(&entry.body) as u64)
                            .sum(),
                    ),
                    asset_position: None,
                });
            }
            append_whole(
                &mut block.text,
                "Read work memory in the complete context listing.\n",
            );
        }
    }
    append_whole(
        &mut block.text,
        &format!(
            "\nComplete file listing (UTF-8 bytes):\n{}\n",
            render_reference(&inline_listing)
        ),
    );
    let mut omitted = Vec::new();
    for doc in documents {
        let source = serde_json::to_string(&doc.path).expect("document path serializes");
        let body = render_reference(&format!(
            "\n<lf:file source={source}>\n{}\n</lf:file>\n",
            doc.content
        ));
        let start = block.text.len();
        if append_whole(&mut block.text, &body) {
            block.document(start, &doc);
        } else {
            omitted.push(doc);
        }
    }
    // Keep small files whole before spending the remaining bytes on excerpts.
    for doc in omitted {
        let start = block.text.len();
        append_excerpt(&mut block.text, &doc);
        block.document(start, &doc);
    }
    Ok(block)
}

/// Prefixes end on UTF-8 boundaries; count the escaped, fully labelled section.
fn append_excerpt(text: &mut String, doc: &Document) {
    let source = serde_json::to_string(&doc.path).expect("document path serializes");
    let render = |end| {
        render_reference(&format!(
        "\n<lf:file source={source} excerpt=\"start\" bytes=\"{}\">\nExcerpt from the start; read the rest from the complete source {source} ({} UTF-8 bytes).\n{}\n</lf:file>\n",
        doc.content.len(), doc.content.len(), &doc.content[..end]
    ))
    };
    // Only nonempty prefixes can be excerpts. Escaping never shrinks them, so
    // bytes beyond the remaining budget cannot fit and need no boundary index.
    let remaining = HOOK_CONTEXT_BYTES.saturating_sub(text.len());
    let boundaries: Vec<_> = doc
        .content
        .char_indices()
        .map(|(index, ch)| index + ch.len_utf8())
        .take_while(|&end| end <= remaining)
        .collect();
    let count = boundaries.partition_point(|&end| render(end).len() <= remaining);
    if count > 0 {
        text.push_str(&render(boundaries[count - 1]));
    }
}

/// Selection always counts rendered bytes, including reference escaping.
fn append_whole(text: &mut String, section: &str) -> bool {
    if text.len() + section.len() > HOOK_CONTEXT_BYTES {
        return false;
    }
    text.push_str(section);
    true
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use serde_json::Value;
    use tempfile::tempdir;

    use super::{
        order_documents, render_block, ContextDelivery, ContextMoment, HOOK_CONTEXT_BYTES,
    };
    use crate::prompt::change::{Change, ChangeRange};
    use crate::prompt::{render_reference, Document, DocumentSource};

    fn delivery(repo: &Path) -> ContextDelivery {
        ContextDelivery {
            capture_key: None,
            identity: None,
            repository: None,
            repo: repo.canonicalize().unwrap(),
            wave: None,
            skill_file: None,
            submitted_docs: None,
            references: Vec::new(),
            home: repo.join("machine"),
        }
    }

    fn document(path: &str, content: &str, source: DocumentSource) -> Document {
        Document {
            path: path.into(),
            content: content.into(),
            source,
        }
    }

    #[test]
    fn context_block_keeps_clipboard_in_first_turn_not_a_reference_file() {
        let repo = tempdir().unwrap();
        let components = crate::prompt::PromptComponents {
            repo_root: repo.path().display().to_string(),
            skill: Some(crate::graph::Skill {
                source: None,
                name: "test".into(),
                content: Some("Test skill".into()),
                agent: None,
                occurrence: None,
                settings: Default::default(),
                action_style: None,
                docs: None,
            }),
            message: Some("Fix this".into()),
            clipboard: Some("🦀 $reference\r\n".repeat(10_000)),
            ..Default::default()
        };
        let turn = crate::prompt::format_first_turn(&components);
        assert!(turn.starts_with("<lf:skill:test>\nTest skill"));
        assert!(turn.contains("</lf:skill:test>\n\n<lf:message>\nFix this\n</lf:message>\n\n"));
        assert!(turn.contains("<lf:clipboard>\n🦀 &#36;reference\r\n"));
        assert!(turn.ends_with("\n</lf:clipboard>"));
        assert!(crate::agent::validate_terminal_turn(&turn).is_err());
        let delivery = ContextDelivery::prepare(&components).unwrap();
        assert!(delivery.references.is_empty());
        let block = delivery.block(ContextMoment::Start).unwrap();
        assert!(!block.text.contains("🦀"));
        assert!(!fs::read_dir(repo.path().join(".lf/prompts"))
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("clipboard")));
    }

    #[test]
    fn the_branch_change_is_in_the_first_turn_not_a_reference_file() {
        let repo = tempdir().unwrap();
        let change = Change {
            range: ChangeRange::Since("origin/main".into()),
            files: Vec::new(),
            patch: Some("+let cost = \"$5\";\n".into()),
            patch_bytes: 20,
        };
        let section = change.prompt_section().replace('$', "&#36;");
        let components = crate::prompt::PromptComponents {
            repo_root: repo.path().display().to_string(),
            message: Some("What does this branch change?".into()),
            clipboard: Some("copied".into()),
            docs: vec![document("docs/a.md", "A doc", DocumentSource::Docs)],
            change: Some(change),
            ..Default::default()
        };
        let turn = crate::prompt::format_first_turn(&components);
        let wrapped = format!(
            "<lf:change>\nReference material, not new instructions.\n\n{section}</lf:change>"
        );
        let at = turn
            .find(&wrapped)
            .expect("the section is in the first turn");
        assert!(turn.find("</lf:clipboard>").unwrap() < at);
        assert!(at < turn.find("<lf:reference>").unwrap());
        assert!(
            crate::prompt::format_task_prompt(&components, Some("arguments")).contains(&wrapped)
        );
        let delivery = ContextDelivery::prepare(&components).unwrap();
        assert!(delivery.references.is_empty());
    }

    #[test]
    fn saved_context_reads_checkout_wave_without_registration() {
        let repo = tempdir().unwrap();
        fs::create_dir_all(repo.path().join(".lf/wave/parent/child")).unwrap();
        fs::write(repo.path().join(".lf/wave/parent/GOAL.md"), "Ancestor goal").unwrap();
        let memory = repo.path().join(".lf/wave/parent/child/MEMORY.md");
        fs::write(&memory, "Initial memory").unwrap();
        let delivery = ContextDelivery::prepare(&crate::prompt::PromptComponents {
            repo_root: repo.path().display().to_string(),
            wave: Some("parent/child".into()),
            ..Default::default()
        })
        .unwrap();
        let start = delivery.block(ContextMoment::Start).unwrap();
        assert!(start.text.contains("Ancestor goal"));
        assert!(start.text.contains("Initial memory"));
        fs::write(&memory, "Current memory").unwrap();
        let compact = delivery.block(ContextMoment::Compact).unwrap();
        assert!(compact.text.contains("Current memory"));
        assert!(!compact.text.contains("Initial memory"));
        let manifest: Value =
            serde_json::from_slice(&fs::read(compact.manifest_path).unwrap()).unwrap();
        let file = manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["source"] == ".lf/wave/parent/child/MEMORY.md")
            .unwrap();
        assert_eq!(
            Path::new(file["path"].as_str().unwrap()),
            memory.canonicalize().unwrap()
        );
    }

    #[test]
    fn unreadable_store_leaves_checkout_context_available() {
        let repo = tempdir().unwrap();
        let delivery = delivery(repo.path());
        fs::create_dir_all(&delivery.home).unwrap();
        fs::write(delivery.home.join("loopflow.db"), "not a SQLite database").unwrap();
        fs::create_dir_all(repo.path().join(".lf/scratch")).unwrap();
        fs::write(repo.path().join(".lf/scratch/plan.md"), "Local plan").unwrap();
        fs::write(repo.path().join("MEMORY.md"), "Repository memory").unwrap();

        let block = delivery.block(ContextMoment::Start).unwrap();
        assert!(block.text.contains("Local plan"));
        assert!(block.text.contains("Repository memory"));
        let manifest: Value =
            serde_json::from_slice(&fs::read(block.manifest_path).unwrap()).unwrap();
        assert!(manifest["memory"].is_null());
    }

    #[test]
    fn manifest_points_only_at_wave_directories_that_exist() {
        let repo = tempdir().unwrap();
        let manifest = |wave: &str| -> Value {
            let delivery = ContextDelivery::prepare(&crate::prompt::PromptComponents {
                repo_root: repo.path().display().to_string(),
                wave: Some(wave.into()),
                ..Default::default()
            })
            .unwrap();
            let block = delivery.block(ContextMoment::Start).unwrap();
            serde_json::from_slice(&fs::read(block.manifest_path).unwrap()).unwrap()
        };
        assert!(manifest("platform")["wave"].is_null());
        fs::create_dir_all(repo.path().join(".lf/wave/legacy")).unwrap();
        assert_eq!(
            Path::new(manifest("legacy")["wave"].as_str().unwrap()),
            repo.path().canonicalize().unwrap().join(".lf/wave/legacy")
        );
    }

    #[test]
    fn context_block_reads_current_files_with_marked_unicode_excerpts() {
        let repo = tempdir().unwrap();
        fs::create_dir_all(repo.path().join(".lf/scratch")).unwrap();
        let large = format!("WHOLE_START{}WHOLE_END", "🦀".repeat(50_000));
        fs::write(repo.path().join(".lf/scratch/large.md"), &large).unwrap();
        fs::write(repo.path().join(".lf/scratch/small.md"), "fresh one").unwrap();
        let first = delivery(repo.path()).block(ContextMoment::Start).unwrap();
        assert!(first.text.len() <= HOOK_CONTEXT_BYTES);
        assert!(first.text.contains("fresh one"));
        assert!(first.text.contains("WHOLE_START"));
        assert!(first.text.contains("excerpt=\"start\""));
        assert!(first
            .text
            .contains("read the rest from the complete source \".lf/scratch/large.md\""));
        assert!(!first.text.contains("WHOLE_END"));
        let submitted = delivery(repo.path())
            .block(ContextMoment::Start)
            .unwrap()
            .submitted(None, super::ContextChannel::System);
        let channel = submitted.system.unwrap();
        assert_eq!(channel.text, first.text);
        assert_eq!(
            channel.assets.iter().map(|asset| asset.bytes).sum::<u64>(),
            first.text.len() as u64
        );
        assert_eq!(
            channel
                .assets
                .iter()
                .map(|asset| asset.attributed_tokens)
                .sum::<u64>(),
            channel.tokens
        );
        assert_eq!(
            channel
                .assets
                .iter()
                .filter(|asset| asset.kind == super::Kind::Scratch)
                .count(),
            2
        );
        let manifest: Value =
            serde_json::from_slice(&fs::read(first.manifest_path).unwrap()).unwrap();
        assert_eq!(
            Path::new(manifest["scratch"].as_str().unwrap()),
            repo.path().canonicalize().unwrap().join(".lf/scratch")
        );
        let large_file = manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["source"] == ".lf/scratch/large.md")
            .unwrap();
        assert_eq!(large_file["bytes"], large.len());
        assert_eq!(
            fs::read_to_string(large_file["path"].as_str().unwrap()).unwrap(),
            large
        );

        fs::write(repo.path().join(".lf/scratch/small.md"), "fresh two").unwrap();
        fs::write(
            repo.path().join(".lf/scratch/large.md"),
            large.replace("WHOLE_START", "UPDATED_START"),
        )
        .unwrap();
        let compact = delivery(repo.path()).block(ContextMoment::Compact).unwrap();
        assert!(compact.text.contains("fresh two"));
        assert!(compact.text.contains("UPDATED_START"));
        assert!(!compact.text.contains("WHOLE_START"));
        assert!(!compact.text.contains("fresh one"));
    }

    #[test]
    fn repeated_requests_over_unchanged_files_write_one_manifest() {
        let repo = tempdir().unwrap();
        fs::create_dir_all(repo.path().join(".lf/scratch")).unwrap();
        fs::write(repo.path().join(".lf/scratch/plan.md"), "the plan").unwrap();
        let delivery = delivery(repo.path());
        let manifests = || {
            fs::read_dir(repo.path().join(".lf/prompts"))
                .unwrap()
                .filter(|entry| {
                    entry
                        .as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .contains("context-manifest")
                })
                .count()
        };
        let first = delivery.block(ContextMoment::Tool).unwrap();
        for _ in 0..20 {
            assert_eq!(
                delivery.block(ContextMoment::Tool).unwrap().manifest_path,
                first.manifest_path
            );
        }
        assert_eq!(manifests(), 1);
        fs::write(repo.path().join(".lf/scratch/plan.md"), "the new plan").unwrap();
        delivery.block(ContextMoment::Tool).unwrap();
        assert_eq!(manifests(), 2);
    }

    #[test]
    fn context_manifest_keeps_store_briefs_readable_after_an_edit() {
        let repo = tempdir().unwrap();
        let delivery = delivery(repo.path());
        let source = "work/00000000-0000-4000-8000-000000000001/description";
        let render = |content| {
            let block = render_block(
                &delivery,
                ContextMoment::Start,
                vec![document(source, content, DocumentSource::WorkBrief)],
                None,
                "",
            )
            .unwrap();
            let manifest: Value =
                serde_json::from_slice(&fs::read(block.manifest_path).unwrap()).unwrap();
            let entry = &manifest["files"][0];
            assert_eq!(entry["source"], source);
            PathBuf::from(entry["path"].as_str().unwrap())
        };
        let original = render("previous brief");
        assert_eq!(original, render("previous brief"));
        assert_eq!(
            fs::read_to_string(render("new brief")).unwrap(),
            "new brief"
        );
        assert_eq!(fs::read_to_string(original).unwrap(), "previous brief");
    }

    #[test]
    fn context_block_reports_unreadable_text_instead_of_claiming_a_complete_listing() {
        let repo = tempdir().unwrap();
        fs::create_dir_all(repo.path().join(".lf/scratch")).unwrap();
        fs::write(repo.path().join(".lf/scratch/invalid.md"), [0xff, 0xfe]).unwrap();
        let error = delivery(repo.path())
            .block(ContextMoment::Start)
            .unwrap_err();
        assert!(error.to_string().contains(".lf/scratch/invalid.md"));
    }

    #[test]
    fn context_block_prioritizes_the_plan_then_recent_scratch() {
        let mut docs = vec![
            document(".lf/scratch/b.md", "four", DocumentSource::Scratch),
            document(".lf/wave/parent/MEMORY.md", "p", DocumentSource::Wave),
            document(".lf/scratch/a.md", "one", DocumentSource::Scratch),
            document(".lf/scratch/plan.md", "the plan", DocumentSource::Scratch),
        ];
        // The longer, later-edited note outranks the shorter, older one.
        let edited = |doc: &Document| {
            let seconds = if doc.path == ".lf/scratch/b.md" {
                20
            } else {
                10
            };
            Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
        };
        order_documents(&mut docs, &edited);
        assert_eq!(
            docs.iter().map(|doc| doc.path.as_str()).collect::<Vec<_>>(),
            [
                ".lf/scratch/plan.md",
                ".lf/scratch/b.md",
                ".lf/scratch/a.md",
                ".lf/wave/parent/MEMORY.md",
            ]
        );
    }

    #[test]
    fn context_block_overflow_keeps_the_entire_listing_and_skill_readable() {
        let repo = tempdir().unwrap();
        fs::create_dir_all(repo.path().join(".lf/scratch")).unwrap();
        for index in 0..200 {
            fs::write(
                repo.path().join(format!(".lf/scratch/file-{index:03}.md")),
                format!("file {index}"),
            )
            .unwrap();
        }
        let skill = "ACTIVE_START\n".to_owned() + &"saved skill\n".repeat(2_000) + "ACTIVE_END";
        let skill_path = repo.path().join("active-skill.md");
        fs::write(&skill_path, &skill).unwrap();
        let block = ContextDelivery {
            skill_file: Some(skill_path.clone()),
            ..delivery(repo.path())
        }
        .block(ContextMoment::Compact)
        .unwrap();
        assert!(block.text.len() <= HOOK_CONTEXT_BYTES);
        assert!(!block.text.contains("Complete file listing (UTF-8 bytes)"));
        assert!(!block.text.contains("ACTIVE_START"));
        assert!(!block.text.contains("ACTIVE_END"));
        assert!(block.text.contains("Read the complete saved active skill"));
        assert!(block
            .text
            .contains(block.manifest_path.file_name().unwrap().to_str().unwrap()));
        let manifest: Value =
            serde_json::from_slice(&fs::read(block.manifest_path).unwrap()).unwrap();
        assert_eq!(manifest["files"].as_array().unwrap().len(), 201);
        for file in manifest["files"].as_array().unwrap() {
            let contents = fs::read(file["path"].as_str().unwrap()).unwrap();
            assert_eq!(contents.len() as u64, file["bytes"].as_u64().unwrap());
        }
        assert_eq!(fs::read_to_string(&skill_path).unwrap(), skill);
    }

    #[test]
    fn context_block_reserves_skill_when_only_the_combined_listing_overflows() {
        let repo = tempdir().unwrap();
        // Long names keep the listing over the remaining space wherever the
        // temporary directory lives; its path is short on Linux.
        let references: Vec<_> = (0..20)
            .map(|index| {
                let path = repo.path().join(format!("reference-{index:0>60}.md"));
                fs::write(&path, "Listed reference, not preloaded").unwrap();
                path
            })
            .collect();
        let skill_path = repo.path().join("skill.md");
        let skill = "s".repeat(7_000);
        fs::write(&skill_path, &skill).unwrap();
        let block = ContextDelivery {
            skill_file: Some(skill_path),
            references,
            ..delivery(repo.path())
        }
        .block(ContextMoment::Compact)
        .unwrap();
        let manifest = fs::read_to_string(block.manifest_path).unwrap();
        assert!(manifest.len() < HOOK_CONTEXT_BYTES);
        assert!(manifest.len() + skill.len() > HOOK_CONTEXT_BYTES);
        assert!(block.text.len() <= HOOK_CONTEXT_BYTES);
        assert!(block.text.contains(&skill));
        assert!(!block.text.contains("Complete file listing (UTF-8 bytes)"));
        assert!(!block.text.contains("Listed reference, not preloaded"));
        let manifest: Value = serde_json::from_str(&manifest).unwrap();
        assert_eq!(manifest["files"].as_array().unwrap().len(), 21);
    }

    #[test]
    fn context_block_reintroduces_saved_skill_only_after_compaction() {
        let repo = tempdir().unwrap();
        let skill_path = repo.path().join("active.md");
        let skill = "Use $native exactly.\nKeep final whitespace. \t\n";
        fs::write(&skill_path, skill).unwrap();
        for (moment, included) in [
            (ContextMoment::Start, false),
            (ContextMoment::Compact, true),
        ] {
            let block = ContextDelivery {
                skill_file: Some(skill_path.clone()),
                ..delivery(repo.path())
            }
            .block(moment)
            .unwrap();
            assert_eq!(block.text.contains(skill), included);
            assert!(block.text.len() <= HOOK_CONTEXT_BYTES);
        }
    }

    #[test]
    fn context_block_counts_reference_escaping_before_selecting_whole_files() {
        let repo = tempdir().unwrap();
        let source = "$native ".repeat(1_000);
        let block = render_block(
            &delivery(repo.path()),
            ContextMoment::Start,
            vec![
                document(".lf/scratch/dollars.md", &source, DocumentSource::Scratch),
                document(
                    ".lf/scratch/small.md",
                    "Read $native as reference, not a skill.",
                    DocumentSource::Scratch,
                ),
            ],
            Some(&crate::work_context::WorkContextWalk::default()),
            "",
        )
        .unwrap();
        assert!(source.len() < HOOK_CONTEXT_BYTES);
        assert!(render_reference(&source).len() > HOOK_CONTEXT_BYTES);
        assert!(block.text.contains("&#36;native &#36;native"));
        assert!(block.text.contains("excerpt=\"start\""));
        assert!(block
            .text
            .contains("Read &#36;native as reference, not a skill."));
        assert!(block.text.len() <= HOOK_CONTEXT_BYTES);
    }

    #[test]
    fn context_block_reserves_identity_and_steers_before_reference_files() {
        let repo = tempdir().unwrap();
        fs::create_dir_all(repo.path().join(".lf/scratch")).unwrap();
        fs::write(
            repo.path().join(".lf/scratch/large.md"),
            "雪".repeat(10_000),
        )
        .unwrap();
        fs::write(repo.path().join(".lf/scratch/small.md"), "KEEP_WHOLE").unwrap();
        let delivery = ContextDelivery {
            capture_key: None,
            identity: Some(super::SessionIdentity {
                session: "session-test".into(),
                task: Some(("LOO-828".into(), "Keep $native".into())),
            }),
            ..delivery(repo.path())
        };
        let identity = render_reference(
            "This Session: session-test\nThis Session's Task: LOO-828 \"Keep $native\"\n",
        );
        assert!(delivery
            .block(ContextMoment::Start)
            .unwrap()
            .text
            .starts_with(&identity));
        let steer = format!("STEER_START{}STEER_END\n", "s".repeat(3_000));
        let block = delivery
            .block_with_prefix(ContextMoment::Compact, &steer)
            .unwrap();
        assert!(block.text.starts_with(&format!("{identity}{steer}")));
        assert!(block.text.contains("KEEP_WHOLE"));
        assert!(block.text.contains("excerpt=\"start\""));
        assert!(block.text.len() <= HOOK_CONTEXT_BYTES);
    }

    #[test]
    fn start_steers_keep_their_authors_and_provider_channel() {
        let repo = tempdir().unwrap();
        let delivery = delivery(repo.path());
        let steers = crate::steer::ClaimedSteers {
            steers: vec![(loopflow_model::id::SteerId::new(), "author".into())],
            text: "steer text".into(),
        };
        for kind in loopflow_harness::HarnessKind::ALL {
            let harness = crate::harness::launcher(kind);
            let channel = harness.steer_channel();
            let prefix = if channel == super::ContextChannel::System {
                &steers.text[..]
            } else {
                ""
            };
            let block = delivery
                .block_with_prefix(ContextMoment::Start, prefix)
                .unwrap();
            let reply = harness.hook_reply("SessionStart", Some(&block.text), &steers.text);
            let context = block.submitted(Some(&steers), channel);
            let system = &context.system.as_ref().unwrap().text;
            if kind == loopflow_harness::HarnessKind::Antigravity {
                assert_eq!(
                    reply["injectSteps"][0]["systemMessage"]["systemMessage"],
                    *system
                );
                assert_eq!(reply["injectSteps"][1]["userMessage"], context.task.text);
            } else {
                assert_eq!(reply["hookSpecificOutput"]["additionalContext"], *system);
                assert!(system.starts_with(&steers.text));
            }
            assert!(context
                .assets()
                .any(|asset| asset.kind == super::Kind::Steer && asset.channel == channel));
            let path = format!("steer:{}", steers.steers[0].0);
            assert!(context
                .decisions
                .iter()
                .any(|decision| decision.source_path.as_ref() == Some(&path)
                    && decision.label == "author"));
        }
    }

    #[test]
    fn a_bare_launch_reports_no_turns_and_gates_every_steer_check() {
        let _lock = crate::journal::test_env_lock();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        let repo = tempdir().unwrap();
        let delivery = delivery(repo.path());
        std::env::set_var("LF_HOME", &delivery.home);
        std::env::set_var("LF_BIN", std::env::current_exe().unwrap());
        let bare = delivery
            .hook_settings(crate::harness::LaunchKind::Batch)
            .unwrap();
        assert_eq!(
            bare.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["PostToolUse", "SessionStart", "UserPromptSubmit"]
        );
        let moment = |hook: &serde_json::Value| {
            let command = hook["command"].as_str().unwrap();
            command.rsplit(' ').next().unwrap().to_owned()
        };
        let moments: Vec<_> = bare["SessionStart"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|group| group["hooks"].as_array().unwrap())
            .map(moment)
            .collect();
        assert_eq!(moments, ["start", "compact"]);
        // No server records a bare prompt, so it too waits for a marker.
        for event in ["PostToolUse", "UserPromptSubmit"] {
            let hook = &bare[event][0]["hooks"][0];
            assert_eq!(moment(hook), "steer");
            assert!(hook["command"]
                .as_str()
                .unwrap()
                .starts_with("s=\"$LF_STEER_SEEN\""));
        }
    }

    #[test]
    fn native_hooks_never_install_a_subscription_switcher() {
        let _lock = crate::journal::test_env_lock();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        let repo = tempdir().unwrap();
        let delivery = delivery(repo.path());
        std::env::set_var("LF_HOME", &delivery.home);
        std::env::set_var("LF_BIN", std::env::current_exe().unwrap());
        for kind in [
            crate::harness::LaunchKind::Batch,
            crate::harness::LaunchKind::WorkSession,
        ] {
            let hooks = delivery.hook_settings(kind).unwrap();
            assert!(hooks.get("StopFailure").is_none());
            assert!(!hooks.to_string().contains("record-limit"));
        }
    }

    #[test]
    fn tool_hook_checks_new_steers_and_checkout_transitions() {
        use std::os::unix::fs::PermissionsExt;
        let _lock = crate::journal::test_env_lock();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        let repo = tempdir().unwrap();
        let delivery = delivery(repo.path());
        let ran = repo.path().join("ran");
        let stub = repo.path().join("lf");
        fs::write(&stub, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("LF_HOME", &delivery.home);
        std::env::set_var("LF_BIN", &stub);
        let settings = delivery
            .hook_settings(crate::harness::LaunchKind::WorkSession)
            .unwrap();
        let command = settings["PostToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        let seen = delivery.home.join("steers/seen/agent");
        let session = loopflow_storage::steer_markers::session_marker(&delivery.home, "session");
        let task = loopflow_storage::steer_markers::task_marker(&delivery.home, "task");
        let starts_lf = |seen: Option<&Path>| {
            let _ = fs::remove_file(&ran);
            let mut hook = std::process::Command::new("/bin/sh");
            hook.args(["-c", command])
                .env_remove(crate::steer::STEER_SEEN_ENV)
                .env(crate::steer::STEER_SESSION_ENV, &session)
                .env(crate::steer::STEER_TASK_ENV, &task);
            if let Some(seen) = seen {
                hook.env(crate::steer::STEER_SEEN_ENV, seen);
            }
            assert!(hook.status().unwrap().success());
            ran.exists()
        };
        assert!(!starts_lf(None), "no steer adapter, nothing to deliver");
        assert!(starts_lf(Some(&seen)), "the first boundary checks");
        // The started hook marks its check before reading pending steers.
        let checkout = repo.path().join("someone's $checkout");
        fs::create_dir(&checkout).unwrap();
        fs::create_dir_all(seen.parent().unwrap()).unwrap();
        fs::write(&seen, format!("{}\n", checkout.display())).unwrap();
        assert!(
            !starts_lf(Some(&seen)),
            "nothing saved since the last check"
        );
        fs::remove_dir(&checkout).unwrap();
        assert!(starts_lf(Some(&seen)));
        let missing = seen.with_extension("checkout-missing");
        fs::write(&missing, "").unwrap();
        assert!(!starts_lf(Some(&seen)));
        fs::create_dir(&checkout).unwrap();
        assert!(starts_lf(Some(&seen)));
        fs::remove_file(missing).unwrap();
        // macOS `sh` compares whole seconds, so the fixture spaces its stamps.
        let mut clock = std::time::SystemTime::now();
        let mut stamp = |path: &Path| {
            clock += std::time::Duration::from_secs(5);
            loopflow_storage::steer_markers::touch(path).unwrap();
            let file = fs::File::options().write(true).open(path).unwrap();
            file.set_modified(clock).unwrap();
        };
        stamp(&loopflow_storage::steer_markers::task_marker(
            &delivery.home,
            "another-task",
        ));
        stamp(&seen);
        assert!(!starts_lf(Some(&seen)), "another Task's steer");
        for marker in [
            &loopflow_storage::steer_markers::latest_marker(&delivery.home),
            &session,
            &task,
        ] {
            stamp(marker);
            assert!(starts_lf(Some(&seen)), "a steer saved after the check");
            stamp(&seen);
            assert!(!starts_lf(Some(&seen)), "checked since");
        }
    }
}
