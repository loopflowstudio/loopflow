//! The outbound tracker queue: one row per change a tracker carries, in the
//! store's words. Writers enqueue inside their own transaction; the drain reads
//! unconfirmed rows in `seq` order and records what the tracker answered.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::Value;

use super::planning_write::RecordTarget;
use super::{work_records::PROJECT_DESTINATION, SqliteStore};
use crate::planning::rules::{decide, Decision, Observed, ObservedProject};
use crate::planning::{revision_nanos, StateHistory};
use crate::planning_sync::{ActionOwnerKind, TrackerActionStatus, TrackerKind};
use crate::rows::now_unix;
use crate::{StoreError, StoreResult};

use loopflow_model::id::{WaveId, WorkId};
use loopflow_model::plan::{PublishedPullRequest, WorkValue};

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ActionKind {
    Create,
    Field,
    Order,
    State,
    Comment,
    Delete,
    Link,
}

impl ActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Field => "field",
            Self::Order => "order",
            Self::State => "state",
            Self::Comment => "comment",
            Self::Delete => "delete",
            Self::Link => "link",
        }
    }

    /// `None` for a kind a later lf writes.
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "create" => Self::Create,
            "field" => Self::Field,
            "order" => Self::Order,
            "state" => Self::State,
            "comment" => Self::Comment,
            "delete" => Self::Delete,
            "link" => Self::Link,
            _ => return None,
        })
    }

    /// The action a local change to `value` makes; `None` for values no tracker
    /// carries (bindings, ranks, execution facts). Order and creation are
    /// enqueued by their writers: neither is one field's value.
    pub fn of(value: &WorkValue) -> Option<Self> {
        match value {
            WorkValue::TaskTitle(_)
            | WorkValue::TaskDescription(_)
            | WorkValue::TaskAssignee(_)
            | WorkValue::TaskProject(_)
            | WorkValue::TaskParent(_)
            | WorkValue::ProjectName(_)
            | WorkValue::ProjectSummary(_)
            | WorkValue::ProjectDescription(_)
            | WorkValue::ProjectStatus(_) => Some(Self::Field),
            WorkValue::Disposition(_) => Some(Self::State),
            WorkValue::CommentContent(_) => Some(Self::Comment),
            WorkValue::TaskDeletedAt(Some(_)) => Some(Self::Delete),
            _ => None,
        }
    }

    /// Only the newest unsent value of these is worth sending. A link's
    /// subject names what it links, so a newer one replaces an unsent one.
    fn coalesces(self) -> bool {
        matches!(self, Self::Field | Self::Order | Self::State | Self::Link)
    }
}

/// Where an action stands. Recently retired sends remain visible for a day.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ActionPhase {
    Queued,
    /// Sent with no answer yet; looked for before anything else on its owner.
    Sent,
    Confirmed,
    Retired,
}

impl ActionPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Sent => "sent",
            Self::Confirmed => "confirmed",
            Self::Retired => "retired",
        }
    }

    fn parse(value: &str) -> StoreResult<Self> {
        Ok(match value {
            "queued" => Self::Queued,
            "sent" => Self::Sent,
            "confirmed" => Self::Confirmed,
            "retired" => Self::Retired,
            other => {
                return Err(StoreError::InvalidData(format!(
                    "unknown tracker action phase {other}"
                )))
            }
        })
    }
}

/// What a short save still needs to synchronize at reply time.
#[derive(Debug)]
#[non_exhaustive]
pub enum PendingSync {
    Task(String),
    Repository,
}

/// The tracker object a request addresses.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ActionOwner {
    Wave(WaveId),
    Project(WorkId),
    Task(WorkId),
}

pub(super) const PROJECT_ACTION: &str = "task_id IS NULL AND wave_id IS NULL";

impl ActionOwner {
    fn predicate(&self) -> String {
        match self {
            Self::Project(_) => format!("work_id=?1 AND {PROJECT_ACTION}"),
            _ => format!("{}=?1", self.column()),
        }
    }

    pub fn kind(&self) -> ActionOwnerKind {
        match self {
            Self::Wave(_) => ActionOwnerKind::Wave,
            Self::Project(_) => ActionOwnerKind::Project,
            Self::Task(_) => ActionOwnerKind::Task,
        }
    }

    fn column(&self) -> &'static str {
        match self {
            Self::Wave(_) => "wave_id",
            Self::Project(_) => "work_id",
            Self::Task(_) => "task_id",
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Wave(id) => id.as_str(),
            Self::Project(id) => id.as_str(),
            Self::Task(id) => id.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackerAction {
    pub seq: i64,
    pub id: String,
    pub owner: ActionOwner,
    pub subject: Option<String>,
    pub kind: ActionKind,
    pub value: Value,
    /// `{revision, value}` as the tracker held it at enqueue.
    pub base: Option<Value>,
    pub phase: ActionPhase,
    pub tracker: TrackerKind,
    /// The object a Project action addresses, or the receipt returned for other actions.
    pub remote_id: Option<String>,
    pub confirmed_revision: Option<String>,
    pub error: Option<String>,
    pub sent_at: Option<i64>,
    pub looked_at: Option<i64>,
    pub retired_at: Option<i64>,
}

/// Asana assigns story IDs on POST. Older confirmations stored the local
/// comment UUID instead, so they share the ambiguity of a lost reply.
#[derive(Debug, Default)]
pub struct AsanaCommentReceipts {
    pub story_ids: std::collections::HashSet<String>,
    pub unidentified_bodies: Vec<String>,
}

/// What a Task's `link` action connects it to, named by its subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskLink {
    /// A follow-up relation to another Task, sent once both have tracker objects.
    Relation { id: String, target: WorkId },
    /// The Task's pull request, shown on its tracker item.
    Pr { url: String },
}

const RELATION: &str = "relation:";
const PR: &str = "pr:";

impl TrackerAction {
    pub fn project_destination(&self) -> Option<&str> {
        match self.owner {
            ActionOwner::Project(_) => self.remote_id.as_deref(),
            _ => None,
        }
    }

    /// The former chapter addressed by a send whose reply is still unknown.
    pub(crate) fn sent_project(&self) -> Option<&str> {
        self.base.as_ref()?.get("sent_project")?.as_str()
    }

    /// The link a Task `link` action carries; `None` for every other action.
    pub fn task_link(&self) -> Option<TaskLink> {
        if self.kind != ActionKind::Link || !matches!(self.owner, ActionOwner::Task(_)) {
            return None;
        }
        let subject = self.subject.as_deref()?;
        if let Some(id) = subject.strip_prefix(RELATION) {
            let target = self.value["target"].as_str()?;
            return Some(TaskLink::Relation {
                id: id.to_owned(),
                target: WorkId::parse(target).ok()?,
            });
        }
        subject.strip_prefix(PR).map(|url| TaskLink::Pr {
            url: url.to_owned(),
        })
    }

    /// The text a `comment` action posts.
    pub fn comment_body(&self) -> Option<&str> {
        self.value["value"]["body"].as_str()
    }

    /// The action as a person reads it in `lf repo tracker` and on its Task.
    pub fn status(&self) -> TrackerActionStatus {
        let shown = |value: &Value| match self.kind {
            ActionKind::Field | ActionKind::Comment => value["value"].clone(),
            ActionKind::State => value["value"]["planning_state"].clone(),
            ActionKind::Delete => Value::Bool(true),
            _ => value.clone(),
        };
        TrackerActionStatus {
            id: self.id.clone(),
            seq: Some(self.seq),
            owner_kind: self.owner.kind(),
            owner_id: self.owner.id().to_owned(),
            kind: self.kind,
            change: change_word(
                self.kind,
                self.subject.as_deref(),
                self.value["value"]["planning_state"].as_str(),
            ),
            subject: self.subject.clone(),
            phase: self.phase,
            tracker: self.tracker,
            error: self.error.clone(),
            local_value: shown(&self.value),
            retired_at: self.retired_at,
        }
    }
}

/// What a change does, as a person names it: `title`, `complete`, `comment`.
pub(crate) fn change_word(
    kind: ActionKind,
    subject: Option<&str>,
    planning_state: Option<&str>,
) -> String {
    match (kind, subject) {
        (ActionKind::Field, Some(field)) => field
            .trim_start_matches("task_")
            .trim_start_matches("project_")
            .to_owned(),
        (ActionKind::State, _) => match planning_state {
            Some("completed") => "complete",
            Some("canceled") => "cancel",
            _ => "reopen",
        }
        .to_owned(),
        (kind, _) => kind.as_str().to_owned(),
    }
}

/// How an action leaves the queue.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    Confirmed {
        revision: Option<String>,
        remote_id: Option<String>,
    },
    Retire {
        reason: String,
    },
}

pub(super) const COLUMNS: &str =
    "e.seq,e.id,e.wave_id,e.work_id,e.task_id,e.subject,e.kind,e.value_json,
    e.base_json,e.phase,e.tracker,e.remote_id,e.confirmed_revision,e.error,
    e.sent_at,e.looked_at,e.retired_at";

// Each queued action finds its repository by its Work's primary key.
pub(super) const IN_REPO: &str =
    "EXISTS(SELECT 1 FROM tasks w JOIN repository_plans r ON r.id=w.repository_id
            WHERE w.id=e.work_id AND r.repo=?1)";

/// A row and its owner; the action is `Err` for a kind a later lf wrote.
pub(super) fn read_action(row: &Row<'_>) -> StoreResult<Result<TrackerAction, ActionOwner>> {
    let wave: Option<String> = row.get(2)?;
    let task: Option<WorkId> = row.get(4)?;
    let owner = match (wave, task) {
        (Some(id), None) => ActionOwner::Wave(
            WaveId::parse(&id)
                .map_err(|_| StoreError::InvalidData(format!("invalid Wave id {id}")))?,
        ),
        (None, None) => ActionOwner::Project(row.get(3)?),
        (None, Some(id)) => ActionOwner::Task(id),
        _ => {
            return Err(StoreError::InvalidData(
                "tracker action has no single owner".into(),
            ))
        }
    };
    let kind: String = row.get(6)?;
    let Some(kind) = ActionKind::parse(&kind) else {
        tracing::debug!(%kind, ?owner, "tracker action of an unknown kind holds its owner");
        return Ok(Err(owner));
    };
    let base: Option<String> = row.get(8)?;
    let tracker: String = row.get(10)?;
    Ok(Ok(TrackerAction {
        seq: row.get(0)?,
        id: row.get(1)?,
        owner,
        subject: row.get(5)?,
        kind,
        value: serde_json::from_str(&row.get::<_, String>(7)?)?,
        base: base.map(|base| serde_json::from_str(&base)).transpose()?,
        phase: ActionPhase::parse(&row.get::<_, String>(9)?)?,
        tracker: TrackerKind::parse(&tracker)?,
        remote_id: row.get(11)?,
        confirmed_revision: row.get(12)?,
        error: row.get(13)?,
        sent_at: row.get(14)?,
        looked_at: row.get(15)?,
        retired_at: row.get(16)?,
    }))
}

/// Open tracker lines leave a repository’s queue when it joins a hub.
pub(super) fn retire_replica_actions(conn: &Connection, repo: &str) -> StoreResult<()> {
    conn.execute(
        &format!("UPDATE tracker_actions AS e SET phase='retired',error='the hub took over tracker delivery'
                 WHERE phase IN ('queued','sent') AND {IN_REPO}"),
        [repo],
    )?;
    Ok(())
}

/// The tracker an owner's actions go to: its binding's, else, for a Task, its
/// pending creation's. An owner with neither enqueues nothing; a Project's
/// binding sends its order then (`planning_order::send_local_order_in`).
pub(crate) fn owner_tracker(
    conn: &Connection,
    owner: &ActionOwner,
) -> StoreResult<Option<TrackerKind>> {
    let table = match owner {
        ActionOwner::Task(_) | ActionOwner::Project(_) => "tasks",
        ActionOwner::Wave(_) => "waves",
    };
    if let Some(repo) = super::plan_carriers::owner_repo(conn, table, owner.id())? {
        if super::plan_carriers::has_carrier(conn, &repo)? {
            return Ok(None);
        }
    }
    let bound: Option<Option<String>> = match owner {
        ActionOwner::Task(id) => conn
            .query_row(
                "SELECT COALESCE(
                    (SELECT l.provider FROM work_links l WHERE l.work_id=t.id AND l.domain='tracker'
                     AND l.external_kind IN ('issue','task') AND l.external_id=t.external_issue_id
                     AND l.unlinked_at IS NULL LIMIT 1),
                    (SELECT o.tracker FROM tracker_items o JOIN repository_plans r ON r.repo=o.repo
                     WHERE r.id=t.repository_id AND o.id=t.external_issue_id LIMIT 1))
                 FROM tasks t WHERE t.id=?1 AND t.external_issue_id IS NOT NULL",
                [id.as_str()],
                |row| row.get(0),
            )
            .optional()?,
        ActionOwner::Project(id) => super::work_records::project_provider(conn, id)?.map(Some),
        ActionOwner::Wave(_) => None,
    };
    let tracker = match (bound, owner) {
        // A binding acquired before observations recorded their tracker.
        (Some(tracker), _) => Some(tracker.unwrap_or_else(|| "linear".into())),
        (None, ActionOwner::Project(_)) => None,
        (None, _) => conn
            .query_row(
                &format!(
                    "SELECT tracker FROM tracker_actions WHERE {}=?1 AND kind='create'
                     AND phase!='retired' ORDER BY seq DESC LIMIT 1",
                    owner.column()
                ),
                [owner.id()],
                |row| row.get(0),
            )
            .optional()?,
    };
    tracker
        .map(|tracker: String| TrackerKind::parse(&tracker))
        .transpose()
}

/// Add one action for a bound or creating owner, retiring older unsent values
/// of the same subject. Returns the action id, or `None` when no tracker carries
/// this owner.
pub(crate) fn enqueue(
    conn: &Connection,
    owner: &ActionOwner,
    kind: ActionKind,
    subject: Option<&str>,
    value: &Value,
    base: Option<&Value>,
) -> StoreResult<Option<String>> {
    let Some(tracker) = owner_tracker(conn, owner)? else {
        return Ok(None);
    };
    insert(conn, owner, kind, subject, value, base, tracker).map(Some)
}

pub(super) fn enqueue_edit(
    conn: &Connection,
    owner: &ActionOwner,
    value: &WorkValue,
    comment: Option<&str>,
) -> StoreResult<()> {
    let Some(kind) = ActionKind::of(value) else {
        return Ok(());
    };
    if kind == ActionKind::Delete && withdraw_unsent(conn, owner, "deleted before it was sent")? {
        return Ok(());
    }
    let subject = match kind {
        ActionKind::Field => Some(value.field()),
        _ => comment,
    };
    let Some(tracker) = owner_tracker(conn, owner)? else {
        return Ok(());
    };
    let destination;
    let value = if matches!(value, WorkValue::TaskProject(_)) {
        destination = project_move(conn, owner.id(), tracker)?;
        &destination
    } else {
        value
    };
    enqueue_bound(conn, owner, tracker, kind, subject, value)
}

fn enqueue_bound(
    conn: &Connection,
    owner: &ActionOwner,
    tracker: TrackerKind,
    kind: ActionKind,
    subject: Option<&str>,
    value: &WorkValue,
) -> StoreResult<()> {
    let base = action_baseline(conn, owner, kind, value, tracker.as_str())?
        .map(serde_json::to_value)
        .transpose()?;
    insert(
        conn,
        owner,
        kind,
        subject,
        &serde_json::to_value(value)?,
        base.as_ref(),
        tracker,
    )?;
    Ok(())
}

/// Deleting an owner whose creation never left: the tracker has nothing to
/// trash, so its unsent actions retire instead of creating it to delete it.
/// A creation already sent may exist there, so its deletion still goes.
fn withdraw_unsent(conn: &Connection, owner: &ActionOwner, reason: &str) -> StoreResult<bool> {
    let unbound = match owner {
        ActionOwner::Task(_) => {
            "NOT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND external_issue_id IS NOT NULL)"
        }
        ActionOwner::Project(_) | ActionOwner::Wave(_) => return Ok(false),
    };
    let column = owner.column();
    let unsent: bool = conn.query_row(
        &format!(
            "SELECT {unbound}
                AND EXISTS(SELECT 1 FROM tracker_actions WHERE {column}=?1 AND kind='create' AND phase='queued')
                AND NOT EXISTS(SELECT 1 FROM tracker_actions WHERE {column}=?1 AND kind='create' AND phase<>'queued' AND phase<>'retired')"
        ),
        [owner.id()],
        |row| row.get(0),
    )?;
    if unsent {
        conn.execute(
            &format!(
                "UPDATE tracker_actions SET phase='retired',error=?2
                 WHERE {column}=?1 AND phase='queued'"
            ),
            params![owner.id(), reason],
        )?;
    }
    Ok(unsent)
}

/// Retire unsent actions for a removed Wave's Project and stranded Tasks.
pub(crate) fn retire_wave_in(conn: &Connection, wave: &WaveId) -> StoreResult<()> {
    conn.execute(
        &format!(
            "UPDATE tracker_actions SET phase='retired', error='its Wave was removed'
         WHERE phase='queued' AND work_id=?1 AND {PROJECT_ACTION}"
        ),
        [wave],
    )?;
    retire_stranded_tasks_in(conn, wave.as_str())
}

/// Holds for a Task `t` the tracker can never create: it has no issue and
/// stays in a removed Wave's Project the tracker does not hold.
fn stranded_task(provider: &str) -> String {
    let area = crate::work::ancestry::nearest_area("t.id");
    let link = crate::work::ancestry::inherited_project_link("t.id", provider);
    format!(
        "t.external_issue_id IS NULL AND {link} IS NULL
         AND EXISTS(SELECT 1 FROM tasks w WHERE w.id={area} AND w.abandoned_at IS NOT NULL)"
    )
}

/// Retire the unsent actions of `wave`'s stranded Tasks: the completed Tasks
/// a removed Wave keeps, once its Project is not (or no longer) the
/// tracker's. They stay readable here.
pub(crate) fn retire_stranded_tasks_in(conn: &Connection, wave: &str) -> StoreResult<()> {
    let placement = crate::work::ancestry::placement_subtree("?1", "NULL");
    let stranded = stranded_task("e.tracker");
    conn.execute(
        &format!(
            "{placement} UPDATE tracker_actions AS e SET phase='retired', error='its Wave was removed'
             WHERE phase='queued' AND task_id IN (SELECT id FROM placement)
               AND EXISTS(SELECT 1 FROM tasks t WHERE t.id=e.task_id AND {stranded})"
        ),
        [wave],
    )?;
    Ok(())
}

/// The owner's tracker observation, joined from its binding.
fn observation_source(owner: &ActionOwner) -> Option<&'static str> {
    match owner {
        ActionOwner::Task(_) => Some(
            "tasks t JOIN repository_plans w ON w.id=t.repository_id
             JOIN tracker_items o ON o.repo=w.repo AND o.tracker=?2 AND o.id=t.external_issue_id
             WHERE t.id=?1",
        ),
        ActionOwner::Project(_) => Some(
            "work_links l
             JOIN repository_plans r ON r.id=l.repo_id
             JOIN tracker_projects o ON (o.repo,o.tracker,o.id)=(r.repo,l.provider,l.external_id)
             WHERE l.work_id=?1 AND l.provider=?2 AND l.domain='tracker'
                AND l.external_kind='project' AND l.unlinked_at IS NULL",
        ),
        ActionOwner::Wave(_) => None,
    }
}

/// `Some(revision)` when the owner has an observation at all.
fn observed_revision(
    conn: &Connection,
    owner: &ActionOwner,
    tracker: &str,
) -> StoreResult<Option<Option<String>>> {
    let Some(source) = observation_source(owner) else {
        return Ok(None);
    };
    Ok(conn
        .query_row(
            &format!("SELECT o.revision FROM {source}"),
            params![owner.id(), tracker],
            |row| row.get(0),
        )
        .optional()?)
}

#[derive(serde::Serialize)]
struct PlanningBaseline {
    revision: Option<String>,
    value: Value,
}

fn state_baseline(
    conn: &Connection,
    owner: &ActionOwner,
    tracker: &str,
) -> StoreResult<Option<PlanningBaseline>> {
    let ActionOwner::Task(id) = owner else {
        return Ok(None);
    };
    Ok(conn
        .query_row(
            &format!(
                "SELECT o.revision,o.state,o.completed,o.completed_at FROM {}",
                observation_source(owner).expect("a Task has an observation source")
            ),
            params![id.as_str(), tracker],
            |row| {
                Ok(PlanningBaseline {
                    revision: row.get(0)?,
                    value: serde_json::json!(WorkValue::Disposition(
                        loopflow_model::plan::Disposition {
                            planning_state: row.get(1)?,
                            planning_completed: i64::from(row.get::<_, bool>(2)?),
                            planning_completed_at: row.get(3)?,
                        }
                    )),
                })
            },
        )
        .optional()?)
}

// Read only the edited field's observation. Prose keeps its own revision;
// an explicitly null membership is distinct from an omitted observation.
fn field_baseline(
    conn: &Connection,
    owner: &ActionOwner,
    edit: &WorkValue,
    tracker: &str,
) -> StoreResult<Option<PlanningBaseline>> {
    let Some(source) = observation_source(owner) else {
        return Ok(None);
    };
    let project = "COALESCE((
        SELECT l.work_id FROM work_links l
        WHERE l.repo_id=w.id AND l.external_id=o.claimed_project_id
            AND l.domain='tracker' AND l.provider=o.tracker AND l.external_kind='project'
            AND l.unlinked_at IS NULL),o.claimed_project_id)";
    let (column, presence) = match edit {
        WorkValue::TaskTitle(_) | WorkValue::ProjectName(_) => ("o.name", "o.name IS NOT NULL"),
        WorkValue::TaskDescription(_) => ("o.description", "o.description IS NOT NULL"),
        WorkValue::ProjectDescription(_) => {
            ("o.description", "o.description_observed_at IS NOT NULL")
        }
        WorkValue::ProjectSummary(_) => ("o.summary", "o.summary IS NOT NULL"),
        WorkValue::ProjectStatus(_) => ("o.status", "o.status IS NOT NULL"),
        WorkValue::TaskAssignee(_) => ("o.assignee", "o.assignee_observed"),
        WorkValue::TaskProject(_) => (project, "o.project_id_observed"),
        WorkValue::TaskParent(_) => (
            "(SELECT id FROM tasks WHERE external_issue_id=o.parent_id)",
            "o.parent_id_observed",
        ),
        _ => return Ok(None),
    };
    let revision = if matches!(edit, WorkValue::ProjectDescription(_)) {
        "o.description_revision"
    } else {
        "o.revision"
    };
    let mut query = conn.prepare_cached(&format!(
        "SELECT {revision},{column} FROM {source} AND {presence}"
    ))?;
    let baseline = query
        .query_and_then(
            params![owner.id(), tracker],
            |row| -> StoreResult<PlanningBaseline> {
                let value = Value::from(row.get::<_, Option<String>>(1)?);
                Ok(PlanningBaseline {
                    revision: row.get(0)?,
                    value: serde_json::json!({"field": edit.field(), "value": value}),
                })
            },
        )?
        .next()
        .transpose();
    baseline
}

fn action_baseline(
    conn: &Connection,
    owner: &ActionOwner,
    kind: ActionKind,
    value: &WorkValue,
    tracker: &str,
) -> StoreResult<Option<PlanningBaseline>> {
    match kind {
        ActionKind::Field => field_baseline(conn, owner, value, tracker),
        ActionKind::State => state_baseline(conn, owner, tracker),
        ActionKind::Delete => {
            Ok(
                observed_revision(conn, owner, tracker)?.map(|revision| PlanningBaseline {
                    revision,
                    value: serde_json::json!(WorkValue::TaskDeletedAt(None)),
                }),
            )
        }
        _ => Ok(None),
    }
}

fn insert(
    conn: &Connection,
    owner: &ActionOwner,
    kind: ActionKind,
    subject: Option<&str>,
    value: &Value,
    base: Option<&Value>,
    tracker: TrackerKind,
) -> StoreResult<String> {
    let column = owner.column();
    let destination: Option<String> = match owner {
        ActionOwner::Project(_) => conn
            .prepare_cached(&format!("SELECT l.external_id {PROJECT_DESTINATION}"))?
            .query_row(params![owner.id(), tracker.as_str()], |row| row.get(0))
            .optional()?,
        _ => None,
    };
    let predicate = owner.predicate();
    if kind.coalesces() {
        conn.execute(
            &format!(
                "UPDATE tracker_actions SET phase='retired',error='superseded by a later save'
                 WHERE {predicate} AND kind=?2 AND subject IS ?3 AND phase='queued'"
            ),
            params![owner.id(), kind.as_str(), subject],
        )?;
    }
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        &format!(
            "INSERT INTO tracker_actions(id,{column},subject,kind,value_json,base_json,phase,tracker,remote_id)
             VALUES(?1,?2,?3,?4,?5,?6,'queued',?7,?8)"
        ),
        params![
            id,
            owner.id(),
            subject,
            kind.as_str(),
            value.to_string(),
            base.map(Value::to_string),
            tracker.as_str(),
            destination,
        ],
    )?;
    Ok(id)
}

// A move identifies the Work owning the link, even when no projects row exists.
fn project_move(conn: &Connection, task: &str, tracker: TrackerKind) -> StoreResult<WorkValue> {
    let project = super::work_records::inherited_project_in(conn, task, Some(tracker.as_str()))?;
    Ok(WorkValue::TaskProject(project))
}

pub(super) fn queue_reparent(
    conn: &Connection,
    id: &str,
    previous: Option<&WorkId>,
    parent: Option<&WorkId>,
) -> StoreResult<()> {
    let link = crate::work::ancestry::nearest_project_link("?1", "?2");
    let mut query = conn.prepare_cached(&format!(
        "SELECT external_id FROM work_links WHERE id={link}"
    ))?;

    for provider in [TrackerKind::Linear, TrackerKind::Asana] {
        let mut destination = |parent: Option<&WorkId>| {
            query
                .query_row(params![parent, provider.as_str()], |row| {
                    row.get::<_, String>(0)
                })
                .optional()
        };
        let new = destination(parent)?;
        if new != destination(previous)? {
            queue_membership(conn, id, provider, new.as_deref(), true)?;
        }
    }
    Ok(())
}

/// A link changes only descendants. A reparent also moves the root issue,
/// but a Project on that root shields its descendants from the change.
pub(super) fn queue_membership(
    conn: &Connection,
    root: &str,
    tracker: TrackerKind,
    destination: Option<&str>,
    include_root: bool,
) -> StoreResult<()> {
    let placement = crate::work::ancestry::placement_subtree("?1", "?2");
    let mut query = conn.prepare_cached(&format!(
        "{placement}, affected(id) AS (
             SELECT ?1 WHERE ?4
             UNION ALL
             SELECT id FROM placement WHERE NOT ?4 OR NOT EXISTS (
                 SELECT 1 FROM work_links WHERE work_id=?1 AND domain='tracker'
                 AND provider=?2 AND external_kind='project' AND unlinked_at IS NULL)
         )
         SELECT t.id FROM affected a CROSS JOIN tasks t ON t.id=a.id
         JOIN repository_plans r ON r.id=t.repository_id
         LEFT JOIN tracker_items i ON (i.repo,i.tracker,i.id)=(r.repo,?2,t.external_issue_id)
         WHERE t.external_issue_id IS NOT NULL AND t.planning_deleted_at IS NULL
           AND (i.project_id IS NOT ?3 OR EXISTS (
             SELECT 1 FROM tracker_actions e WHERE e.task_id=t.id AND e.tracker=?2
             AND e.subject='task_project' AND e.phase IN ('queued','sent')))"
    ))?;
    let ids = query
        .query_map(
            params![root, tracker.as_str(), destination, include_root],
            |row| row.get::<_, WorkId>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in ids {
        let owner = ActionOwner::Task(id);
        if owner_tracker(conn, &owner)? == Some(tracker) {
            let value = project_move(conn, owner.id(), tracker)?;
            enqueue_bound(
                conn,
                &owner,
                tracker,
                ActionKind::Field,
                Some(value.field()),
                &value,
            )?;
        }
    }
    Ok(())
}

fn creation_baseline(conn: &Connection, id: &WorkId) -> StoreResult<Vec<WorkValue>> {
    let task = super::children::task_on(conn, id)?.ok_or(StoreError::NotFound)?;
    Ok(vec![
        WorkValue::TaskTitle(Some(task.title)),
        WorkValue::TaskDescription(Some(task.description)),
        WorkValue::TaskAssignee(task.assignee),
        WorkValue::TaskDueDate(task.due_date),
        WorkValue::TaskParent(task.parent_task_id),
    ])
}

/// Resolve an unconfirmed action; false when it resolved already.
pub(crate) fn resolve_in(
    conn: &Connection,
    id: &str,
    resolution: &Resolution,
) -> StoreResult<bool> {
    let changed = match resolution {
        Resolution::Confirmed {
            revision,
            remote_id,
        } => conn.execute(
            "UPDATE tracker_actions SET phase='confirmed',confirmed_revision=?2,
             remote_id=COALESCE(?3,remote_id),error=NULL
             WHERE id=?1 AND phase IN ('queued','sent')",
            params![id, revision, remote_id],
        )?,
        Resolution::Retire { reason } => conn.execute(
            "UPDATE tracker_actions SET phase='retired',error=?2,
             retired_at=CASE WHEN phase='sent' THEN unixepoch() END
             WHERE id=?1 AND phase IN ('queued','sent')",
            params![id, reason],
        )?,
    };
    Ok(changed == 1)
}

/// An owner's unconfirmed actions in send order, inside the caller's transaction.
pub(crate) fn unconfirmed_for_in(
    conn: &Connection,
    owner: &ActionOwner,
) -> StoreResult<Vec<TrackerAction>> {
    let mut query = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM tracker_actions e WHERE e.{}
         AND e.phase IN ('queued','sent') ORDER BY e.seq",
        owner.predicate()
    ))?;
    let rows = query.query_and_then([owner.id()], read_action)?;
    rows.filter_map(|row| row.map(Result::ok).transpose())
        .collect()
}

/// A read from before the send's baseline cannot settle it.
fn resolve_observed_in(
    conn: &Connection,
    action: &TrackerAction,
    observed: &Observed,
    seen: Option<i64>,
) -> StoreResult<Option<Resolution>> {
    if action.phase != ActionPhase::Sent {
        return Ok(None);
    }
    let base = action
        .base
        .as_ref()
        .and_then(|base| base["revision"].as_str());
    if seen < revision_nanos(base)? {
        return Ok(None);
    }
    match decide(action, Some(observed), false) {
        Decision::Resolve(resolution) if resolve_in(conn, &action.id, &resolution)? => {
            Ok(Some(resolution))
        }
        _ => Ok(None),
    }
}

/// Resolve sent actions against the tracker, then overlay the newest outstanding
/// intent for each observed field. Task readback records retired states and deletions.
pub(crate) fn reconcile_in(
    conn: &Connection,
    owner: &ActionOwner,
    revision: Option<&str>,
    edits: &mut [WorkValue],
    state_history: Option<(&str, StateHistory)>,
) -> StoreResult<Vec<TrackerAction>> {
    let mut observed = Observed {
        revision: revision.map(str::to_owned),
        ..Default::default()
    };
    for edit in edits.iter() {
        match edit {
            WorkValue::TaskProject(Some(id)) => {
                observed.project = Some(ObservedProject::Work(id.clone()))
            }
            WorkValue::TaskProject(None) => observed.project = Some(ObservedProject::Absent),
            _ => observed.values.push(edit.clone()),
        }
    }
    let seen = revision_nanos(revision)?;
    let project = edits.iter().find_map(|edit| match edit {
        WorkValue::ProjectLinearId(Some(external)) => Some(external.as_str()),
        _ => None,
    });
    let mut retired = Vec::new();
    let mut pending = std::collections::HashMap::new();
    for action in unconfirmed_for_in(conn, owner)? {
        if action
            .project_destination()
            .is_some_and(|destination| project != Some(destination))
        {
            continue;
        }
        if !matches!(
            action.kind,
            ActionKind::Field | ActionKind::State | ActionKind::Delete
        ) {
            continue;
        }
        observed.state_history = state_history
            .filter(|(id, _)| *id == action.id)
            .map(|(_, history)| history);
        if let Some(resolution) = resolve_observed_in(conn, &action, &observed, seen)? {
            if matches!(resolution, Resolution::Retire { .. }) {
                retired.push(action);
            }
            continue;
        }
        if action.kind == ActionKind::Delete {
            continue;
        }
        if let Ok(value) = serde_json::from_value::<WorkValue>(action.value.clone()) {
            pending.insert(value.field(), (action, value));
        }
    }
    for edit in edits {
        let Some((action, value)) = pending.remove(edit.field()) else {
            continue;
        };
        let base = action
            .base
            .as_ref()
            .and_then(|base| serde_json::from_value::<WorkValue>(base["value"].clone()).ok());
        if action.phase == ActionPhase::Queued && base.as_ref() != Some(edit) {
            // The unsent value now replaces what the tracker holds.
            conn.execute(
                "UPDATE tracker_actions SET base_json=?2 WHERE id=?1",
                params![
                    action.id,
                    serde_json::to_string(&PlanningBaseline {
                        revision: revision.map(str::to_owned),
                        value: serde_json::to_value(&*edit)?,
                    })?
                ],
            )?;
        }
        *edit = value;
    }
    Ok(retired)
}

/// Called by every Task ingestion path before it can allocate a new local
/// identity. An observation of an id this store created claims the Task whose
/// `create` was sent with it (both trackers carry the Task's uuid): the
/// creation resolves, actions queued behind it take its values as their base,
/// and the Task binds. Ordinary title matches do nothing.
pub(crate) fn attach_in(
    conn: &Connection,
    repo: &str,
    tracker: &str,
    external: &str,
) -> StoreResult<()> {
    let Ok(uuid) = uuid::Uuid::parse_str(external) else {
        return Ok(());
    };
    let task = WorkId::from_issue_uuid(uuid);
    // A delayed response can arrive after a newer read. Bind against the
    // accepted tracker item even when its Project is outside this inventory.
    let created: Option<(String, Option<String>)> = conn
        .prepare_cached(
            "SELECT e.id,i.revision FROM tasks t
             JOIN repository_plans r ON r.id=t.repository_id
             JOIN tracker_actions e ON e.task_id=t.id AND e.kind='create' AND e.phase='sent' AND e.tracker=?3
             JOIN tracker_items i ON i.repo=r.repo AND i.tracker=?3 AND i.id=?4 AND i.needs_refresh=0
             WHERE t.id=?1 AND r.repo=?2 AND t.external_issue_id IS NULL
             ORDER BY e.seq DESC LIMIT 1",
        )?
        .query_row(params![task.as_str(), repo, tracker, external], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let Some((action, revision)) = created else {
        return Ok(());
    };
    resolve_in(
        conn,
        &action,
        &Resolution::Confirmed {
            revision,
            remote_id: Some(external.to_owned()),
        },
    )?;
    let bind = WorkValue::TaskLinearId(Some(external.to_owned()));
    super::planning_write::tracker(
        conn,
        &crate::work::edit::WorkEdit::for_target(task.as_str(), &[bind]),
    )?;
    let owner = ActionOwner::Task(task);
    for follow_up in unconfirmed_for_in(conn, &owner)? {
        if follow_up.base.is_some() || follow_up.tracker.as_str() != tracker {
            continue;
        }
        if !matches!(
            follow_up.kind,
            ActionKind::Field | ActionKind::State | ActionKind::Delete
        ) {
            continue;
        }
        let Ok(value) = serde_json::from_value(follow_up.value) else {
            continue;
        };
        if let Some(base) = action_baseline(conn, &owner, follow_up.kind, &value, tracker)? {
            conn.prepare_cached("UPDATE tracker_actions SET base_json=?2 WHERE id=?1")?
                .execute(params![follow_up.id, serde_json::to_string(&base)?])?;
        }
    }
    Ok(())
}

/// A spoke still expects the hub to create the issue even though it cannot queue it.
fn expects_creation() -> String {
    let stranded = stranded_task("?2");
    format!(
        "t.external_issue_id IS NULL AND t.planning_deleted_at IS NULL
         AND t.short_name IS NULL AND t.parent_task_id IS NOT NULL
         AND EXISTS(SELECT 1 FROM task_creation_intents c WHERE c.task_id=t.id)
         AND NOT ({stranded})
         AND NOT EXISTS(SELECT 1 FROM tracker_actions e WHERE e.task_id=t.id AND e.kind='create' AND e.phase!='retired')"
    )
}

fn uncreated(
    conn: &Connection,
    column: &str,
    value: &str,
    tracker: TrackerKind,
) -> StoreResult<Vec<WorkId>> {
    let expected = expects_creation();
    let mut query = conn.prepare_cached(&format!(
        "SELECT t.id FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
         WHERE {column}=?1 AND {expected}
         AND NOT EXISTS(SELECT 1 FROM plan_carriers h WHERE h.repo=r.repo AND h.carrier='hub')",
    ))?;
    let rows = query.query_map(params![value, tracker.as_str()], |row| {
        row.get::<_, WorkId>(0)
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(crate) fn queue_pr_link(
    conn: &Connection,
    task: &WorkId,
    pr: &PublishedPullRequest,
    previous: Option<&PublishedPullRequest>,
    tracker: Option<TrackerKind>,
) -> StoreResult<()> {
    use loopflow_model::plan::PublishedPrPhase;
    // Tracker links carry the PR state, so learning its merge time needs no write.
    if previous.is_some_and(|old| old.same_publication(pr)) {
        return Ok(());
    }
    let owner = ActionOwner::Task(task.clone());
    let tracker = match tracker {
        Some(tracker) => tracker,
        None => match owner_tracker(conn, &owner)? {
            Some(tracker) => tracker,
            None => return Ok(()),
        },
    };
    let subject = format!("{PR}{}", pr.url);
    let state = match pr.phase {
        PublishedPrPhase::Open => "Open",
        PublishedPrPhase::Merged => "Merged",
        PublishedPrPhase::Abandoned => "Abandoned",
    };
    let comment_id = conn
        .prepare_cached(
            "SELECT linear_comment_id FROM pull_requests WHERE task_id=?1 AND github_url=?2
             ORDER BY sequence DESC LIMIT 1",
        )?
        .query_row(params![task, pr.url], |row| row.get::<_, Option<String>>(0))
        .optional()?
        .flatten();
    let value = serde_json::json!({"number": pr.number, "state": state, "comment_id": comment_id});
    insert(
        conn,
        &owner,
        ActionKind::Link,
        Some(&subject),
        &value,
        None,
        tracker,
    )?;
    Ok(())
}

/// Add a spoke's new Task to the hub's queue in the upload transaction.
pub(super) fn enqueue_spoke_creation(
    conn: &Connection,
    id: &WorkId,
    tracker: TrackerKind,
) -> StoreResult<()> {
    for task in uncreated(conn, "t.id", id.as_str(), tracker)? {
        enqueue_creation_in(conn, &task, tracker)?;
    }
    Ok(())
}

fn enqueue_creation_in(conn: &Connection, task: &WorkId, tracker: TrackerKind) -> StoreResult<()> {
    let owner = &ActionOwner::Task(task.clone());
    let baseline = serde_json::to_value(creation_baseline(conn, task)?)?;
    insert(
        conn,
        owner,
        ActionKind::Create,
        None,
        &baseline,
        None,
        tracker,
    )?;
    // A creation opens the item; a Task already started or done
    // before the tracker was connected says so next.
    let moved = super::planning_write::read(conn, &RecordTarget::Task(task.clone()))?
        .into_iter()
        .find(|value| match value {
            WorkValue::Disposition(disposition) => {
                disposition.planning_completed != 0
                    || disposition
                        .planning_state
                        .as_deref()
                        .is_some_and(|state| state != "unstarted")
            }
            _ => false,
        });
    if let Some(disposition) = moved {
        insert(
            conn,
            owner,
            ActionKind::State,
            None,
            &serde_json::to_value(disposition)?,
            None,
            tracker,
        )?;
    }
    let mut comments = conn
        .prepare_cached("SELECT id FROM task_comments WHERE task_id=?1 ORDER BY created_at,id")?;
    let ids = comments
        .query_map([task.as_str()], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for comment in ids {
        let id = loopflow_model::plan::CommentId::parse(&comment)
            .map_err(|error| StoreError::InvalidData(error.to_string()))?;
        let values = super::planning_write::read(conn, &RecordTarget::Comment(id))?;
        let Some(content) = values
            .into_iter()
            .find(|value| matches!(value, WorkValue::CommentContent(_)))
        else {
            continue;
        };
        insert(
            conn,
            owner,
            ActionKind::Comment,
            Some(&comment),
            &serde_json::to_value(content)?,
            None,
            tracker,
        )?;
    }
    Ok(())
}

impl SqliteStore {
    /// Read the current Project for a move that has yet to be sent.
    pub fn refresh_project_move(&self, action: &mut TrackerAction) -> StoreResult<()> {
        let (ActionOwner::Task(task), ActionKind::Field, ActionPhase::Queued, Some("task_project")) = (
            &action.owner,
            action.kind,
            action.phase,
            action.subject.as_deref(),
        ) else {
            return Ok(());
        };
        let conn = self.conn.lock().expect("store mutex poisoned");
        let value = serde_json::to_value(project_move(&conn, task.as_str(), action.tracker)?)?;
        if value != action.value {
            conn.prepare_cached(
                "UPDATE tracker_actions SET value_json=?2 WHERE id=?1 AND phase='queued'",
            )?
            .execute(params![action.id, value.to_string()])?;
            action.value = value;
        }
        Ok(())
    }

    /// Give every unbound local Task in `repo` a `create` for `tracker`,
    /// including those made before the tracker was connected, then queue
    /// their state and comments behind it. Sends nothing.
    pub fn enqueue_tracker_creations(
        &self,
        repo: &str,
        tracker: TrackerKind,
    ) -> StoreResult<usize> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        // Every pass asks; almost every pass finds nothing, so it reads first
        // and takes the shared write lock only when there is something to queue.
        if uncreated(&conn, "r.repo", repo, tracker)?.is_empty() {
            return Ok(0);
        }
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let tasks = uncreated(&tx, "r.repo", repo, tracker)?;
        for task in &tasks {
            enqueue_creation_in(&tx, task, tracker)?;
        }
        tx.commit()?;
        Ok(tasks.len())
    }

    /// One action by id, resolved or not.
    pub fn tracker_action(&self, id: &str) -> StoreResult<Option<TrackerAction>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let action = conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM tracker_actions e WHERE e.id=?1"),
                [id],
                |row| Ok(read_action(row)),
            )
            .optional()?
            .transpose()?;
        Ok(action.and_then(Result::ok))
    }

    pub fn pending_sync(
        &self,
        repo: &str,
        tracker: TrackerKind,
        owner: Option<&ActionOwner>,
    ) -> StoreResult<Option<PendingSync>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        if let Some(ActionOwner::Task(id)) = owner {
            let expected = expects_creation();
            let pending = conn
                .prepare_cached(&format!(
                    "SELECT t.issue_identifier FROM tasks t WHERE t.id=?1 AND
                     (EXISTS(SELECT 1 FROM tracker_actions WHERE task_id=t.id AND phase IN ('queued','sent'))
                      OR ({expected}))"
                ))?
                .query_row(
                    params![id.as_str(), tracker.as_str()],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?;
            return pending
                .map(|label| {
                    super::children::shorten_task_label(&conn, id, label).map(PendingSync::Task)
                })
                .transpose();
        }
        let (scope, key) = match owner {
            Some(owner) => (format!("e.{}", owner.predicate()), owner.id()),
            None => (IN_REPO.to_owned(), repo),
        };
        let pending: bool = conn.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM tracker_actions e WHERE {scope} AND e.phase IN ('queued','sent'))"),
            [key], |row| row.get(0),
        )?;
        Ok(pending.then_some(PendingSync::Repository))
    }

    /// Unconfirmed actions for `repo` in send order.
    pub fn unconfirmed_tracker_actions(&self, repo: &str) -> StoreResult<Vec<TrackerAction>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM tracker_actions e
             WHERE e.phase IN ('queued','sent') AND {IN_REPO} ORDER BY e.seq"
        ))?;
        // An owner with a row this lf cannot read waits from that row on, for
        // the lf that wrote it; other owners drain.
        let mut held = std::collections::HashSet::new();
        let mut actions = Vec::new();
        for row in query.query_and_then([repo], read_action)? {
            match row? {
                Ok(action) if !held.contains(&action.owner) => actions.push(action),
                Ok(_) => {}
                Err(owner) => {
                    held.insert(owner);
                }
            }
        }
        Ok(actions)
    }

    pub fn asana_comment_receipts(&self, task: &WorkId) -> StoreResult<AsanaCommentReceipts> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT remote_id,
                    CASE WHEN phase='sent' OR remote_id IS NULL OR remote_id=subject
                         THEN json_extract(value_json,'$.value.body') END
             FROM tracker_actions WHERE task_id=?1 AND tracker='asana'
               AND kind='comment' AND phase IN ('confirmed','sent')",
        )?;
        let mut rows = query.query([task.as_str()])?;
        let mut receipts = AsanaCommentReceipts::default();
        while let Some(row) = rows.next()? {
            if let Some(body) = row.get(1)? {
                receipts.unidentified_bodies.push(body);
            } else {
                receipts.story_ids.insert(row.get(0)?);
            }
        }
        Ok(receipts)
    }

    /// Every action for one owner, oldest first, resolved ones included.
    pub fn tracker_actions_for(&self, owner: &ActionOwner) -> StoreResult<Vec<TrackerAction>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM tracker_actions e WHERE e.{} ORDER BY e.seq",
            owner.predicate()
        ))?;
        let actions = query.query_and_then([owner.id()], read_action)?;
        actions
            .filter_map(|row| row.map(Result::ok).transpose())
            .collect()
    }

    /// Mark an unconfirmed action sent before its request leaves. Returns false
    /// when it resolved meanwhile.
    pub fn attempt_tracker_action(&self, action: &TrackerAction) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        // Naming base_json in an UPDATE runs the canonical identity triggers
        // over the whole payload. Only a translated move needs to change it.
        let clear_destination = if action.sent_project().is_some() {
            ",base_json=json_remove(base_json,'$.sent_project')"
        } else {
            ""
        };
        let sql = format!(
            "UPDATE tracker_actions SET phase='sent',sent_at=?2,error=NULL{clear_destination}
             WHERE id=?1 AND phase IN ('queued','sent')"
        );
        let changed = conn
            .prepare_cached(&sql)?
            .execute(params![action.id, now_unix()])?;
        Ok(changed == 1)
    }

    /// A request the tracker rejected before acting leaves the action unsent.
    pub fn reject_tracker_action(&self, id: &str, error: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE tracker_actions SET phase='queued',error=?2 WHERE id=?1 AND phase='sent'",
            params![id, error],
        )?;
        Ok(())
    }

    /// Record why the last request did not confirm it, keeping the phase.
    pub fn tracker_action_error(&self, id: &str, error: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE tracker_actions SET error=?2 WHERE id=?1
             AND phase IN ('queued','sent') AND error IS NOT ?2",
            params![id, error],
        )?;
        Ok(())
    }

    /// Part of a multi-request action landed: what the tracker now holds is
    /// the base the rest of it, or a lost reply, is judged against.
    pub fn rebase_tracker_action(&self, id: &str, base: &Value) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE tracker_actions SET base_json=?2,error=NULL WHERE id=?1 AND phase IN ('queued','sent')",
            params![id, base.to_string()],
        )?;
        Ok(())
    }

    /// Record a look in the tracker for a sent action's lost reply.
    pub fn look_tracker_action(&self, id: &str, at: i64, error: Option<&str>) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE tracker_actions SET looked_at=?2,error=?3 WHERE id=?1 AND phase='sent'",
            params![id, at, error],
        )?;
        Ok(())
    }

    pub fn resolve_tracker_action(&self, id: &str, resolution: &Resolution) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        resolve_in(&conn, id, resolution)
    }
}

#[cfg(test)]
mod tests {
    use super::{ActionKind, ActionOwner, ActionPhase, Resolution};
    use crate::planning_sync::TrackerKind;
    use crate::sqlite::SqliteStore;
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::WorkValue;
    use serde_json::json;

    fn store() -> (tempfile::TempDir, SqliteStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        (dir, store)
    }

    fn task(store: &SqliteStore, bound: bool) -> WorkId {
        let id = WorkId::new();
        store
            .create_task(&crate::work::task::NewTask {
                parent_task_id: None,
                repository_id: crate::test_fixture::repository(store, "/repo"),
                id: id.clone(),
                project_id: None,
                title: "Title".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        if bound {
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE tasks SET external_issue_id=?2 WHERE id=?1",
                    rusqlite::params![id.as_str(), uuid::Uuid::new_v4().to_string()],
                )
                .unwrap();
        }
        id
    }

    fn enqueue(
        store: &SqliteStore,
        task: &WorkId,
        kind: ActionKind,
        subject: &str,
    ) -> Option<String> {
        let conn = store.conn.lock().unwrap();
        super::enqueue(
            &conn,
            &ActionOwner::Task(task.clone()),
            kind,
            Some(subject),
            &json!({"field":"task_title","value":subject}),
            None,
        )
        .unwrap()
    }

    #[test]
    fn a_local_save_queues_what_a_tracker_carries_and_a_tracker_fact_queues_nothing() {
        let (_dir, store) = store();
        let task = task(&store, true);
        let save = |origin, values: &[WorkValue]| {
            let conn = store.conn.lock().unwrap();
            crate::sqlite::planning_write::write(
                &conn,
                &crate::work::edit::WorkEdit::for_target(task.as_str(), values),
                origin,
            )
            .unwrap();
        };
        save(
            crate::sqlite::planning_write::WriteOrigin::Local,
            &[
                WorkValue::TaskTitle(Some("Renamed".into())),
                WorkValue::TaskRank(4),
                WorkValue::TaskDeletedAt(Some(1)),
            ],
        );
        save(
            crate::sqlite::planning_write::WriteOrigin::Tracker,
            &[WorkValue::TaskDescription(Some("Theirs".into()))],
        );
        let actions: Vec<_> = store
            .tracker_actions_for(&ActionOwner::Task(task))
            .unwrap()
            .into_iter()
            .map(|action| (action.kind, action.subject))
            .collect();
        assert_eq!(
            actions,
            [
                (ActionKind::Field, Some("task_title".into())),
                (ActionKind::Delete, None)
            ]
        );
    }

    #[test]
    fn comment_creation_and_body_only_edits_queue_on_the_owning_task() {
        use crate::sqlite::planning_write::{create, local, WriteOrigin};
        use crate::work::edit::WorkEdit;
        use loopflow_model::{comment::TaskCommentAuthor, plan::CommentContent};

        let (_dir, store) = store();
        let owner = task(&store, true);
        let comment = "1204429107704617";
        let content = |body: &str| {
            WorkValue::CommentContent(CommentContent {
                body: body.into(),
                author: TaskCommentAuthor::Integration,
                created_at: None,
            })
        };
        let assert_queued = |body: &str| {
            let actions = store
                .tracker_actions_for(&ActionOwner::Task(owner.clone()))
                .unwrap();
            assert!(
                actions
                    .iter()
                    .any(|action| action.kind == ActionKind::Comment
                        && action.subject.as_deref() == Some(comment)
                        && action.comment_body() == Some(body)),
                "{actions:?}"
            );
        };
        create(
            &store.conn.lock().unwrap(),
            "/repo",
            &WorkEdit::for_target(
                comment,
                &[content("First"), WorkValue::CommentTask(owner.clone())],
            ),
            WriteOrigin::Local,
        )
        .unwrap();
        assert_queued("First");
        local(
            &store.conn.lock().unwrap(),
            &WorkEdit::for_target(comment, &[content("Edited")]),
        )
        .unwrap();
        assert_queued("Edited");
    }

    #[test]
    fn unassign_queues_unstarted_for_a_bound_task() {
        let (_dir, store) = store();
        let task = task(&store, true);
        let me = crate::test_fixture::ownership(&store, store.task_scope(&task).unwrap());
        store.claim_task_prepared(&task, &me).unwrap().unwrap();
        store.conn.lock().unwrap().execute(
            "UPDATE tasks SET planning_state='started',planning_branch_name='tracker-name' WHERE id=?1",
            [task.as_str()],
        ).unwrap();
        store.unassign_task_prepared(&task, &me).unwrap().unwrap();
        assert_eq!(
            store.task_issue_branch(&task).unwrap().suggested.as_deref(),
            Some("tracker-name")
        );
        let actions = store.tracker_actions_for(&ActionOwner::Task(task)).unwrap();
        assert!(
            actions.iter().any(|action| action.kind == ActionKind::State
                && action.value["value"]["planning_state"] == "unstarted"),
            "{actions:?}"
        );
    }

    #[test]
    fn an_owner_no_tracker_carries_enqueues_nothing() {
        let (_dir, store) = store();
        let task = task(&store, false);
        assert_eq!(
            enqueue(&store, &task, ActionKind::Field, "task_title"),
            None
        );
        assert!(store
            .unconfirmed_tracker_actions("/repo")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn tracker_errors_describe_only_the_latest_attempt() {
        let (_dir, store) = store();
        let task = task(&store, true);
        let id = enqueue(&store, &task, ActionKind::Field, "task_title").unwrap();
        let action = || store.tracker_action(&id).unwrap().unwrap();
        store.tracker_action_error(&id, "offline").unwrap();
        assert!(store.attempt_tracker_action(&action()).unwrap());
        assert_eq!(action().error, None);

        store.look_tracker_action(&id, 1, Some("timeout")).unwrap();
        assert_eq!(action().error.as_deref(), Some("timeout"));
        store.look_tracker_action(&id, 2, None).unwrap();
        assert_eq!(action().looked_at, Some(2));
        assert_eq!(action().error, None);

        store.tracker_action_error(&id, "retry").unwrap();
        store
            .rebase_tracker_action(&id, &json!({"value":"new base"}))
            .unwrap();
        assert_eq!(action().error, None);

        store.tracker_action_error(&id, "lost reply").unwrap();
        store
            .resolve_tracker_action(
                &id,
                &Resolution::Confirmed {
                    revision: None,
                    remote_id: None,
                },
            )
            .unwrap();
        store.tracker_action_error(&id, "late failure").unwrap();
        assert_eq!(action().phase, ActionPhase::Confirmed);
        assert_eq!(action().error, None);
    }

    #[test]
    fn a_later_save_retires_the_unsent_value_and_keeps_the_sent_one() {
        let (_dir, store) = store();
        let task = task(&store, true);
        let sent = enqueue(&store, &task, ActionKind::Field, "task_title").unwrap();
        let action = store.tracker_action(&sent).unwrap().unwrap();
        assert!(store.attempt_tracker_action(&action).unwrap());
        let unsent = enqueue(&store, &task, ActionKind::Field, "task_title").unwrap();
        let latest = enqueue(&store, &task, ActionKind::Field, "task_title").unwrap();
        let comment = enqueue(&store, &task, ActionKind::Comment, "c1").unwrap();
        let again = enqueue(&store, &task, ActionKind::Comment, "c1").unwrap();
        let phases: Vec<_> = store
            .tracker_actions_for(&ActionOwner::Task(task))
            .unwrap()
            .into_iter()
            .map(|action| (action.id, action.phase))
            .collect();
        assert_eq!(
            phases,
            vec![
                (sent, ActionPhase::Sent),
                (unsent, ActionPhase::Retired),
                (latest, ActionPhase::Queued),
                (comment, ActionPhase::Queued),
                (again, ActionPhase::Queued),
            ]
        );
    }

    #[test]
    fn connecting_a_tracker_queues_a_creation_for_tasks_made_before() {
        let (_dir, store) = store();
        let earlier = task(&store, false);
        let bound = task(&store, true);
        assert_eq!(
            store
                .enqueue_tracker_creations("/repo", TrackerKind::Asana)
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .enqueue_tracker_creations("/repo", TrackerKind::Asana)
                .unwrap(),
            0,
            "a second pass queues nothing new"
        );
        let actions = store.unconfirmed_tracker_actions("/repo").unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].owner, ActionOwner::Task(earlier.clone()));
        assert_eq!(actions[0].kind, ActionKind::Create);
        assert_eq!(actions[0].tracker, TrackerKind::Asana);
        assert_eq!(actions[0].value[0]["field"], "task_title");
        // The creating owner now carries later edits to the same tracker.
        assert!(enqueue(&store, &earlier, ActionKind::Field, "task_title").is_some());
        assert!(store
            .tracker_actions_for(&ActionOwner::Task(bound))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_task_moved_out_of_a_removed_wave_is_created_in_its_new_project() {
        let (_dir, store) = store();
        let wave = |slug: &str| {
            let wave = crate::work::wave::Wave::new(
                loopflow_model::id::WaveId::new(),
                slug.into(),
                "/repo".into(),
            );
            crate::test_fixture::wave(&store, &wave);
            wave
        };
        let (gone, kept) = (wave("gone"), wave("kept"));
        let gone_project = store.seed_project(gone.id()).unwrap().id;
        let mut kept_project = store.seed_project(kept.id()).unwrap();
        let moved = task(&store, false);
        store.move_task(&moved, None, Some(gone.id())).unwrap();
        store
            .enqueue_tracker_creations("/repo", TrackerKind::Linear)
            .unwrap();
        let future_field = json!({"field":"future_task_field","value":{"count":4}});
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tracker_actions SET value_json=json_insert(value_json,'$[#]',json(?2))
             WHERE task_id=?1 AND kind='create'",
                rusqlite::params![moved.as_str(), future_field.to_string()],
            )
            .unwrap();
        // `lf wave remove` moves the Wave's Tasks out, then retires it.
        store
            .move_task(&moved, Some(&gone_project), Some(kept.id()))
            .unwrap();
        store
            .retire_waves(std::slice::from_ref(gone.id()), "removed")
            .unwrap();
        let creation = store
            .tracker_actions_for(&ActionOwner::Task(moved.clone()))
            .unwrap()
            .into_iter()
            .find(|action| action.kind == ActionKind::Create)
            .unwrap();
        assert_eq!(creation.phase, ActionPhase::Queued);
        assert!(creation.value.as_array().unwrap().contains(&future_field));
        assert_eq!(
            store.issue_project(&moved, TrackerKind::Linear).unwrap(),
            None
        );
        kept_project.tracker_id = Some(crate::planning::LinearProjectId::from_raw("kept-remote"));
        store.insert_project(&kept_project).unwrap();
        assert_eq!(
            store
                .issue_project(&moved, TrackerKind::Linear)
                .unwrap()
                .as_deref(),
            Some("kept-remote")
        );
    }

    #[test]
    fn a_task_left_in_a_removed_waves_project_is_not_created_in_the_tracker() {
        let (_dir, store) = store();
        let removed = |slug: &str| {
            let wave = crate::work::wave::Wave::new(
                loopflow_model::id::WaveId::new(),
                slug.into(),
                "/repo".into(),
            );
            crate::test_fixture::wave(&store, &wave);
            store.seed_project(wave.id()).unwrap();
            let kept = task(&store, false);
            store.move_task(&kept, None, Some(wave.id())).unwrap();
            (wave, kept)
        };
        let creates = |task: &WorkId| {
            store
                .tracker_actions_for(&ActionOwner::Task(task.clone()))
                .unwrap()
                .into_iter()
                .filter(|action| action.kind == ActionKind::Create)
                .map(|action| action.phase)
                .collect::<Vec<_>>()
        };
        let pending = |task: &WorkId| {
            store
                .pending_sync(
                    "/repo",
                    TrackerKind::Linear,
                    Some(&ActionOwner::Task(task.clone())),
                )
                .unwrap()
                .is_some()
        };
        // Removed after its creates queued: they retire, and later passes
        // queue none again.
        let (queued, before) = removed("queued");
        assert!(pending(&before));
        store
            .enqueue_tracker_creations("/repo", TrackerKind::Linear)
            .unwrap();
        store
            .retire_waves(std::slice::from_ref(queued.id()), "removed")
            .unwrap();
        // Removed before the tracker was connected: nothing is queued.
        let (earlier, after) = removed("earlier");
        store
            .retire_waves(std::slice::from_ref(earlier.id()), "removed")
            .unwrap();
        assert_eq!(
            store
                .enqueue_tracker_creations("/repo", TrackerKind::Linear)
                .unwrap(),
            0
        );
        assert_eq!(creates(&before), vec![ActionPhase::Retired]);
        assert!(creates(&after).is_empty());
        assert!(!pending(&before));
        assert!(!pending(&after));
        assert!(store
            .unconfirmed_tracker_actions("/repo")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn renaming_a_wave_renames_its_project_in_the_tracker_too() {
        let (_dir, store) = store();
        let rename = |wave: &crate::work::wave::Wave, to: &str| {
            store
                .relocate_waves(&[crate::WaveLocatorUpdate {
                    wave_id: wave.id().clone(),
                    expected_repo: "/repo".into(),
                    expected_slug: wave.slug().into(),
                    target: crate::work::wave::WaveLocator::new(
                        crate::address::CanonicalRepo::from_canonical_path("/repo".into()),
                        to,
                    )
                    .unwrap(),
                }])
                .unwrap();
        };
        let local = crate::work::wave::Wave::new(
            loopflow_model::id::WaveId::new(),
            "scratchpad".into(),
            "/repo".into(),
        );
        let linked = crate::work::wave::Wave::new(
            loopflow_model::id::WaveId::new(),
            "billing".into(),
            "/repo".into(),
        );
        crate::test_fixture::wave(&store, &local);
        crate::test_fixture::wave(&store, &linked);
        let local_project = store.seed_project(local.id()).unwrap().id;
        let mut bound = store.seed_project(linked.id()).unwrap();
        bound.tracker_id = Some(crate::planning::LinearProjectId::from_raw("lin-1"));
        bound.name = "Billing 2026".into();
        store.insert_project(&bound).unwrap();
        let linked_project = bound.id;
        rename(&local, "sandbox");
        rename(&linked, "payments");
        let name = |id| store.project(id).unwrap().unwrap().name;
        assert_eq!(name(&local_project), "sandbox");
        assert_eq!(name(&linked_project), "payments");
        let renamed = store
            .tracker_actions_for(&ActionOwner::Project(linked.id().into()))
            .unwrap()
            .into_iter()
            .find(|action| action.kind == ActionKind::Field)
            .unwrap();
        assert_eq!(renamed.phase, ActionPhase::Queued);
        assert_eq!(renamed.subject.as_deref(), Some("project_name"));
    }

    #[test]
    fn a_task_done_before_the_tracker_was_connected_arrives_done() {
        let (_dir, store) = store();
        let done = task(&store, false);
        let open = task(&store, false);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET planning_state='completed' WHERE id=?1",
                [done.as_str()],
            )
            .unwrap();
        store
            .enqueue_tracker_creations("/repo", TrackerKind::Linear)
            .unwrap();
        let kinds = |task: &WorkId| -> Vec<ActionKind> {
            store
                .tracker_actions_for(&ActionOwner::Task(task.clone()))
                .unwrap()
                .into_iter()
                .map(|action| action.kind)
                .collect()
        };
        assert_eq!(kinds(&done), [ActionKind::Create, ActionKind::State]);
        assert_eq!(kinds(&open), [ActionKind::Create]);
    }

    #[test]
    fn deleting_a_task_before_its_creation_is_sent_sends_nothing() {
        let (_dir, store) = store();
        let task = task(&store, false);
        store
            .enqueue_tracker_creations("/repo", TrackerKind::Linear)
            .unwrap();
        {
            let conn = store.conn.lock().unwrap();
            super::enqueue_edit(
                &conn,
                &ActionOwner::Task(task.clone()),
                &WorkValue::TaskDeletedAt(Some(1_794_800_000)),
                None,
            )
            .unwrap();
        }
        let phases: Vec<_> = store
            .tracker_actions_for(&ActionOwner::Task(task))
            .unwrap()
            .into_iter()
            .map(|action| (action.kind, action.phase))
            .collect();
        assert_eq!(phases, [(ActionKind::Create, ActionPhase::Retired)]);
    }

    #[test]
    fn a_retired_send_leaves_the_queue_and_shows_for_one_day() {
        let (_dir, store) = store();
        let task = task(&store, true);
        let id = enqueue(&store, &task, ActionKind::Field, "task_title").unwrap();
        assert!(store
            .attempt_tracker_action(&store.tracker_action(&id).unwrap().unwrap())
            .unwrap());
        assert!(store
            .resolve_tracker_action(
                &id,
                &Resolution::Retire {
                    reason: "the tracker kept a different value".into()
                }
            )
            .unwrap());
        assert!(!store
            .resolve_tracker_action(
                &id,
                &Resolution::Retire {
                    reason: "late".into()
                }
            )
            .unwrap());
        assert!(store
            .unconfirmed_tracker_actions("/repo")
            .unwrap()
            .is_empty());
        let actions = store.repository_tracker_actions("/repo").unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(
            actions[0].line(),
            "title · retired · the tracker kept a different value"
        );
        assert_eq!(store.task_tracker_actions(&task).unwrap().actions, actions);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tracker_actions SET retired_at=unixepoch()-86400 WHERE id=?1",
                [&id],
            )
            .unwrap();
        assert!(store
            .repository_tracker_actions("/repo")
            .unwrap()
            .is_empty());
        assert!(store
            .task_tracker_actions(&task)
            .unwrap()
            .actions
            .is_empty());
    }

    #[test]
    fn a_pr_link_is_queued_once_per_state() {
        const URL: &str = "https://github.com/acme/repo/pull/7";
        let (_dir, store) = store();
        let task = task(&store, true);
        use loopflow_model::plan::{PublishedPrPhase, PublishedPullRequest};
        let link = |phase| {
            crate::test_fixture::edit(
                &store,
                task.as_str(),
                &[WorkValue::TaskPullRequest(PublishedPullRequest {
                    merged_at: None,
                    url: URL.into(),
                    number: 7,
                    phase,
                })],
            )
            .unwrap();
            store
                .tracker_actions_for(&ActionOwner::Task(task.clone()))
                .unwrap()
                .pop()
                .unwrap()
                .id
        };

        // Waiting to be sent, then shown: each refresh is the same action.
        let open = link(PublishedPrPhase::Open);
        assert_eq!(link(PublishedPrPhase::Open), open);
        store
            .resolve_tracker_action(
                &open,
                &Resolution::Confirmed {
                    revision: None,
                    remote_id: Some("att-1".into()),
                },
            )
            .unwrap();
        assert_eq!(link(PublishedPrPhase::Open), open);
        assert!(store
            .unconfirmed_tracker_actions("/repo")
            .unwrap()
            .is_empty());

        let merged = link(PublishedPrPhase::Merged);
        assert_ne!(merged, open);
        assert_eq!(link(PublishedPrPhase::Merged), merged);
        let actions = store.tracker_actions_for(&ActionOwner::Task(task)).unwrap();
        assert_eq!(actions.len(), 2);
    }
}

#[cfg(test)]
mod upgrade_tests {
    use crate::migration_runner::{apply_before_migration, upgrade_from_migration};
    use rusqlite::Connection;

    fn rows(conn: &Connection, sql: &str) -> Vec<String> {
        let mut query = conn.prepare(sql).unwrap();
        let rows = query.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn tracker_actions_upgrade_moves_every_unconfirmed_receipt_once() {
        let conn = Connection::open_in_memory().unwrap();
        let observers = crate::test_fixture::observers();
        let build = crate::test_fixture::build();
        apply_before_migration(&observers, &build, &conn, "tracker_actions");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/tracker_actions.sql"
        )))
        .unwrap();
        upgrade_from_migration(&observers, &build, &conn, "tracker_actions");
        assert_eq!(
            rows(
                &conn,
                "SELECT coalesce(project_id,task_id)||' '||kind||' '||coalesce(subject,'-')||' '||phase||' '||tracker
                 FROM tracker_actions ORDER BY seq"
            ),
            [
                "project-new create - retired linear",
                "project-new link initiative retired linear",
                "task-new create - sent linear",
                "task-bound field task_title sent linear",
                "task-bound field task_title queued linear",
                "task-bound delete - queued linear",
                "project-bound field project_name queued linear",
                "project-bound order - sent linear",
                "task-bound state - queued linear",
                "task-bound comment comment-proof sent linear",
                "task-bound link relation:0b7c8f0e-1d2a-4e3b-9c4d-5e6f7a8b9c0d queued linear",
            ]
        );
        assert_eq!(
            rows(
                &conn,
                "SELECT value_json FROM tracker_actions WHERE kind IN ('create','state','comment') ORDER BY seq"
            )[1..],
            [
                r#"[{"field":"task_title","value":"New"}]"#,
                r#"{"field":"disposition","value":{"planning_state":"completed","planning_completed":true,"planning_completed_at":"2026-11-01T00:00:00Z"}}"#,
                r#"{"field":"comment_content","value":{"body":"first comment","author":{"kind":"person","name":"Proof"},"created_at":2}}"#,
            ]
        );
        // An older lf on the same store finds nothing left to send.
        assert_eq!(
            rows(
                &conn,
                "SELECT id FROM task_changes WHERE acknowledged=0 AND conflict_json IS NULL
                 UNION ALL SELECT id FROM project_changes WHERE acknowledged=0 AND conflict_json IS NULL
                 UNION ALL SELECT id FROM task_state_deliveries WHERE settled=0
                 UNION ALL SELECT comment_id FROM task_comment_deliveries WHERE acknowledged=0
                 UNION ALL SELECT task_id FROM task_creation_intents
                     WHERE export_json IS NOT NULL AND export_observed_at IS NOT 9007199254740991"
            ),
            Vec::<String>::new()
        );
    }
}
