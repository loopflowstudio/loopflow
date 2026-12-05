//! Adding, removing and renaming Waves: one lifecycle for the CLI and Desktop.
//!
//! Named Work lives in the planning store.

pub mod recovery;

use std::path::{Path, PathBuf};

use crate::work::wave::lifecycle::{Identity, Operation};

use serde::{Deserialize, Serialize};

use crate::ops::{OpsError, OpsResult};
use crate::store::Store;
use crate::work::wave::Wave;
use loopflow_model::id::WaveId;
use loopflow_storage::sqlite::tracker_actions::ActionOwner;

fn lifecycle_error(message: impl ToString) -> OpsError {
    OpsError::Message(message.to_string())
}

/// What happened to the authored files on the main checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AuthoredFiles {
    Committed { commit: String },
    Unchanged,
    Uncommitted { reason: String },
}

/// `lf wave add --json`: the receipt Desktop and the CLI both show. `summary`
/// holds what is left to do after the add, one sentence per line; empty when
/// nothing is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaveAdded {
    pub id: WaveId,
    pub name: String,
    pub created: bool,
    pub main_checkout: PathBuf,
    pub files: AuthoredFiles,
    pub summary: Vec<String>,
}

/// Register a Wave and provision its tracker Project through the legacy command.
pub async fn add(repo: &Path, name: &str, objective: Option<&str>) -> OpsResult<WaveAdded> {
    let store = super::planning_sync::planning_store().await?;
    let main = crate::repository::discover(repo).map_err(lifecycle_error)?;
    let added = {
        let _lifecycle = recovery::lock_async(main.as_path()).await?;
        add_local(&store, main.as_path(), name, objective).await?
    };
    sync_wave_project(&store, &main.to_string(), &added.id).await?;
    super::tracker::create_wave_project(&store, &added.main_checkout, &added.id)
        .await
        .map_err(|error| {
            let retry = super::tracker::make_project_command(&added.name);
            lifecycle_error(format!(
                "wave/{} has no tracker Project yet: {}. Run `{retry}` to make it.",
                added.name,
                error.to_string().trim_end_matches('.'),
            ))
        })?;
    Ok(added)
}

/// Save the area and its brief under the caller's lifecycle lock.
pub(crate) async fn add_local(
    store: &Store,
    main: &Path,
    name: &str,
    objective: Option<&str>,
) -> OpsResult<WaveAdded> {
    let locator = crate::work::wave::discover(main, name).map_err(lifecycle_error)?;
    let (id, created) = crate::work::wave::bootstrap::ensure_named_wave(
        &store.sqlite,
        &main.to_string_lossy(),
        locator.slug(),
        objective.map(str::trim).filter(|text| !text.is_empty()),
    )
    .map_err(lifecycle_error)?;
    let wave = store
        .get_wave(&id)
        .await
        .map_err(lifecycle_error)?
        .ok_or_else(|| lifecycle_error("saved Wave is missing"))?;
    Ok(WaveAdded {
        id,
        name: wave.slug().to_owned(),
        created,
        main_checkout: main.to_path_buf(),
        files: AuthoredFiles::Unchanged,
        summary: Vec::new(),
    })
}

async fn sync_wave_project(store: &Store, repo: &str, wave: &WaveId) -> OpsResult<()> {
    let project = store.sqlite.wave_project(wave).map_err(lifecycle_error)?;
    super::planning_sync::sync_after_save(store, repo, Some(&ActionOwner::Project(project))).await;
    Ok(())
}

pub fn render_added(added: &WaveAdded) -> String {
    let headline = if added.created {
        format!("Added Wave {}", added.name)
    } else {
        format!("{} already exists", added.name)
    };
    std::iter::once(headline)
        .chain(added.summary.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Register the authored Wave directories of `repo`'s main checkout that the
/// planning store does not know yet. Desktop lists only what the store knows, so
/// this runs when a repository joins the portfolio and before `lf wave connect
/// --all`; a directory of a removed Wave stays removed.
pub async fn register_authored(repo: &Path) -> OpsResult<()> {
    let main = crate::repository::discover(repo).map_err(lifecycle_error)?;
    let store = super::planning_sync::planning_store().await?;
    crate::work::wave::bootstrap::register_authored_waves(&store.sqlite, &main.to_string())
        .map_err(lifecycle_error)
}

/// The live Wave `name` addresses: Desktop names a Wave by its id, which survives
/// a concurrent rename; the CLI by its address in this repository.
fn resolve_wave(store: &Store, main: &Path, name: &str) -> OpsResult<Option<Wave>> {
    match WaveId::parse(name) {
        Ok(id) => store.sqlite.get_wave(&id).map_err(lifecycle_error),
        Err(_) => {
            let locator = crate::work::wave::discover(main, name).map_err(lifecycle_error)?;
            store.sqlite.get_wave_at(&locator).map_err(lifecycle_error)
        }
    }
}

/// Capture the live subtree before changing its addresses or retiring it.
/// Retries use the saved identities, since live-child reads exclude retired Waves.
fn wave_subtree(store: &Store, root: Wave) -> OpsResult<Vec<Wave>> {
    let mut waves = vec![root];
    let mut next = 0;
    while next < waves.len() {
        if !waves[next].is_retired() {
            waves.extend(
                store
                    .sqlite
                    .list_child_waves(waves[next].id())
                    .map_err(lifecycle_error)?,
            );
        }
        next += 1;
    }
    Ok(waves)
}

/// Commit the repository configuration selected by tracker connection.
pub(crate) fn commit_authored(main: &Path, paths: &[String], message: &str) -> AuthoredFiles {
    let mut status = vec!["status", "--porcelain", "--"];
    status.extend(paths.iter().map(String::as_str));
    match crate::git::git_stdout(main, &status) {
        Ok(changes) if changes.trim().is_empty() => return AuthoredFiles::Unchanged,
        Ok(_) => {}
        Err(error) => {
            return AuthoredFiles::Uncommitted {
                reason: error.to_string(),
            }
        }
    }
    if crate::git::git_stdout(main, &["symbolic-ref", "-q", "HEAD"]).is_err() {
        return AuthoredFiles::Uncommitted {
            reason: format!("{} is not on a branch", main.display()),
        };
    }
    match crate::ops::commit_selected(main, paths, Some(message))
        .map_err(lifecycle_error)
        .and_then(|()| {
            crate::git::git_stdout(main, &["rev-parse", "HEAD"]).map_err(lifecycle_error)
        }) {
        Ok(commit) => AuthoredFiles::Committed {
            commit: commit.trim().to_string(),
        },
        // A concurrent lifecycle command may have committed the same files.
        Err(_) if crate::git::git_stdout(main, &status).is_ok_and(|s| s.trim().is_empty()) => {
            AuthoredFiles::Unchanged
        }
        Err(error) => AuthoredFiles::Uncommitted {
            reason: error.to_string(),
        },
    }
}

// ── Remove ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RemovalTask {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub started: bool,
}

/// The preview Desktop and the CLI render before removal, and the receipt after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaveRemoval {
    pub id: WaveId,
    pub name: String,
    pub preview: bool,
    pub already_removed: bool,
    /// Where open Tasks go: the parent Wave, or the repository when `None`.
    pub destination: Option<String>,
    /// The Wave and every child Wave that retires with it.
    pub waves: Vec<String>,
    pub moved: Vec<RemovalTask>,
    pub deleted: Vec<RemovalTask>,
    pub completed_tasks: usize,
    pub sessions: usize,
    pub has_files: bool,
    /// Retained for clients that decoded the released removal preview.
    pub uncommitted: Vec<String>,
    /// `None` in a preview.
    pub files: Option<AuthoredFiles>,
    pub summary: Vec<String>,
}

/// Retire a Wave and its child Waves. Open Tasks move to the parent Wave (or the
/// repository); `delete_backlog` deletes the unstarted ones instead. Each step is
/// idempotent, so re-running finishes an interrupted removal. Synchronous because
/// the Task moves and deletes block on their own runtime.
pub fn remove(
    repo: &Path,
    name: &str,
    preview: bool,
    delete_backlog: bool,
) -> OpsResult<WaveRemoval> {
    let main = crate::repository::discover(repo).map_err(lifecycle_error)?;
    let repo_key = main.to_string();
    let main = main.as_path().to_path_buf();
    let store = crate::runtime::block_on(super::planning_sync::planning_store())?;
    let _lifecycle = recovery::lock(&main)?;
    if !preview {
        if let Some(wave) =
            resolve_wave(&store, &main, name)?.filter(|wave| wave.repo() == repo_key)
        {
            crate::work::wave::bootstrap::import_wave(&store.sqlite, &repo_key, wave.slug())
                .map_err(lifecycle_error)?;
        }
    }
    let operations = store
        .sqlite
        .wave_operations(&repo_key, "remove")
        .map_err(lifecycle_error)?;
    let pending = operations
        .iter()
        .find(|operation| !operation.complete() && operation.matches(name, None));
    // An unfinished request retains its identity even when the address is reused.
    let wave = if let Some(operation) = pending {
        store
            .sqlite
            .get_wave(&operation.waves[0].id)
            .map_err(lifecycle_error)?
    } else {
        resolve_wave(&store, &main, name)?
    };
    let wave = match wave {
        Some(wave) => wave,
        None => {
            let locator = crate::work::wave::discover(&main, name).map_err(lifecycle_error)?;
            store
                .sqlite
                .retired_wave_at(&locator)
                .map_err(lifecycle_error)?
                .ok_or_else(|| lifecycle_error(format!("no Wave {name} here")))?
        }
    };
    let saved = pending.or_else(|| {
        operations
            .iter()
            .find(|operation| &operation.waves[0].id == wave.id())
    });
    let already_removed = wave.is_retired();
    let subtree = if let Some(operation) = saved {
        operation
            .waves
            .iter()
            .map(|identity| {
                store
                    .sqlite
                    .get_wave(&identity.id)
                    .map_err(lifecycle_error)?
                    .ok_or_else(|| lifecycle_error(format!("Wave {} is missing", identity.id)))
            })
            .collect::<OpsResult<Vec<_>>>()?
    } else {
        wave_subtree(&store, wave.clone())?
    };
    if !preview && !already_removed && wave.repo() == repo_key {
        for wave in &subtree {
            crate::work::wave::bootstrap::import_wave(&store.sqlite, &repo_key, wave.slug())
                .map_err(lifecycle_error)?;
        }
    }
    let parent_id = saved.map_or_else(
        || wave.parent_wave_id().cloned(),
        |operation| operation.destination.clone(),
    );
    let destination = match &parent_id {
        Some(parent) => store
            .sqlite
            .get_wave(parent)
            .map_err(lifecycle_error)?
            .filter(|parent| !parent.is_retired())
            .map(|parent| parent.slug().to_string()),
        None => None,
    };
    let delete_backlog = saved.map_or(delete_backlog, |operation| operation.delete_backlog);
    let ids: Vec<WaveId> = subtree.iter().map(|wave| wave.id().clone()).collect();
    let mut moved = Vec::new();
    let mut deleted = Vec::new();
    let mut completed_tasks = 0;
    for id in &ids {
        for task in store.sqlite.list_tasks(Some(id)).map_err(lifecycle_error)? {
            let state = store.sqlite.task_state(&task.id).map_err(lifecycle_error)?;
            if state.is_terminal() {
                completed_tasks += 1;
                continue;
            }
            let started = state != crate::durable::TaskState::Unstarted;
            let line = RemovalTask {
                id: task.id.to_string(),
                identifier: task.identifier,
                title: task.title,
                started,
            };
            if delete_backlog && !started {
                deleted.push(line);
            } else {
                moved.push(line);
            }
        }
    }
    let sessions = store
        .sqlite
        .wave_session_count(&ids)
        .map_err(lifecycle_error)?;
    let slugs: Vec<String> = saved.map_or_else(
        || subtree.iter().map(|wave| wave.slug().to_string()).collect(),
        |operation| {
            operation
                .waves
                .iter()
                .map(|wave| wave.slug.clone())
                .collect()
        },
    );
    let mut receipt = WaveRemoval {
        id: wave.id().clone(),
        name: saved.map_or_else(
            || wave.slug().to_string(),
            |operation| operation.from.clone(),
        ),
        preview,
        already_removed,
        destination,
        waves: slugs,
        moved,
        deleted,
        completed_tasks,
        sessions,
        has_files: false,
        uncommitted: Vec::new(),
        files: None,
        summary: Vec::new(),
    };
    if preview {
        receipt.summary = removal_summary(&receipt);
        return Ok(receipt);
    }

    let mut operation = if let Some(operation) = saved {
        operation.clone()
    } else {
        let operation = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            repo: repo_key.clone(),
            source_repo: wave.repo().to_string(),
            kind: "remove".into(),
            from: receipt.name.clone(),
            to: String::new(),
            target_repo: repo_key.clone(),
            waves: subtree.iter().map(Identity::from).collect(),
            destination: parent_id,
            delete_backlog,
            planning_done: false,
        };
        recovery::save(&operation, &store)?;
        operation
    };

    // Tasks first: nothing retires until every open Task has its disposition.
    let total = receipt.moved.len() + receipt.deleted.len();
    let mut done = 0;
    for task in &receipt.deleted {
        super::task::task_delete(&main, &task.id)
            .map_err(|error| interrupted(&receipt.name, done, total, task, error))?;
        done += 1;
    }
    for task in &receipt.moved {
        super::task::task_move_membership(&main, &task.id, receipt.destination.as_deref())
            .map_err(|error| interrupted(&receipt.name, done, total, task, error))?;
        done += 1;
    }
    if subtree.iter().any(|wave| !wave.is_retired()) {
        store
            .sqlite
            .retire_waves(&ids, "removed")
            .map_err(lifecycle_error)?;
        crate::runtime::block_on(super::planning_sync::sync_after_save(
            &store, &repo_key, None,
        ));
    }

    operation.planning_done = true;
    recovery::save(&operation, &store)?;

    receipt.files = Some(AuthoredFiles::Unchanged);
    receipt.summary = removal_summary(&receipt);
    Ok(receipt)
}

fn interrupted(
    wave: &str,
    done: usize,
    total: usize,
    task: &RemovalTask,
    error: OpsError,
) -> OpsError {
    lifecycle_error(format!(
        "{done} of {total} open Tasks moved or deleted; {} could not: {error}. \
         {wave} is not removed yet; run `lf wave remove {wave}` again to continue.",
        task.identifier
    ))
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The sentences both the CLI and Desktop show; Desktop renders them verbatim.
fn removal_summary(removal: &WaveRemoval) -> Vec<String> {
    let name = &removal.name;
    if removal.already_removed {
        return vec![format!("{name} was already removed.")];
    }
    let mut lines = Vec::new();
    let children = removal.waves.len() - 1;
    if children > 0 {
        lines.push(format!(
            "{} ({}) {} with it.",
            count(children, "child Wave", "child Waves"),
            removal.waves[1..].join(", "),
            if removal.preview {
                "will be removed"
            } else {
                "were removed"
            }
        ));
    }
    let open = removal.moved.len() + removal.deleted.len();
    if open == 0 && removal.completed_tasks == 0 && removal.sessions == 0 {
        lines.push(format!("{name} has no Tasks or Sessions."));
    }
    let destination = removal
        .destination
        .as_deref()
        .map_or_else(|| "the repository".to_string(), |parent| parent.to_string());
    if !removal.moved.is_empty() {
        let started = removal.moved.iter().filter(|task| task.started).count();
        let verb = if removal.preview { "move" } else { "moved" };
        let mut line = format!(
            "{} {verb} to {destination}",
            count(removal.moved.len(), "open Task", "open Tasks")
        );
        if started > 0 {
            let verb = if started == 1 { "keeps" } else { "keep" };
            line.push_str(&format!(
                " ({started} started {verb} its worktree, PR and running Graph)"
            ));
        }
        line.push('.');
        lines.push(line);
    }
    if !removal.deleted.is_empty() {
        lines.push(format!(
            "{} {}: {}.",
            count(removal.deleted.len(), "unstarted Task", "unstarted Tasks"),
            if removal.preview {
                "will be deleted"
            } else {
                "deleted"
            },
            removal
                .deleted
                .iter()
                .map(|task| task.identifier.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if removal.completed_tasks > 0 {
        let verb = if removal.completed_tasks == 1 {
            "stays"
        } else {
            "stay"
        };
        lines.push(format!(
            "{} {verb} readable in history.",
            count(removal.completed_tasks, "completed Task", "completed Tasks")
        ));
    }
    if removal.sessions > 0 {
        lines.push(match removal.sessions {
            1 => "The Wave conversation stays in history.".to_string(),
            n => format!("{n} Wave conversations stay in history."),
        });
    }
    if removal.preview {
        let destination = removal.destination.as_deref().unwrap_or("the repository");
        lines.push(format!("Work memory follows {destination}."));
    }
    lines
}

pub fn render_removed(removal: &WaveRemoval) -> String {
    let headline = (!removal.preview && !removal.already_removed)
        .then(|| format!("Removed Wave {}.", removal.name));
    headline
        .into_iter()
        .chain(removal.summary.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n")
}

// ── Rename ─────────────────────────────────────────────────────────────

/// `lf wave rename --json`: the receipt Desktop and the CLI both show. `summary`
/// holds what is left to do after the rename, one sentence per line; empty when
/// nothing is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaveRenamed {
    pub id: WaveId,
    pub from: String,
    pub to: String,
    pub renamed: bool,
    pub files: AuthoredFiles,
    pub summary: Vec<String>,
}

/// Give a Wave a new address and rename its Project.
pub async fn rename(
    repo: &Path,
    wave: &str,
    new_name: Option<&str>,
    target_repo: Option<&Path>,
) -> OpsResult<WaveRenamed> {
    let store = super::planning_sync::planning_store().await?;
    let main = crate::repository::discover(repo)
        .map_err(lifecycle_error)?
        .as_path()
        .to_path_buf();
    let target = new_name
        .map(|name| {
            loopflow_storage::work::wave::normalize_wave_name(name)
                .ok_or_else(|| lifecycle_error(format!("invalid Wave name {name:?}")))
        })
        .transpose()?;
    let _lifecycle = recovery::lock_async(&main).await?;
    let repo_key = main.to_string_lossy().to_string();
    let target_checkout = crate::repository::discover(target_repo.unwrap_or(&main))
        .map_err(lifecycle_error)?
        .to_string();
    if let Some(wave) = resolve_wave(&store, &main, wave)?.filter(|wave| wave.repo() == repo_key) {
        crate::work::wave::bootstrap::import_wave(&store.sqlite, &repo_key, wave.slug())
            .map_err(lifecycle_error)?;
    }
    let operations = store
        .sqlite
        .wave_operations(&repo_key, "rename")
        .map_err(lifecycle_error)?;
    let matching = |operation: &&Operation| {
        operation.matches(wave, target.as_deref()) && operation.target_repo == target_checkout
    };
    let pending = operations
        .iter()
        .filter(matching)
        .find(|operation| !operation.complete());
    let resolved = if let Some(operation) = pending {
        store
            .sqlite
            .get_wave(&operation.waves[0].id)
            .map_err(lifecycle_error)?
    } else {
        resolve_wave(&store, &main, wave)?
    };
    let saved = pending.or_else(|| {
        operations.iter().filter(matching).find(|operation| {
            resolved.as_ref().is_none_or(|current| {
                current.id() == &operation.waves[0].id
                    && current.slug() == operation.to
                    && operation.from != operation.to
            })
        })
    });
    let mut operation = if let Some(operation) = saved {
        operation.clone()
    } else {
        let wave = resolved
            .as_ref()
            .ok_or_else(|| lifecycle_error(format!("no Wave {wave} here")))?;
        if wave.is_retired() {
            return Err(lifecycle_error(format!("Wave {} is retired", wave.id())));
        }
        let from = wave.slug().to_string();
        let source_repo = wave.repo().to_string();
        let to = target.unwrap_or_else(|| from.clone());
        if let Some(existing) = resolve_wave(&store, Path::new(&target_checkout), &to)? {
            if existing.id() != wave.id() {
                return Err(lifecycle_error(format!(
                    "Wave {to} already exists; remove or rename it first"
                )));
            }
        }
        let subtree = wave_subtree(&store, wave.clone())?;
        if source_repo == repo_key {
            for wave in &subtree {
                crate::work::wave::bootstrap::import_wave(&store.sqlite, &repo_key, wave.slug())
                    .map_err(lifecycle_error)?;
            }
        }
        let operation = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            repo: repo_key.clone(),
            source_repo,
            kind: "rename".into(),
            from,
            to,
            target_repo: target_checkout.clone(),
            waves: subtree.iter().map(Identity::from).collect(),
            destination: None,
            delete_backlog: false,
            planning_done: false,
        };
        recovery::save(&operation, &store)?;
        operation
    };
    let renamed_now = !operation.planning_done
        && (operation.from != operation.to || operation.source_repo != operation.target_repo);
    if !operation.planning_done {
        let current = store
            .sqlite
            .get_wave(&operation.waves[0].id)
            .map_err(lifecycle_error)?
            .ok_or_else(|| lifecycle_error("original Wave is missing"))?;
        if current.slug() != operation.to || current.repo() != operation.target_repo {
            if current.slug() != operation.from || current.repo() != operation.source_repo {
                return Err(lifecycle_error(
                    "original Wave moved again; this rename remains pending",
                ));
            }
            crate::work::wave::relocate::relocate_wave(
                &store,
                current.id(),
                &main,
                Some(Path::new(&operation.target_repo)),
                Some(&operation.to),
            )
            .await
            .map_err(lifecycle_error)?;
        }
        operation.planning_done = true;
        recovery::save(&operation, &store)?;
        sync_wave_project(&store, &operation.target_repo, current.id()).await?;
    }
    Ok(WaveRenamed {
        id: operation.waves[0].id.clone(),
        from: operation.from,
        to: operation.to,
        renamed: renamed_now,
        files: AuthoredFiles::Unchanged,
        summary: Vec::new(),
    })
}

pub fn render_renamed(renamed: &WaveRenamed) -> String {
    let headline = if renamed.renamed {
        format!("Renamed Wave {} → {}", renamed.from, renamed.to)
    } else {
        format!("{} is already {}", renamed.from, renamed.to)
    };
    std::iter::once(headline)
        .chain(renamed.summary.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n")
}
