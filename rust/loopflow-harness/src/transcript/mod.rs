//! Conversations as their providers keep them. Each harness's native
//! transcript is read by one reader into the same `Turn` form. Where a
//! transcript is and how long its provider keeps it are derived here when
//! read; which Session a conversation belongs to is execution's to say.

pub mod antigravity;
pub(crate) mod claude;
pub(crate) mod codex;
pub mod live;
pub mod opencode;
pub mod page;
pub(crate) mod pi;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::HarnessKind;
use loopflow_model::chat::types::{ConversationItem, Lifecycle};
use loopflow_model::contract::{TranscriptToolEffect, TranscriptToolSubject};

/// One turn: from what woke the agent until it hands back, across every
/// request, model call and tool between.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Turn<I = TurnItem> {
    /// The provider's name for it: Claude's request row, Codex's turn, Pi's
    /// entry, OpenCode's user message. Loopflow's own recording uses the same
    /// name for all but Pi's.
    pub id: Option<String>,
    pub state: live::TurnState,
    /// RFC 3339; absent when the turn began before the rows read.
    pub started_at: Option<String>,
    /// RFC 3339; absent while it runs.
    pub ended_at: Option<String>,
    pub model: Option<String>,
    /// Tokens across the turn's model calls; absent when the transcript
    /// reports none.
    pub usage: Option<live::TurnUsage>,
    pub items: Vec<I>,
    /// A background-task notification woke this turn within the same answer.
    #[serde(skip)]
    pub continuation: bool,
    /// What the store keeps of the turn.
    #[serde(skip)]
    pub receipt: Receipt,
}

/// A turn's usage and completion as Loopflow's store rows carry them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Receipt {
    /// The `usage` row's payload; null when the transcript reports none.
    pub usage: Value,
    /// Wall time as the provider measured it.
    pub duration_ms: Option<u64>,
    /// Provider errors met on the way.
    pub errors: Vec<Value>,
}

/// One thing in a turn, in transcript order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnItem {
    Request(Request),
    Agent(ConversationItem),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// RFC 3339, when the transcript says.
    pub at: Option<String>,
    pub text: String,
    pub from: RequestSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestSource {
    /// Something a person typed.
    Person,
    /// A launch turn, hook, notification or instructions Loopflow or the
    /// harness wrote into the conversation.
    Injected,
}

impl Turn {
    pub fn requests(&self) -> impl Iterator<Item = &Request> {
        self.items.iter().filter_map(|item| match item {
            TurnItem::Request(request) => Some(request),
            TurnItem::Agent(_) => None,
        })
    }

    /// What the agent said and did.
    pub fn agent(&self) -> impl Iterator<Item = &ConversationItem> {
        self.items.iter().filter_map(|item| match item {
            TurnItem::Agent(item) => Some(item),
            TurnItem::Request(_) => None,
        })
    }

    /// Unix seconds when it began, or its first request was sent.
    pub fn at(&self) -> Option<i64> {
        let request = || self.requests().find_map(|request| request.at.clone());
        seconds(&self.started_at.clone().or_else(request))
    }
}

/// Where a recorded conversation's text can be read.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Source {
    File(PathBuf),
    /// OpenCode keeps every conversation in one SQLite store.
    OpenCode {
        store: PathBuf,
        id: String,
    },
}

impl Source {
    /// The file whose writes change what the source holds.
    pub fn path(&self) -> &Path {
        match self {
            Self::File(path) | Self::OpenCode { store: path, .. } => path,
        }
    }

    /// Unix seconds of the last thing written to the conversation.
    pub fn last_written(&self) -> Option<i64> {
        match self {
            Self::File(path) => json_lines(path)
                .filter_map(|row| {
                    // Antigravity dates a row `created_at`.
                    unix_seconds(&row["timestamp"]).or_else(|| unix_seconds(&row["created_at"]))
                })
                .last(),
            Self::OpenCode { store, id } => opencode::last_written(store, id),
        }
    }
}

type TranscriptCache = HashMap<(String, PathBuf), Option<PathBuf>>;

/// Where each conversation's transcript was found; a transcript never moves,
/// though its provider may delete it. `None` records a miss under a watched
/// transcript root until the watcher reports a create under that home.
static FOUND: LazyLock<Mutex<TranscriptCache>> = LazyLock::new(Mutex::default);
static WATCHED_ROOTS: LazyLock<Mutex<Vec<PathBuf>>> = LazyLock::new(Mutex::default);

/// Register a transcript root that has a live filesystem watcher so misses
/// under it can be cached until a file is created there.
pub fn register_watched_root(root: PathBuf) {
    let mut roots = WATCHED_ROOTS.lock().expect("watched transcript roots");
    if !roots.contains(&root) {
        roots.push(root.clone());
    }
    if let Ok(canonical) = root.canonicalize() {
        if !roots.contains(&canonical) {
            roots.push(canonical);
        }
    }
}

/// Clear cached transcript misses under `path` (or all misses when `None`, e.g.
/// on watcher rescan/overflow).
pub fn invalidate_misses(path: Option<&Path>) {
    let mut found = FOUND.lock().expect("transcript locations");
    match path {
        None => found.retain(|_, v| v.is_some()),
        Some(changed) => found.retain(|(_, home), v| {
            if v.is_some() {
                return true;
            }
            let home_canonical = home.canonicalize().ok();
            let matches_home = changed.starts_with(home)
                || home_canonical
                    .as_deref()
                    .is_some_and(|canon| changed.starts_with(canon));
            !matches_home
        }),
    }
}

fn is_root_watched(root: &Path) -> bool {
    let roots = WATCHED_ROOTS.lock().expect("watched transcript roots");
    if roots.is_empty() {
        return false;
    }
    let canonical = root.canonicalize().ok();
    roots.iter().any(|watched| {
        root.starts_with(watched)
            || canonical
                .as_deref()
                .is_some_and(|canon| canon.starts_with(watched))
    })
}

/// Conversation `id`'s transcript in `home`, which ran in `cwd`. Claude's is
/// tried where its directory puts it before the home is walked.
pub fn find(harness: HarnessKind, home: &Path, id: &str, cwd: &Path) -> Option<PathBuf> {
    find_path(harness, home, id, cwd, true)
}

/// Reconcile a watched miss even if no file creation event arrived.
pub fn reconcile_path(harness: HarnessKind, home: &Path, id: &str, cwd: &Path) -> Option<PathBuf> {
    find_path(harness, home, id, cwd, false)
}

fn find_path(
    harness: HarnessKind,
    home: &Path,
    id: &str,
    cwd: &Path,
    trust_miss: bool,
) -> Option<PathBuf> {
    let key = (id.to_owned(), home.to_path_buf());
    let known = FOUND
        .lock()
        .expect("transcript locations")
        .get(&key)
        .cloned();
    match known {
        Some(Some(path)) if path.is_file() => return Some(path),
        Some(None) if trust_miss => return None,
        _ => {}
    }
    let direct = harness
        .harness()
        .direct_transcript(home, cwd, id)
        .filter(|path| path.is_file());
    let found = direct.or_else(|| transcript(harness, home, id));
    match found {
        Some(path) => {
            FOUND
                .lock()
                .expect("transcript locations")
                .insert(key, Some(path.clone()));
            Some(path)
        }
        None => {
            let (root, _) = transcript_root(harness, home);
            if is_root_watched(&root) {
                FOUND
                    .lock()
                    .expect("transcript locations")
                    .insert(key, None);
            }
            None
        }
    }
}

/// Every turn of a transcript, oldest first.
pub fn read(harness: HarnessKind, source: &Source) -> Result<Vec<Turn>> {
    let path = match source {
        Source::OpenCode { store, id } => {
            return Ok(opencode::read(&opencode::messages(store, id)?))
        }
        Source::File(path) => path,
    };
    let file =
        fs::File::open(path).with_context(|| format!("open transcript {}", path.display()))?;
    Ok(read_values(harness, &rows(file).collect::<Vec<_>>()))
}

fn read_values(harness: HarnessKind, rows: &[Value]) -> Vec<Turn> {
    let row = |number, value| Row {
        record: Record {
            number,
            ..Record::default()
        },
        value: Some(value),
    };
    let turns = if harness == HarnessKind::Pi {
        let mut branch = pi::Branch::default();
        for (index, value) in rows.iter().enumerate() {
            branch.add(
                value["type"].as_str(),
                value["id"].as_str(),
                value["parentId"].as_str(),
                index,
            );
        }
        normalize(
            harness,
            branch
                .active()
                .unwrap_or_default()
                .0
                .into_iter()
                .map(|index| row(index as u64, &rows[index])),
            None,
        )
    } else {
        normalize(
            harness,
            rows.iter()
                .enumerate()
                .map(|(index, value)| row(index as u64, value)),
            None,
        )
    };
    turns
        .finish()
        .into_iter()
        .map(|built| built.turn.filter_map_items(|item| item.item))
        .collect()
}

fn normalize<'a>(
    harness: HarnessKind,
    rows: impl Iterator<Item = Row<'a>>,
    output: Option<Position>,
) -> Turns {
    let turns = Turns {
        select_output: output,
        ..Turns::default()
    };
    match harness {
        HarnessKind::Claude => claude::normalize(rows, turns),
        HarnessKind::Codex => codex::normalize(rows, turns),
        HarnessKind::Antigravity => antigravity::normalize(rows, turns),
        HarnessKind::Pi => pi::normalize(rows, turns),
        HarnessKind::OpenCode => opencode::normalize(rows, turns),
    }
}

/// Rows of a JSONL file, skipping what does not parse.
fn rows(file: fs::File) -> impl Iterator<Item = Value> {
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str(&line).ok())
}

/// Rows of a JSONL file; none when unreadable.
pub fn json_lines(path: &Path) -> impl Iterator<Item = Value> {
    fs::File::open(path).ok().into_iter().flat_map(rows)
}

// -- Transcript file names --

/// The conversation a transcript file name holds. Codex keeps
/// `sessions/<year>/<month>/<day>/rollout-<time>-<id>.jsonl`; Claude keeps
/// `projects/<directory>/<id>.jsonl`.
fn conversation_id(harness: HarnessKind, name: &str) -> Option<&str> {
    harness.harness().transcript_id(name)
}

/// The directory under a home holding transcripts, and how deep they are.
fn transcript_root(harness: HarnessKind, home: &Path) -> (PathBuf, usize) {
    harness.harness().transcript_root(home)
}

/// The transcript of conversation `id` in `home`.
pub fn transcript(harness: HarnessKind, home: &Path, id: &str) -> Option<PathBuf> {
    let (root, depth) = transcript_root(harness, home);
    walk(&root, depth, &mut |entry| {
        let name = entry.file_name();
        (conversation_id(harness, name.to_str()?) == Some(id)).then(|| entry.path())
    })
}

/// Copy conversation `id`'s transcript from home `from` into home `to` at the
/// same place, with Claude's sibling `<id>/` directory, so the provider
/// resumes it there. A copy at `to` at least as new as `from`'s is kept.
/// `None` when `from` holds no transcript of `id`.
pub fn copy_between(
    harness: HarnessKind,
    id: &str,
    from: &Path,
    to: &Path,
) -> Result<Option<PathBuf>> {
    let Some(source) = transcript(harness, from, id) else {
        return Ok(None);
    };
    let relative = source
        .strip_prefix(from)
        .expect("a transcript is found under its home");
    let target = to.join(relative);
    if modified(&target) >= modified(&source) {
        return Ok(Some(target));
    }
    copy_entry(&source, &target)?;
    let sibling = source.with_extension("");
    if harness.harness().transcript_siblings() && sibling.is_dir() {
        copy_entry(&sibling, &target.with_extension(""))?;
    }
    Ok(Some(target))
}

fn copy_entry(source: &Path, target: &Path) -> Result<()> {
    if source.is_dir() {
        fs::create_dir_all(target).with_context(|| format!("create {}", target.display()))?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_entry(&entry.path(), &target.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    fs::copy(source, target)
        .with_context(|| format!("copy {} to {}", source.display(), target.display()))?;
    Ok(())
}

/// A transcript file and when it was last written, in Unix seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Indexed {
    pub path: PathBuf,
    pub modified: i64,
}

/// Every transcript in one home by conversation id, from one directory walk.
pub fn scan(harness: HarnessKind, home: &Path) -> BTreeMap<String, Indexed> {
    let (root, depth) = transcript_root(harness, home);
    let mut found = BTreeMap::new();
    walk::<()>(&root, depth, &mut |entry| {
        let name = entry.file_name();
        let id = conversation_id(harness, name.to_str()?)?;
        let path = entry.path();
        let modified = modified(&path)?;
        found.insert(id.to_owned(), Indexed { path, modified });
        None
    });
    found
}

/// Visit the files `depth` directories below `directory` until `visit` answers.
fn walk<T>(
    directory: &Path,
    depth: usize,
    visit: &mut dyn FnMut(&fs::DirEntry) -> Option<T>,
) -> Option<T> {
    fs::read_dir(directory).ok()?.flatten().find_map(|entry| {
        if depth > 0 {
            walk(&entry.path(), depth - 1, visit)
        } else {
            visit(&entry)
        }
    })
}

/// When a file was last written, in Unix seconds.
pub fn modified(path: &Path) -> Option<i64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_secs()).ok()
}

/// The directory the conversation ran in, from the head of its transcript.
pub fn recorded_cwd(transcript: &Path) -> Option<PathBuf> {
    json_lines(transcript).take(32).find_map(|entry| {
        entry["cwd"]
            .as_str()
            .or_else(|| entry["payload"]["cwd"].as_str())
            .map(PathBuf::from)
    })
}

// -- How long providers keep transcripts --

/// How long a provider keeps a transcript in one home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExpiryPolicy {
    /// Claude removes conversations idle longer than `cleanupPeriodDays`,
    /// at its next startup. `settings` names the file that set it, if any.
    ClaudeCleanup { days: u32, settings: Option<String> },
    /// The provider keeps transcripts until someone deletes them.
    Kept,
}

impl ExpiryPolicy {
    /// The home-level policy; project and managed settings are not modeled.
    pub fn read(harness: HarnessKind, home: Option<&Path>) -> Self {
        harness.harness().expiry_policy(home)
    }

    /// When a transcript last written at `modified` becomes eligible for removal.
    pub fn after(&self, modified: i64) -> Option<i64> {
        match self {
            Self::ClaudeCleanup { days, .. } => Some(modified + i64::from(*days) * 86_400),
            Self::Kept => None,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::ClaudeCleanup {
                days,
                settings: Some(settings),
            } => format!(
                "Claude removes conversations idle {days} days; raise cleanupPeriodDays in {settings} to keep more"
            ),
            Self::ClaudeCleanup {
                days,
                settings: None,
            } => format!(
                "Claude removes conversations idle {days} days (default); set cleanupPeriodDays in its settings.json to keep more"
            ),
            Self::Kept => "kept until deleted".into(),
        }
    }
}

// -- Shared reader helpers --

/// A Loopflow launch turn: the skill it invoked and the person's words.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    /// The skill's name and instructions.
    pub skill: Option<(String, String)>,
    pub message: Option<String>,
}

impl Launch {
    pub fn parse(text: &str) -> Option<Self> {
        let skill = text.find("<lf:skill:").and_then(|open| {
            let name_start = open + "<lf:skill:".len();
            let name_end = text[name_start..].find('>')? + name_start;
            let name = &text[name_start..name_end];
            let close = format!("</lf:skill:{name}>");
            let body_end = text[name_end..].find(&close)? + name_end;
            Some((
                name.to_owned(),
                text[name_end + 1..body_end].trim().to_owned(),
            ))
        });
        let message = text.find("<lf:message>").and_then(|open| {
            let start = open + "<lf:message>".len();
            let end = text[start..].find("</lf:message>")? + start;
            Some(text[start..end].trim().to_owned())
        });
        (skill.is_some() || message.is_some()).then_some(Self { skill, message })
    }

    /// The skill's full instructions and the person's words.
    pub fn text(&self) -> String {
        let skill = self
            .skill
            .as_ref()
            .map(|(name, body)| format!("Skill {name}:\n\n{body}"));
        [skill, self.message.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// A saved conversation under `src/transcript/testdata/`.
#[cfg(any(test, feature = "test-support"))]
pub fn testdata(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/transcript/testdata")
        .join(name)
}

/// Text of a string, or of the text blocks in a content array.
fn text_of(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A Unix time as its UTC date.
pub fn date(at: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(at)
        .map(|at| at.date().to_string())
        .unwrap_or_else(|_| at.to_string())
}

fn unix_seconds(timestamp: &Value) -> Option<i64> {
    let at = time::OffsetDateTime::parse(
        timestamp.as_str()?,
        &time::format_description::well_known::Rfc3339,
    )
    .ok()?;
    Some(at.unix_timestamp())
}

pub fn rfc3339(at: i64) -> Option<String> {
    time::OffsetDateTime::from_unix_timestamp(at)
        .ok()?
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

/// An RFC 3339 time in Unix seconds.
pub fn seconds(at: &Option<String>) -> Option<i64> {
    unix_seconds(&Value::String(at.clone()?))
}

/// One turn's model calls: input apart from cache, cache reads, cache writes,
/// output and reasoning tokens, and cost.
#[derive(Debug, Default)]
struct Calls {
    /// Which turn the calls belong to, by its position.
    turn: usize,
    counts: [u64; 5],
    peak_input_tokens: Option<u64>,
    metered: bool,
    /// Absent once a call reports none.
    cost: Option<f64>,
    calls: usize,
    model: Option<String>,
}

impl Calls {
    /// Add one model call to the turn `turns` is in, and put that turn's usage
    /// so far on it and on its store row.
    fn add<'a>(
        &mut self,
        turns: &'a mut Turns,
        provider: &str,
        counts: [Option<u64>; 5],
        cost: Option<f64>,
        model: Option<&str>,
    ) -> &'a mut Turn<LocatedItem> {
        turns.current();
        let index = turns.turns.len();
        if self.turn != index {
            *self = Self {
                turn: index,
                ..Self::default()
            };
        }
        self.counts = [0, 1, 2, 3, 4].map(|i| self.counts[i] + counts[i].unwrap_or(0));
        let input = counts[..3]
            .iter()
            .flatten()
            .copied()
            .reduce(u64::saturating_add);
        self.peak_input_tokens = self.peak_input_tokens.max(input);
        self.metered |= counts.iter().any(Option::is_some);
        self.cost = match self.calls {
            0 => cost,
            _ => self.cost.zip(cost).map(|(sum, cost)| sum + cost),
        };
        self.calls += 1;
        if let Some(model) = model {
            self.model = Some(model.to_owned());
        }

        let turn = turns.current();
        let [input, cache_read, cache_write, output, reasoning] = self.counts;
        let total = input + cache_read + cache_write;
        turn.model = self.model.clone();
        turn.usage = self.metered.then_some(live::TurnUsage {
            input_tokens: total,
            cached_input_tokens: cache_read,
            output_tokens: output,
        });
        let usage = loopflow_model::chat::types::TurnUsage {
            input_tokens: self.metered.then_some(input),
            output_tokens: self.metered.then_some(output),
            total_input_tokens: self.metered.then_some(total),
            peak_input_tokens: self.peak_input_tokens,
            reasoning_tokens: self.metered.then_some(reasoning),
            cache_read_tokens: self.metered.then_some(cache_read),
            cache_write_tokens: self.metered.then_some(cache_write),
            model: self.model.clone(),
            cost_usd: self.cost,
            ..Default::default()
        };
        turn.receipt.usage =
            serde_json::json!({"provider": provider, "final": true, "usage": usage});
        turn
    }
}

/// A record's file offset (or database sequence), size, and content check.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
struct Record {
    number: u64,
    bytes: u64,
    digest: u64,
    /// The mutable SQLite row's write time. File records use the content digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<i64>,
}

#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
struct Position {
    record: Record,
    part: u32,
}

#[derive(Debug, Clone, Copy)]
struct Row<'a> {
    record: Record,
    /// Missing only for a record that exceeded the parser's size limit.
    value: Option<&'a Value>,
}

#[derive(Debug)]
struct BuiltTurn {
    start: Option<Position>,
    turn: Turn<LocatedItem>,
}

#[derive(Debug)]
struct LocatedItem {
    position: Position,
    output: Option<Position>,
    at: Option<String>,
    request_id: Option<String>,
    /// Meaningful for tools only.
    effect: TranscriptToolEffect,
    subject: Option<TranscriptToolSubject>,
    working_directory: Option<String>,
    /// Set when a tool's result settles it with a usable measurement.
    duration_ms: Option<u64>,
    exit_code: Option<i64>,
    /// None represents one oversized record, not an absent item.
    item: Option<TurnItem>,
}

/// What a tool does, from its name. Unknown names are classified as `Other`.
pub(crate) fn tool_effect(name: &str) -> TranscriptToolEffect {
    use TranscriptToolEffect::*;
    match name.to_ascii_lowercase().as_str() {
        "read" | "read_file" | "view" | "view_file" | "view_file_outline" | "view_code_item"
        | "view_image" | "glob" | "grep" | "grep_files" | "grep_search" | "ls" | "list_files"
        | "list_dir" | "list_directory" | "find" | "find_files" | "find_by_name" | "search"
        | "search_query" | "search_web" | "web_search" | "websearch" | "webfetch"
        | "read_url_content" | "notebookread" => Reads,
        "edit"
        | "edit_file"
        | "write"
        | "write_file"
        | "write_to_file"
        | "apply_patch"
        | "patch"
        | "multi_edit"
        | "multiedit"
        | "str_replace"
        | "file_change"
        | "notebookedit"
        | "replace_file_content"
        | "multi_replace_file_content" => Edits,
        "bash"
        | "shell"
        | "shell_command"
        | "local_shell"
        | "exec"
        | "exec_command"
        | "functions.exec_command"
        | "container.exec"
        | "run_command"
        | "execute"
        | "terminal"
        | "powershell"
        | "command" => Runs,
        _ => Other,
    }
}

const FILE_SUBJECT_KEYS: &[&str] = &[
    "file_path",
    "filePath",
    "path",
    "AbsolutePath",
    "TargetFile",
    "TargetFilePath",
    "NotebookPath",
    "notebook_path",
];
const QUERY_SUBJECT_KEYS: &[&str] = &["query", "Query", "SearchQuery", "pattern", "Pattern"];
const URL_SUBJECT_KEYS: &[&str] = &["url", "Url"];
const COMMAND_SUBJECT_KEYS: &[&str] = &["command", "cmd", "CommandLine"];
const ENTITY_SUBJECT_KEYS: &[&str] = &["task_id", "issue_id"];
const SUBJECT_BYTES: usize = 256;

const DIRECTORY_KEYS: &[&str] = &[
    "workdir",
    "cwd",
    "Cwd",
    "working_directory",
    "workingDirectory",
];
const DIRECTORY_BYTES: usize = 1024;

fn shell_script(command: &Value) -> Option<&str> {
    if let Some(argv) = command.as_array() {
        let [shell, flags, script, ..] = argv.as_slice() else {
            return None;
        };
        let shell = shell.as_str()?.rsplit('/').next()?;
        return match (shell, flags.as_str()?) {
            ("bash" | "sh" | "zsh", "-lc" | "-c") => script.as_str(),
            _ => None,
        };
    }
    let script = command.as_str()?.trim_start();
    for prefix in [
        "bash -lc ",
        "bash -c ",
        "sh -lc ",
        "sh -c ",
        "zsh -lc ",
        "zsh -c ",
    ] {
        if let Some(inner) = script.strip_prefix(prefix) {
            let inner = inner.trim();
            let quote = inner.chars().next()?;
            if matches!(quote, '\'' | '"') {
                return inner.strip_prefix(quote)?.strip_suffix(quote);
            }
        }
    }
    Some(script)
}

fn valid_directory(path: &str) -> bool {
    !path.trim().is_empty() && path.len() <= DIRECTORY_BYTES
        && !path.starts_with('~') && path != "-"
        && !path.chars().any(|c| c.is_control() || matches!(c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

// Only a literal initial cd describes the command that follows. A dynamic
// target makes even a known starting directory unreliable.
fn tool_working_directory(input: &Value, cwd: Option<&str>) -> Option<String> {
    let base = DIRECTORY_KEYS
        .iter()
        .find_map(|key| input.get(key)?.as_str())
        .or(cwd);
    let cd = COMMAND_SUBJECT_KEYS
        .iter()
        .find_map(|key| shell_script(input.get(key)?))
        .and_then(|script| script.trim_start().strip_prefix("cd"))
        .filter(|rest| rest.starts_with([' ', '\t']));
    let Some(rest) = cd else {
        return base.filter(|path| valid_directory(path)).map(str::to_owned);
    };
    let rest = rest.trim_start_matches([' ', '\t']);
    let (target, tail) = match rest.chars().next()? {
        quote @ ('\'' | '"') => rest[1..].split_once(quote)?,
        _ => rest.split_at(rest.find([' ', '\t', '&', ';'])?),
    };
    let tail = tail.trim_start_matches([' ', '\t']);
    if !(tail.starts_with("&&") || tail.starts_with(';'))
        || !valid_directory(target)
        || target.starts_with('-')
        || target.contains([
            '$', '`', '*', '?', '[', ']', '{', '}', '\\', '\'', '"', '|', '<', '>', '(', ')', '#',
        ])
    {
        return None;
    }
    let directory = match base {
        Some(base) if !target.starts_with('/') => {
            if !valid_directory(base) {
                return None;
            }
            format!("{}/{target}", base.trim_end_matches('/'))
        }
        _ => target.to_owned(),
    };
    (directory.len() <= DIRECTORY_BYTES).then_some(directory)
}

/// Recognize structured arguments without changing the saved input. In
/// particular, Codex function arguments arrive as a JSON-encoded string, but
/// its custom tool scripts and patches aren't shell commands or file paths.
fn tool_metadata(
    name: &str,
    effect: TranscriptToolEffect,
    input: &Value,
    cwd: Option<&str>,
) -> (Option<TranscriptToolSubject>, Option<String>) {
    use loopflow_model::contract::TranscriptToolSubjectKind::{Command, File, Query, Url};

    let parsed;
    let input = match input {
        Value::Object(_) => input,
        Value::String(text) if text.trim_start().starts_with('{') => {
            parsed = serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
            &parsed
        }
        _ => input,
    };
    let field = |kind, keys: &[&str]| {
        keys.iter().find_map(|key| {
            let text = input.get(key)?.as_str()?;
            let text = if kind == Command {
                if text.contains('\0') {
                    return None;
                }
                let line = text.trim_start().split(['\r', '\n']).next()?;
                line[..line.floor_char_boundary(SUBJECT_BYTES.min(line.len()))].trim_end()
            } else {
                text
            };
            // A shortened path or reference could identify the wrong entity.
            (text.len() <= SUBJECT_BYTES
                && !text.trim().is_empty()
                && !text.chars().any(char::is_control))
            .then(|| TranscriptToolSubject {
                kind,
                text: text.to_owned(),
            })
        })
    };
    let file = || field(File, FILE_SUBJECT_KEYS);
    let query = || field(Query, QUERY_SUBJECT_KEYS);
    let url = || field(Url, URL_SUBJECT_KEYS);
    let subject = match effect {
        TranscriptToolEffect::Runs => field(Command, COMMAND_SUBJECT_KEYS),
        TranscriptToolEffect::Reads => query().or_else(url).or_else(file),
        TranscriptToolEffect::Edits => file(),
        _ if name.starts_with("mcp__") => file()
            .or_else(query)
            .or_else(url)
            .or_else(|| field(Query, ENTITY_SUBJECT_KEYS)),
        _ => None,
    };
    let directory = if effect == TranscriptToolEffect::Runs {
        tool_working_directory(input, cwd)
    } else {
        None
    };
    (subject, directory)
}

/// How a tool's duration is known when its result arrives.
#[derive(Debug, Clone, Copy)]
enum ToolTiming {
    /// The harness stamps both rows; the gap is the duration.
    Rows,
    Measured(Option<u64>),
}

fn elapsed_ms(from: &Option<String>, to: &Option<String>) -> Option<u64> {
    let parse = |at: &Option<String>| {
        time::OffsetDateTime::parse(
            at.as_deref()?,
            &time::format_description::well_known::Rfc3339,
        )
        .ok()
    };
    u64::try_from((parse(to)? - parse(from)?).whole_milliseconds()).ok()
}

impl<I> Turn<I> {
    fn filter_map_items<J>(self, map: impl FnMut(I) -> Option<J>) -> Turn<J> {
        let Self {
            id,
            state,
            started_at,
            ended_at,
            model,
            usage,
            items,
            continuation,
            receipt,
        } = self;
        Turn {
            id,
            state,
            started_at,
            ended_at,
            model,
            usage,
            continuation,
            receipt,
            items: items.into_iter().filter_map(map).collect(),
        }
    }
}

/// Builds turns in transcript order. A tool result updates the call in place
/// while retaining its own position for fetching the output independently.
#[derive(Debug, Default)]
struct Turns {
    turns: Vec<BuiltTurn>,
    /// What no turn holds yet; the next one to open takes it.
    waiting: Vec<LocatedItem>,
    /// A row that wakes the agent if a model call follows.
    woke: Option<Wake>,
    record: Record,
    at: Option<String>,
    request_id: Option<String>,
    part: u32,
    output_part: u32,
    select_output: Option<Position>,
    selected_output: Option<String>,
}

#[derive(Debug, Default)]
struct Wake {
    id: Option<String>,
    at: Option<String>,
    continuation: bool,
    start: Option<Position>,
}

impl Turns {
    fn enter<'a>(&mut self, row: Row<'a>) -> Option<&'a Value> {
        self.record = row.record;
        self.part = 0;
        self.output_part = 0;
        self.at = None;
        self.request_id = None;
        let Some(value) = row.value else {
            let item = self.locate(None);
            self.item(item);
            return None;
        };
        self.at = value["timestamp"]
            .as_str()
            .or_else(|| value["created_at"].as_str())
            .map(str::to_owned)
            .or_else(|| rfc3339(value["time"]["created"].as_i64()? / 1000));
        self.request_id = value["uuid"]
            .as_str()
            .or_else(|| value["id"].as_str())
            .or_else(|| value["payload"]["id"].as_str())
            .map(str::to_owned)
            .or_else(|| {
                value["step_index"]
                    .as_u64()
                    .map(|step| format!("step-{step}"))
            });
        Some(value)
    }

    fn beginning(&self) -> Option<Position> {
        Some(Position {
            record: self.record,
            part: 0,
        })
    }

    fn last_mut(&mut self) -> Option<&mut Turn<LocatedItem>> {
        self.turns.last_mut().map(|built| &mut built.turn)
    }

    fn open(&mut self) -> Option<&mut Turn<LocatedItem>> {
        self.last_mut()
            .filter(|turn| turn.state == live::TurnState::Running)
    }

    fn push(&mut self, wake: Wake, state: live::TurnState) {
        self.turns.push(BuiltTurn {
            start: wake.start,
            turn: Turn {
                id: wake.id,
                state,
                started_at: wake.at,
                ended_at: None,
                model: None,
                usage: None,
                items: std::mem::take(&mut self.waiting),
                continuation: wake.continuation,
                receipt: Receipt::default(),
            },
        });
    }

    /// A person's request starts a turn; one still open ends there, superseded.
    fn start(&mut self, id: Option<String>, at: Option<String>) {
        if let Some(turn) = self.open() {
            turn.state = live::TurnState::Interrupted;
            turn.ended_at = at.clone();
        }
        self.woke = None;
        self.push(
            Wake {
                id,
                at,
                continuation: false,
                start: self.beginning(),
            },
            live::TurnState::Running,
        );
    }

    /// A row that is no person's request arrived: with no turn open, it starts
    /// one once the agent answers it.
    fn wake(&mut self, id: Option<String>, at: Option<String>, continuation: bool) {
        if self.open().is_none() {
            self.woke = Some(Wake {
                id,
                at,
                continuation,
                start: self.beginning(),
            });
        }
    }

    /// The turn a model call or tool result belongs to. With none open that is
    /// what last woke the agent, else the last turn going on, else one begun
    /// before the rows read.
    fn current(&mut self) -> &mut Turn<LocatedItem> {
        if self.open().is_none() {
            if let Some(wake) = self.woke.take() {
                self.push(wake, live::TurnState::Running);
            } else if let Some(turn) = self.last_mut() {
                turn.state = live::TurnState::Running;
                turn.ended_at = None;
            } else {
                self.push(Wake::default(), live::TurnState::Running);
            }
        }
        self.last_mut().expect("a turn was just ensured")
    }

    fn end(&mut self, state: live::TurnState, at: Option<String>) {
        let turn = self.current();
        turn.state = state;
        turn.ended_at = at;
    }

    fn locate(&mut self, item: Option<TurnItem>) -> LocatedItem {
        let part = self.part;
        self.part += 1;
        LocatedItem {
            position: Position {
                record: self.record,
                part,
            },
            output: None,
            at: self.at.clone(),
            request_id: self.request_id.clone(),
            effect: TranscriptToolEffect::Other,
            subject: None,
            working_directory: None,
            duration_ms: None,
            exit_code: None,
            item,
        }
    }

    /// A request: part of the open turn, or of the next one to open.
    fn request(&mut self, at: Option<String>, text: String, from: RequestSource) {
        let request = self.locate(Some(TurnItem::Request(Request { at, text, from })));
        match self.open() {
            Some(turn) => turn.items.push(request),
            None => self.waiting.push(request),
        }
    }

    fn item(&mut self, item: LocatedItem) {
        match self.last_mut() {
            Some(turn) => turn.items.push(item),
            None => self.waiting.push(item),
        }
    }

    fn agent(&mut self, item: ConversationItem) {
        let located = self.locate(Some(TurnItem::Agent(item)));
        self.item(located);
    }

    fn message(&mut self, id: &str, text: &str) {
        if !text.trim().is_empty() {
            self.agent(ConversationItem::Message {
                id: id.to_owned(),
                text: text.to_owned(),
                phase: None,
            });
        }
    }

    fn thought(&mut self, id: &str, text: &str) {
        if !text.trim().is_empty() {
            self.agent(ConversationItem::Thought {
                id: id.to_owned(),
                text: text.to_owned(),
            });
        }
    }

    fn tool(&mut self, id: Option<&str>, name: Option<&str>, input: Value) {
        self.tool_as(
            id,
            name,
            input,
            tool_effect(name.unwrap_or("unknown")),
            None,
            None,
        );
    }

    fn tool_as(
        &mut self,
        id: Option<&str>,
        name: Option<&str>,
        input: Value,
        effect: TranscriptToolEffect,
        subject_input: Option<&Value>,
        cwd: Option<&str>,
    ) {
        let name = name.unwrap_or("unknown");
        let (subject, working_directory) =
            tool_metadata(name, effect, subject_input.unwrap_or(&input), cwd);
        let mut located = self.locate(Some(TurnItem::Agent(ConversationItem::Tool {
            id: id.unwrap_or_default().to_owned(),
            name: name.to_owned(),
            status: Lifecycle::Running,
            input: Some(input),
            output: None,
        })));
        located.effect = effect;
        located.subject = subject;
        located.working_directory = working_directory;
        self.item(located);
    }

    fn resolve(
        &mut self,
        call: Option<&str>,
        failed: bool,
        text: String,
        timing: ToolTiming,
        exit_code: Option<i64>,
    ) {
        let position = Position {
            record: self.record,
            part: self.output_part,
        };
        self.output_part += 1;
        if self.select_output == Some(position) {
            self.selected_output = Some(text.clone());
        }
        let Some(call) = call else { return };
        let found = self
            .turns
            .iter_mut()
            .rev()
            .flat_map(|turn| turn.turn.items.iter_mut().rev())
            .chain(self.waiting.iter_mut().rev())
            .find(|item| {
                matches!(&item.item,
                    Some(TurnItem::Agent(ConversationItem::Tool { id, .. })) if id == call
                )
            });
        if let Some(item) = found {
            if let Some(TurnItem::Agent(ConversationItem::Tool { status, output, .. })) =
                &mut item.item
            {
                *status = if failed {
                    Lifecycle::Failed
                } else {
                    Lifecycle::Completed
                };
                *output = Some(text);
                item.output = Some(position);
                item.exit_code = exit_code.filter(|_| item.effect == TranscriptToolEffect::Runs);
                item.duration_ms = match timing {
                    ToolTiming::Rows => elapsed_ms(&item.at, &self.at),
                    ToolTiming::Measured(ms) => ms,
                };
            }
        }
    }

    /// The turns read. What woke nothing stays with the turn before it.
    fn finish(mut self) -> Vec<BuiltTurn> {
        if !self.waiting.is_empty() {
            if let Some(built) = self.turns.last_mut() {
                built.turn.items.append(&mut self.waiting);
            } else {
                self.push(Wake::default(), live::TurnState::Ended);
            }
        }
        self.turns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0199a213-81c0-7800-8aa1-bbab2a035a53";

    #[test]
    fn a_codex_rollout_is_found_by_its_conversation_id_with_its_directory() {
        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2026/10/02");
        fs::create_dir_all(&day).unwrap();
        fs::write(
            day.join(format!("rollout-2026-10-02T10-00-00-{ID}.jsonl")),
            r#"{"type":"session_meta","payload":{"id":"x","cwd":"/work/repo"}}"#,
        )
        .unwrap();

        let found = transcript(HarnessKind::Codex, home.path(), ID).unwrap();
        assert_eq!(recorded_cwd(&found), Some(PathBuf::from("/work/repo")));
        assert!(transcript(HarnessKind::Codex, home.path(), &ID.replace('3', "4")).is_none());
        assert!(transcript(HarnessKind::Claude, home.path(), ID).is_none());
        let index = scan(HarnessKind::Codex, home.path());
        assert_eq!(index.keys().collect::<Vec<_>>(), [ID]);
        assert_eq!(index[ID].path, found);
    }

    #[test]
    fn a_claude_transcript_is_found_by_its_conversation_id() {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("projects/-work-repo");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join(format!("{ID}.jsonl")),
            "{\"type\":\"summary\"}\n{\"type\":\"user\",\"cwd\":\"/work/repo\"}\n",
        )
        .unwrap();

        let found = transcript(HarnessKind::Claude, home.path(), ID).unwrap();
        assert_eq!(recorded_cwd(&found), Some(PathBuf::from("/work/repo")));
        assert_eq!(scan(HarnessKind::Claude, home.path())[ID].path, found);
    }

    #[test]
    fn a_copied_transcript_lands_at_the_same_place_and_never_replaces_a_newer_one() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        let project = from.path().join("projects/-work-repo");
        fs::create_dir_all(project.join(format!("{ID}/subagents"))).unwrap();
        fs::write(project.join(format!("{ID}.jsonl")), "{\"type\":\"user\"}\n").unwrap();
        fs::write(project.join(format!("{ID}/subagents/a.jsonl")), "{}\n").unwrap();

        let copied = copy_between(HarnessKind::Claude, ID, from.path(), to.path())
            .unwrap()
            .unwrap();
        assert_eq!(
            copied,
            to.path().join(format!("projects/-work-repo/{ID}.jsonl"))
        );
        assert!(to
            .path()
            .join(format!("projects/-work-repo/{ID}/subagents/a.jsonl"))
            .is_file());

        fs::write(&copied, "newer\n").unwrap();
        copy_between(HarnessKind::Claude, ID, from.path(), to.path()).unwrap();
        assert_eq!(fs::read_to_string(&copied).unwrap(), "newer\n");
        assert!(copy_between(HarnessKind::Codex, ID, from.path(), to.path())
            .unwrap()
            .is_none());
    }

    #[test]
    fn claude_cleanup_reads_the_home_setting_or_states_the_default() {
        let home = tempfile::tempdir().unwrap();
        let default = ExpiryPolicy::read(HarnessKind::Claude, Some(home.path()));
        assert_eq!(
            default,
            ExpiryPolicy::ClaudeCleanup {
                days: 30,
                settings: None
            }
        );
        assert_eq!(default.after(0), Some(30 * 86_400));
        fs::write(
            home.path().join("settings.json"),
            r#"{"cleanupPeriodDays":90}"#,
        )
        .unwrap();
        let set = ExpiryPolicy::read(HarnessKind::Claude, Some(home.path()));
        assert_eq!(set.after(0), Some(90 * 86_400));
        assert!(set.describe().contains("settings.json"));
        assert_eq!(ExpiryPolicy::read(HarnessKind::Codex, None).after(0), None);
    }

    #[test]
    fn misses_under_watched_root_cache_until_invalidated() {
        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2026/10/02");
        fs::create_dir_all(&day).unwrap();
        register_watched_root(home.path().join("sessions"));

        let id = "11111111-2222-3333-4444-555555555555";
        assert!(find(HarnessKind::Codex, home.path(), id, Path::new("/work")).is_none());

        // Creating the file without invalidation stays cached as a miss.
        let transcript_path = day.join(format!("rollout-2026-10-02T10-00-00-{id}.jsonl"));
        fs::write(&transcript_path, "{}\n").unwrap();
        assert!(find(HarnessKind::Codex, home.path(), id, Path::new("/work")).is_none());

        // Watcher reporting a create under that home clears the miss so it is found.
        invalidate_misses(Some(&transcript_path));
        assert_eq!(
            find(HarnessKind::Codex, home.path(), id, Path::new("/work")),
            Some(transcript_path)
        );
    }
}
