//! Read identity without preparing Work, claiming a client, or inferring remote
//! absence. The read timestamp is not planning freshness or execution admission.
use std::path::Path;

use loopflow_model::durable::RepositoryId;
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::StoreResult;
use serde::{Deserialize, Serialize};

use crate::store::SharedStore;

use super::run::{select_execution_work, select_work, WorkSelection};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ContextFact {
    Bound { value: String, source: String },
    Unbound,
    Unavailable { reason: String },
}

pub fn repository_fact(
    store: &SqliteStore,
    path: &str,
    work_repository: Option<&RepositoryId>,
) -> StoreResult<ContextFact> {
    if let Some(id) = work_repository {
        let source = match store.plan_selected_at(path, id)? {
            Some(true) => "selected_plan",
            Some(false) => "earlier_id",
            None => "work",
        };
        return Ok(ContextFact::bound(id, source));
    }
    Ok(store
        .repository_id(path)?
        .map(|id| ContextFact::bound(id, "selected_plan"))
        .unwrap_or(ContextFact::Unbound))
}

impl ContextFact {
    pub fn bound(value: impl ToString, source: &str) -> Self {
        Self::Bound {
            value: value.to_string(),
            source: source.into(),
        }
    }

    fn unavailable(reason: impl ToString) -> Self {
        Self::Unavailable {
            reason: reason.to_string(),
        }
    }

    fn render(&self) -> String {
        match self {
            Self::Bound { value, source } => format!("{value} ({source})"),
            Self::Unbound => "unbound".into(),
            Self::Unavailable { reason } => format!("unavailable: {reason}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextExplanation {
    pub observed_at: i64,
    pub machine: ContextFact,
    pub repository: ContextFact,
    pub repository_path: ContextFact,
    pub checkout: ContextFact,
    pub execution_machine: ContextFact,
    pub wave: ContextFact,
    pub task: ContextFact,
    pub session: ContextFact,
    pub process: ContextFact,
    #[serde(deserialize_with = "Option::deserialize")]
    pub tracker_synced_at: Option<i64>,
}

impl ContextExplanation {
    pub fn empty() -> Self {
        Self {
            observed_at: time::OffsetDateTime::now_utc().unix_timestamp(),
            machine: ContextFact::Unbound,
            repository: ContextFact::Unbound,
            repository_path: ContextFact::Unbound,
            checkout: ContextFact::Unbound,
            execution_machine: ContextFact::Unbound,
            wave: ContextFact::Unbound,
            task: ContextFact::Unbound,
            session: ContextFact::Unbound,
            process: ContextFact::Unbound,
            tracker_synced_at: None,
        }
    }

    pub fn unavailable(reason: impl ToString) -> Self {
        let fact = ContextFact::unavailable(reason);
        Self {
            machine: fact.clone(),
            repository: fact.clone(),
            repository_path: fact.clone(),
            checkout: fact.clone(),
            execution_machine: fact.clone(),
            wave: fact.clone(),
            task: fact.clone(),
            session: fact.clone(),
            process: fact,
            ..Self::empty()
        }
    }

    pub fn render(&self) -> String {
        let mut lines = vec![format!(
            "Identity reading: {} (not start permission)",
            self.observed_at
        )];
        for (label, fact) in [
            ("Machine", &self.machine),
            ("Repository", &self.repository),
            ("Repository path", &self.repository_path),
            ("Checkout", &self.checkout),
            ("Execution Machine", &self.execution_machine),
            ("Work area", &self.wave),
            ("Work", &self.task),
            ("Session", &self.session),
            ("Process", &self.process),
        ] {
            lines.push(format!("{label}: {}", fact.render()));
        }
        lines.push(format!(
            "Tracker synced: {}",
            self.tracker_synced_at
                .map(|at| at.to_string())
                .unwrap_or_else(|| "unknown".into())
        ));
        lines.join("\n")
    }
}

/// Explicit subjects and checkout inference share the launch identity reader.
/// A Session argument names recorded history; it never requests takeover.
pub async fn explain_context(
    store: &SharedStore,
    cwd: &Path,
    work: WorkSelection<'_>,
    session: Option<&str>,
) -> ContextExplanation {
    let mut report = ContextExplanation::empty();
    if let Err(error) = read_context(store, cwd, work, session, &mut report).await {
        // Preserve independently read provenance; failure never becomes unbound.
        let failure = ContextFact::unavailable(error);
        for fact in [
            &mut report.repository,
            &mut report.repository_path,
            &mut report.checkout,
            &mut report.execution_machine,
            &mut report.wave,
            &mut report.task,
        ] {
            if matches!(fact, ContextFact::Unbound) {
                *fact = failure.clone();
            }
        }
    }
    report
}

async fn read_context(
    store: &SharedStore,
    cwd: &Path,
    work: WorkSelection<'_>,
    session: Option<&str>,
    report: &mut ContextExplanation,
) -> anyhow::Result<()> {
    let local = match store.local_machine().await {
        Ok(machine) => machine.id,
        Err(error) => {
            report.machine = ContextFact::unavailable(&error);
            return Err(error.into());
        }
    };
    report.machine = ContextFact::bound(&local, "observing_machine");
    let mut directory = cwd.to_path_buf();
    let mut source = "checkout";
    let mut session_record = None;
    if let Some(selector) = session {
        let record = match super::session::session_by_id(store, selector).await {
            Ok(Some(record)) => record,
            result => {
                let error = result.err().map(|e| e.to_string()).unwrap_or_else(|| {
                    format!("Session {selector} is not recorded on this Machine")
                });
                report.session = ContextFact::unavailable(&error);
                anyhow::bail!(error);
            }
        };
        report.session = ContextFact::bound(&record.id, "explicit");
        directory = record.cwd.clone();
        source = "session_checkout";
        session_record = Some(record);
    } else if let Some(id) = crate::journal::current_lf_process_id() {
        report.process = ContextFact::bound(id, "inspecting_process");
    }
    let session_task = if let Some(record) = &session_record {
        store.sqlite.session_task(&record.id)?
    } else {
        None
    };
    let named = match &session_record {
        Some(record) => match store.sqlite.primary_scope(&record.id)? {
            Some(crate::session::PrimaryScope::Named(work)) => Some(work.to_string()),
            _ => None,
        },
        None => None,
    };
    if let Some(selector) = work
        .wave
        .or(named.as_deref())
        .filter(|_| work.task.is_none() && session_task.is_none())
    {
        let selected = super::session::primary::named_work(store, &directory, selector)?;
        let task = store
            .sqlite
            .task(&selected.id)?
            .ok_or_else(|| anyhow::anyhow!("Work {} is unavailable", selected.id))?;
        let repo = super::task::repository_for_task(store, &task)?;
        report.wave = ContextFact::bound(
            &selected.id,
            if named.is_some() {
                "session_membership"
            } else {
                "explicit"
            },
        );
        report.repository = repository_fact(
            &store.sqlite,
            &repo.to_string_lossy(),
            Some(&task.repository_id),
        )?;
        report.repository_path = ContextFact::bound(repo.display(), "local_locator");
        report.checkout = match crate::git::worktree_root(&directory) {
            Ok(root) => ContextFact::bound(root.display(), source),
            Err(error) => ContextFact::unavailable(error),
        };
        report.execution_machine = ContextFact::bound(local, "local_checkout");
        return Ok(());
    }
    let session_wave = session_record
        .as_ref()
        .and_then(|s| s.wave_id.as_ref())
        .map(ToString::to_string);
    let selection = WorkSelection {
        task: work.task.or(session_task.as_ref().map(WorkId::as_str)),
        wave: work.wave.or(session_wave.as_deref()),
    };
    let selected = if !selection.is_empty() {
        select_work(store, &directory, selection).await?
    } else if session.is_some() {
        // A repository Session keeps its scope even inside a Task checkout.
        None
    } else {
        select_execution_work(store, &directory).await?
    };
    let work_repository = selected
        .as_ref()
        .and_then(|work| work.task.as_ref())
        .map(|task| &task.repository_id);
    let repo_path = if let Some(selected) = &selected {
        let provenance = if !work.is_empty() {
            "explicit"
        } else if session.is_some() {
            "session_membership"
        } else if selected.from_checkout {
            source
        } else {
            "inherited_declaration"
        };
        report.wave = selected
            .wave
            .as_ref()
            .map(|wave| ContextFact::bound(wave.id(), provenance))
            .unwrap_or(ContextFact::Unbound);
        let selected_repo = match &selected.task {
            Some(task) => Some(
                crate::ops::task::repository_for_task(store, task)?
                    .display()
                    .to_string(),
            ),
            None => selected.wave.as_ref().map(|wave| wave.repo().to_owned()),
        };
        if let Some(task) = &selected.task {
            report.task = ContextFact::bound(&task.id, provenance);
            report.tracker_synced_at = task.tracker_synced_at;
            if let Some(checkout) = store.task_checkout(&task.id).await? {
                report.checkout =
                    ContextFact::bound(checkout.worktree.display(), "recorded_checkout");
                report.execution_machine =
                    ContextFact::bound(store.local_machine().await?.id, "recorded_checkout");
            } else {
                // Local absence is not a distributed negative observation.
                report.execution_machine = ContextFact::unavailable(
                    "No local execution location; peer execution has not been observed",
                );
            }
        } else if work.wave.is_some() {
            let repo = Path::new(
                selected_repo
                    .as_deref()
                    .expect("selected Wave has a repository"),
            );
            if !crate::repository::discover(repo).is_ok_and(|repo| {
                crate::repository::discover(&directory).is_ok_and(|other| other == repo)
            }) {
                directory = repo.to_path_buf();
                source = "wave_repository";
            }
        }
        selected_repo
    } else {
        crate::repository::discover(&directory)
            .ok()
            .map(|repo| repo.to_string())
    };
    if matches!(report.task, ContextFact::Unbound) {
        match crate::git::worktree_root(&directory) {
            Ok(root) => {
                report.checkout = ContextFact::bound(root.display(), source);
                report.execution_machine = ContextFact::bound(local, "local_checkout");
            }
            Err(error) if work.wave.is_some() || session.is_some() => {
                report.checkout = ContextFact::unavailable(error);
                report.execution_machine =
                    ContextFact::unavailable("Selected location is not available locally");
            }
            Err(_) => {}
        }
    }
    if let Some(path) = repo_path {
        report.repository_path = ContextFact::bound(&path, "local_locator");
        report.repository = repository_fact(&store.sqlite, &path, work_repository)?;
    }
    Ok(())
}
