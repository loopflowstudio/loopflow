//! A Task's append-only ownership log and this Machine's reading of it.
//!
//! The later entry wins, in the order every Machine reads: the tracker's, or
//! without one the order each entry's writer gave it. There a claim is
//! first-wins: one whose writer had not seen the claim holding the Task loses
//! to it. Writes stay within one person's Machines: your Task's next entry is
//! written on its Machine when that is one of yours, otherwise on your Machine
//! for its Wave. Each entry names the Machine that wrote it. An entry another
//! Machine wrote never ends an open claim made here. The Machine that sent a
//! claim here can take it back before this one writes its own entry.
use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, TransactionBehavior};

use crate::planning_sync::TrackerKind;
use crate::{StoreError, StoreResult};
use loopflow_model::comment::{TaskComment, TaskCommentAuthor};
use loopflow_model::durable::{
    MachineId, OwnershipEntryId, OwnershipKind, RepositoryId, TaskId, TaskOwner, TaskOwnership,
    TaskOwnershipEntry,
};

use super::SqliteStore;

const MARKER: &str = "<!-- loopflow-ownership:";

fn read_kind(value: &str) -> StoreResult<OwnershipKind> {
    serde_json::from_value(value.into()).map_err(Into::into)
}

pub(super) fn log_in(conn: &Connection, task: &TaskId) -> StoreResult<Vec<TaskOwnershipEntry>> {
    Ok(logs_in(conn, std::slice::from_ref(task))?
        .remove(task)
        .unwrap_or_default())
}

/// Each Task's ownership log, in one statement.
fn logs_in(
    conn: &Connection,
    tasks: &[TaskId],
) -> StoreResult<HashMap<TaskId, Vec<TaskOwnershipEntry>>> {
    // Entries the tracker has not stamped yet share whole-second `at` values;
    // insertion order keeps a claim and the move after it in the order they happened.
    // Two Machines that gave their entries one order settle it by machine id.
    let mut statement = conn.prepare_cached(
        "SELECT o.id,o.kind,coalesce(p.name,o.person),o.person_key,o.machine_id,o.machine_label,
             o.at,o.writer_machine_id,o.task_id,o.person_id,o.seen,
             CASE WHEN o.seen IS NOT NULL THEN o.ordered_at END
         FROM task_ownership o LEFT JOIN people p ON p.id=o.person_id
         WHERE o.task_id IN (SELECT value FROM json_each(?1))
         ORDER BY o.ordered_at IS NULL,o.ordered_at,
             CASE WHEN o.seen IS NOT NULL THEN o.writer_machine_id END,o.at,o.rowid",
    )?;
    let rows = statement.query_map(
        [super::children::ids_json(tasks.iter().map(TaskId::as_str))],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<String>>(10)?,
                row.get::<_, Option<i64>>(11)?,
            ))
        },
    )?;
    let mut logs = HashMap::<TaskId, Vec<TaskOwnershipEntry>>::new();
    for row in rows {
        let (
            id,
            kind,
            person,
            person_key,
            machine,
            machine_label,
            at,
            writer,
            task,
            person_id,
            seen,
            order,
        ) = row?;
        let task = TaskId::from_raw(task);
        logs.entry(task.clone())
            .or_default()
            .push(TaskOwnershipEntry {
                id: OwnershipEntryId::from_raw(id),
                task_id: task,
                kind: read_kind(&kind)?,
                person,
                person_key,
                person_id,
                machine_id: machine.as_deref().map(MachineId::from_raw),
                machine_label,
                writer_machine_id: writer.as_deref().map(MachineId::from_raw),
                at,
                order,
                seen: seen.map(OwnershipEntryId::from_raw),
            });
    }
    Ok(logs)
}

/// The synchronized claim used by planning, independent of this Machine's local hold.
pub(super) fn planning_owners(
    conn: &Connection,
    tasks: &[TaskId],
) -> StoreResult<HashMap<TaskId, TaskOwner>> {
    Ok(logs_in(conn, tasks)?
        .into_iter()
        .filter_map(|(id, log)| {
            standing(&log)
                .last()
                .and_then(|entry| holder_after(entry))
                .map(|owner| (id, owner))
        })
        .collect())
}

/// Each listed Task's ownership as this Machine reads it, with Machine
/// labels as written; Tasks without an owner are absent.
pub(super) fn ownerships_in(
    conn: &Connection,
    tasks: &[TaskId],
) -> StoreResult<(MachineId, HashMap<TaskId, TaskOwnership>)> {
    let local = local_machine_in(conn)?;
    let mut owned = HashMap::new();
    for (task, log) in logs_in(conn, tasks)? {
        let ownership = ownership_from_log(log, &local);
        if ownership.owner.is_some() {
            owned.insert(task, ownership);
        }
    }
    Ok((local, owned))
}

/// Who holds a Task after an entry, with the Machine label as written.
fn holder_after(entry: &TaskOwnershipEntry) -> Option<TaskOwner> {
    (entry.kind != OwnershipKind::Unassign).then(|| entry.owner())
}

/// This Machine's reading of the ordered log.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reading {
    /// The shared holder can differ from an open local claim after takeover.
    shared: Option<TaskOwner>,
    owner: Option<TaskOwner>,
    writer: Option<MachineId>,
    superseded_by: Option<TaskOwner>,
    /// This Machine holds an open claim that the tracker order no longer shows,
    /// for a reason other than a later claim.
    reassert: bool,
}

/// The entries in effect, in order. A claim loses to the claim holding the
/// Task when its writer had not seen that claim; nothing later builds on it.
fn standing(rows: &[TaskOwnershipEntry]) -> Vec<&TaskOwnershipEntry> {
    let mut standing = Vec::<&TaskOwnershipEntry>::with_capacity(rows.len());
    for row in rows {
        let lost = match (standing.last(), &row.seen) {
            (Some(held), Some(seen)) => {
                row.kind == OwnershipKind::Claim && holder_after(held).is_some() && *seen != held.id
            }
            _ => false,
        };
        if !lost {
            standing.push(row);
        }
    }
    standing
}

fn read_log(rows: &[TaskOwnershipEntry], local: &MachineId) -> Reading {
    let rows = standing(rows);
    let global = rows.last().and_then(|row| holder_after(row));
    let written_here = |row: &TaskOwnershipEntry| row.writer_machine_id.as_ref() == Some(local);
    let mut local_claim = None;
    for (index, row) in rows.iter().copied().enumerate() {
        let holder = holder_after(row);
        if holder
            .as_ref()
            .and_then(|holder| holder.machine.id.as_ref())
            == Some(local)
        {
            local_claim = Some(index);
        } else if written_here(row)
            || local_claim.is_some_and(|claim: usize| {
                index == claim + 1
                    && row.writer_machine_id.is_some()
                    && row.writer_machine_id == rows[claim].writer_machine_id
                    && (row.kind == OwnershipKind::Unassign
                        || row.machine_id == row.writer_machine_id)
            })
        {
            local_claim = None;
        }
    }
    let Some(index) = local_claim else {
        return Reading {
            shared: global.clone(),
            owner: global,
            writer: rows.last().and_then(|row| row.writer_machine_id.clone()),
            superseded_by: None,
            reassert: false,
        };
    };
    let owner = holder_after(rows[index]);
    let global_is_local = global
        .as_ref()
        .and_then(|holder| holder.machine.id.as_ref())
        == Some(local);
    Reading {
        reassert: global.is_none(),
        superseded_by: global.clone().filter(|_| !global_is_local),
        shared: global,
        owner,
        writer: rows[index].writer_machine_id.clone(),
    }
}

pub(super) fn local_machine_in(conn: &Connection) -> StoreResult<MachineId> {
    let id: String = conn.query_row("SELECT id FROM machines WHERE is_local=1", [], |row| {
        row.get(0)
    })?;
    Ok(MachineId::from_raw(id))
}

/// The `people` id of the person this Machine belongs to, once known.
fn local_person_in(conn: &Connection) -> StoreResult<Option<String>> {
    Ok(conn.query_row(
        "SELECT person_id FROM machines WHERE is_local=1",
        [],
        |row| row.get(0),
    )?)
}

/// Know `id` as a person, named `name` when one is given. An id outside
/// the trackers' forms is not a person and is skipped.
fn name_person_in(conn: &Connection, id: &str, name: Option<&str>) -> StoreResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO people(id,name) VALUES(?1,?2)",
        params![id, name],
    )?;
    conn.execute(
        "UPDATE people SET name=?2 WHERE id=?1 AND ?2 IS NOT NULL AND name IS NOT ?2",
        params![id, name],
    )?;
    Ok(())
}

fn reading_in(conn: &Connection, task: &TaskId) -> StoreResult<Reading> {
    Ok(read_log(&log_in(conn, task)?, &local_machine_in(conn)?))
}

/// Apply observed display labels without changing the saved owner.
pub fn label_owner(owner: &mut TaskOwner, names: &HashMap<MachineId, String>) {
    if let Some(label) = owner.machine.id.as_ref().and_then(|id| names.get(id)) {
        owner.machine.label = Some(label.clone());
    }
}

pub(super) fn ownership_in(conn: &Connection, task: &TaskId) -> StoreResult<TaskOwnership> {
    Ok(ownership_from_log(
        log_in(conn, task)?,
        &local_machine_in(conn)?,
    ))
}

fn ownership_from_log(log: Vec<TaskOwnershipEntry>, local: &MachineId) -> TaskOwnership {
    let reading = read_log(&log, local);
    TaskOwnership {
        owner: reading.owner,
        superseded_by: reading.superseded_by,
        log,
    }
}

/// An unfinished Task a Machine owns: the owner as the log names them, and
/// when the latest entry naming the Machine was written.
#[derive(Debug)]
pub(super) struct HeldTask {
    pub(super) task: TaskId,
    pub(super) owner: TaskOwner,
    pub(super) since: Option<i64>,
}

/// The unfinished Tasks whose current owner is `machine`. Reads only the store.
pub(super) fn held_in(conn: &Connection, machine: &MachineId) -> StoreResult<Vec<HeldTask>> {
    let candidates = {
        let mut statement = conn.prepare(
            "SELECT DISTINCT o.task_id FROM task_ownership o JOIN tasks t ON t.id=o.task_id
             WHERE o.machine_id=?1 AND t.planning_state IS NOT 'completed' AND t.abandoned_at IS NULL
             ORDER BY o.task_id",
        )?;
        let rows = statement.query_map([machine.as_str()], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let candidates: Vec<_> = candidates.into_iter().map(TaskId::from_raw).collect();
    let (_, mut ownerships) = ownerships_in(conn, &candidates)?;
    let mut held = Vec::new();
    for task in candidates {
        let Some(ownership) = ownerships.remove(&task) else {
            continue;
        };
        let since = ownership.since(machine);
        let Some(owner) = ownership
            .owner
            .filter(|owner| owner.machine.id.as_ref() == Some(machine))
        else {
            continue;
        };
        held.push(HeldTask { task, owner, since });
    }
    Ok(held)
}

pub(super) fn owned_in(conn: &Connection, task: &TaskId) -> StoreResult<bool> {
    Ok(reading_in(conn, task)?.owner.is_some())
}

/// Whether this Machine holds the Task by a claim nobody has claimed after.
fn claimed_here_in(conn: &Connection, task: &TaskId) -> StoreResult<bool> {
    let local = local_machine_in(conn)?;
    Ok(read_log(&log_in(conn, task)?, &local).claimed_here(&local))
}

impl Reading {
    fn route(
        &self,
        local: &MachineId,
        me: &OwnershipFacts,
        hub: Option<&MachineId>,
    ) -> (MachineId, bool) {
        let fallback = (me.owning_machine.clone(), false);
        let Some(holder) = &self.owner else {
            return fallback;
        };
        let Some(machine) = &holder.machine.id else {
            return fallback;
        };
        let delegated = hub.is_some() && self.writer.as_ref() == hub;
        if me.holds(local, holder) && (delegated || me.knows_machine(local, machine)) {
            (machine.clone(), true)
        } else {
            fallback
        }
    }

    fn claimed_here(&self, local: &MachineId) -> bool {
        self.superseded_by.is_none()
            && self
                .owner
                .as_ref()
                .and_then(|owner| owner.machine.id.as_ref())
                == Some(local)
    }

    fn check_execution(
        &self,
        conn: &Connection,
        task: &TaskId,
        me: &OwnershipFacts,
    ) -> StoreResult<()> {
        if let Some(holder) = self.shared.as_ref().or(self.owner.as_ref()) {
            require_mine_in(conn, task, me, holder)?;
        }
        Ok(())
    }
}

pub(super) fn check_execution_in(
    conn: &Connection,
    task: &TaskId,
    me: &OwnershipFacts,
) -> StoreResult<()> {
    reading_in(conn, task)?.check_execution(conn, task, me)
}

fn task_label(conn: &Connection, task: &TaskId) -> StoreResult<String> {
    Ok(super::children::short_task_id(conn, task)?.unwrap_or_else(|| task.to_string()))
}

fn require_mine_in(
    conn: &Connection,
    task: &TaskId,
    me: &OwnershipFacts,
    holder: &TaskOwner,
) -> StoreResult<()> {
    if me.holds(&local_machine_in(conn)?, holder) {
        return Ok(());
    }
    let mut holder = holder.clone();
    label_owner(&mut holder, &me.declared_machines);
    Err(StoreError::TaskHeld {
        identifier: task_label(conn, task)?,
        holder: Box::new(holder),
    })
}

/// Whether a holder is you, checked in order: your `people` id; else your
/// person key (Git `user.email`), even on a Machine you registered; else, for
/// a keyless entry written before keys, one of your Machines. A different id
/// alone doesn't mean someone else: connecting Linear moves this Machine from
/// `journal:<key>` to `linear:<viewer>`, and earlier claims keep the journal
/// id. Names are display only.
fn holds(person: &Person, holder: &TaskOwner, is_mine: impl Fn(&MachineId) -> bool) -> bool {
    if holder.person_id.is_some() && holder.person_id == person.id {
        return true;
    }
    if let Some(key) = &holder.person_key {
        return person.key.as_ref() == Some(key);
    }
    holder.machine.id.as_ref().is_some_and(is_mine)
}

/// You, as an ownership reading recognizes you: your person and your
/// Machines, this one and those registered with `lf machine add`. Read once
/// per repository, then [`You::holds`] recognizes your claims without a
/// statement each.
#[derive(Debug, Clone)]
pub struct You {
    pub person: Person,
    pub machines: HashSet<MachineId>,
}

impl You {
    pub fn holds(&self, holder: &TaskOwner) -> bool {
        holds(&self.person, holder, |machine| {
            self.machines.contains(machine)
        })
    }
}

/// What an ownership write needs from outside the store: you in the Task's
/// repository (Git `user.email` is your person key), whether the repository
/// has a remote tracker, the Machines you registered and your Machine
/// for the Task's Wave or repository. Reading them spawns `git` and loads
/// configuration files, so callers read them before they take the write lock.
#[derive(Debug, Clone)]
pub struct OwnershipFacts {
    pub scope: super::scope_defaults::TaskScope,
    pub person: Person,
    pub planning_connected: bool,
    pub declared_machines: HashMap<MachineId, String>,
    pub local_label: String,
    pub owning_machine: MachineId,
}

/// The person an entry names: their display name, stable key and `people` id.
#[derive(Debug, Clone, Default)]
pub struct Person {
    pub name: Option<String>,
    pub key: Option<String>,
    pub id: Option<String>,
}

impl From<TaskOwner> for Person {
    fn from(owner: TaskOwner) -> Self {
        Self {
            name: owner.person,
            key: owner.person_key,
            id: owner.person_id,
        }
    }
}

impl OwnershipFacts {
    fn knows_machine(&self, local: &MachineId, machine: &MachineId) -> bool {
        machine == local || self.declared_machines.contains_key(machine)
    }

    fn holds(&self, local: &MachineId, holder: &TaskOwner) -> bool {
        holds(&self.person, holder, |machine| {
            self.knows_machine(local, machine)
        })
    }

    fn claimant(&self) -> StoreResult<&Person> {
        if self.person.key.is_none() {
            return Err(StoreError::InvalidData(
                "claiming needs your Git user.email, which identifies you to teammates; run `git config --global user.email you@example.com`".into(),
            ));
        }
        Ok(&self.person)
    }

    pub fn planning_connected(&self) -> bool {
        self.planning_connected
    }
    pub fn matches_task_in(&self, conn: &Connection, task: &TaskId) -> StoreResult<bool> {
        Ok(super::scope_defaults::task_scope_in(conn, task)? == self.scope)
    }
    pub(super) fn matches_promotion_in(
        &self,
        conn: &Connection,
        task: &crate::work::task::NewTask,
        wave: Option<&loopflow_model::id::WaveId>,
    ) -> StoreResult<bool> {
        Ok(super::scope_defaults::promotion_scope_in(conn, task, wave)? == self.scope)
    }
}

/// Only execution routing accepts a destination delegated by the selected hub.
pub(super) fn route_in(
    conn: &Connection,
    task: &TaskId,
    me: &OwnershipFacts,
    hub: Option<&MachineId>,
) -> StoreResult<(MachineId, bool)> {
    let local = local_machine_in(conn)?;
    let reading = read_log(&log_in(conn, task)?, &local);
    Ok(reading.route(&local, me, hub))
}

/// Write on your holding Machine, or your Wave's Machine if you don't hold the Task.
fn require_writer_in(
    conn: &Connection,
    task: &TaskId,
    me: &OwnershipFacts,
) -> StoreResult<(MachineId, Reading)> {
    let local = local_machine_in(conn)?;
    let reading = read_log(&log_in(conn, task)?, &local);
    let (writer, _) = reading.route(&local, me, None);
    // Until a move this Machine began arrives, its target has not taken the
    // Task: the next entry, which ends the move, is written here.
    if writer != local && super::work_moves::move_in_flight_in(conn, task)?.is_none() {
        return Err(StoreError::InvalidAuthority(format!(
            "Task {task} ownership is written on Machine {writer}; run the command there"
        )));
    }
    Ok((local, reading))
}

/// A move and an unclaim end your own claim; someone else's stays theirs.
/// `None` when nobody owns the Task.
fn my_claim_in(
    conn: &Connection,
    task: &TaskId,
    me: &OwnershipFacts,
) -> StoreResult<Option<(MachineId, TaskOwner)>> {
    let (local, reading) = require_writer_in(conn, task, me)?;
    match reading.owner {
        None => Ok(None),
        Some(holder) => {
            require_mine_in(conn, task, me, &holder)?;
            Ok(Some((local, holder)))
        }
    }
}

/// A claim by the same person naming `target`: the Task moves there.
fn move_in(
    conn: &Connection,
    task: &TaskId,
    target: &MachineId,
    me: &OwnershipFacts,
) -> StoreResult<TaskOwnershipEntry> {
    let person = match my_claim_in(conn, task, me)? {
        Some((_, holder)) => {
            if holder.machine.id.as_ref() == Some(target) {
                return Err(StoreError::InvalidData(format!(
                    "Task {task} is already on Machine {target}"
                )));
            }
            let mut person = Person::from(holder);
            // A claim can predate the first successful Linear viewer lookup.
            if linear_viewer(person.id.as_deref()).is_none()
                && linear_viewer(me.person.id.as_deref()).is_some()
            {
                person.id.clone_from(&me.person.id);
            }
            person
        }
        None => {
            let person = me.claimant()?.clone();
            if me.planning_connected {
                start_claimed_task(conn, task)?;
            }
            person
        }
    };
    append_in(
        conn,
        task,
        OwnershipKind::Claim,
        person,
        target,
        me.planning_connected,
    )
}

pub(super) fn hand_off_in(
    conn: &Connection,
    task: &TaskId,
    target: &MachineId,
    me: &OwnershipFacts,
) -> StoreResult<TaskOwnershipEntry> {
    let entry = move_in(conn, task, target, me)?;
    super::sessions::complete_primary_session_in(
        conn,
        &crate::session::PrimaryScope::Task(task.clone()),
    )?;
    Ok(entry)
}

/// Published text names only what the entry carries: a public name, else the
/// Machine id. Local labels and hostnames never leave this Machine.
fn describe(entry: &TaskOwnershipEntry) -> String {
    let who =
        loopflow_model::durable::person_text(entry.person.as_deref(), entry.person_key.as_deref());
    let place = entry
        .machine_label
        .clone()
        .or(entry.machine_id.as_ref().map(|id| id.to_string()))
        .unwrap_or_else(|| "an unknown Machine".into());
    match entry.kind {
        OwnershipKind::Claim => format!("{who} claimed this on {place}"),
        OwnershipKind::Unassign => format!("{who} unassigned this on {place}"),
    }
}

/// The marked text an entry travels in; `ingest_ownership_marker` reads it.
pub fn marker(entry: &TaskOwnershipEntry) -> StoreResult<String> {
    // Escape angle brackets so a person name cannot close the HTML comment.
    let json = serde_json::to_string(entry)?
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    Ok(format!("{MARKER}{json} -->"))
}

/// Append a local entry and deliver it as a marked Task comment. The comment
/// travels through the existing Linear delivery or to the hub.
fn append_in(
    conn: &Connection,
    task: &TaskId,
    kind: OwnershipKind,
    person: Person,
    machine: &MachineId,
    planning_connected: bool,
) -> StoreResult<TaskOwnershipEntry> {
    let local = local_machine_in(conn)?;
    if let Some(id) = &person.id {
        name_person_in(conn, id, person.name.as_deref())?;
    }
    // With a tracker its comment order decides, and no claim loses.
    let id = OwnershipEntryId::new();
    let (order, seen) = if planning_connected {
        (None, None)
    } else {
        let seen = standing(&log_in(conn, task)?)
            .last()
            .map_or_else(|| id.clone(), |held| held.id.clone());
        (Some(next_order_in(conn, task)?), Some(seen))
    };
    let entry = TaskOwnershipEntry {
        id,
        task_id: task.clone(),
        kind,
        person: person.name,
        person_key: person.key,
        person_id: person.id,
        machine_id: Some(machine.clone()),
        // Private Machines publish no label; teammates see the id.
        machine_label: if *machine == local {
            super::durable::local_public_name_in(conn)?
        } else {
            None
        },
        writer_machine_id: Some(local.clone()),
        at: time::OffsetDateTime::now_utc().unix_timestamp(),
        order,
        seen,
    };
    conn.execute(
        "INSERT INTO task_ownership(id,task_id,kind,person,person_key,machine_id,machine_label,
             at,ordered_at,writer_machine_id,written_here,person_id,seen)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,1,?11,?12)",
        params![
            entry.id.as_str(),
            task.as_str(),
            kind.as_str(),
            entry.person,
            entry.person_key,
            machine.as_str(),
            entry.machine_label,
            entry.at,
            entry.order,
            local.as_str(),
            entry.person_id,
            entry.seen.as_ref().map(OwnershipEntryId::as_str)
        ],
    )?;
    let created_at = match entry.order {
        Some(ms) => time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
            .map_err(|error| StoreError::InvalidData(error.to_string()))?,
        None => time::OffsetDateTime::now_utc(),
    }
    .format(&time::format_description::well_known::Rfc3339)
    .map_err(|error| StoreError::InvalidData(error.to_string()))?;
    super::task_comments::insert_authored_comment(
        conn,
        task,
        &TaskComment {
            id: uuid::Uuid::new_v4().to_string(),
            body: format!("{}\n\n{}", describe(&entry), marker(&entry)?),
            author: TaskCommentAuthor::Integration,
            created_at: Some(created_at),
        },
    )?;
    // A move keeps the person, so planning's assignee and state stay.
    match kind {
        OwnershipKind::Claim if planning_connected && *machine == local => {
            start_claimed_task(conn, task)?;
        }
        OwnershipKind::Unassign => assign_task_owner_in(conn, task, None)?,
        OwnershipKind::Claim => {}
    }
    Ok(entry)
}

fn start_claimed_task(conn: &Connection, task: &TaskId) -> StoreResult<()> {
    let state: Option<String> = conn.query_row(
        "SELECT planning_state FROM tasks WHERE id=?1",
        [task.as_str()],
        |row| row.get(0),
    )?;
    if matches!(
        state.as_deref(),
        None | Some("unstarted" | "backlog" | "triage")
    ) {
        super::task_state::decide_in(conn, task, "started")?;
    }
    Ok(())
}

/// Ordinary execution can claim an unowned Task, but never take it over.
pub(super) fn claim_in(conn: &Connection, task: &TaskId, me: &OwnershipFacts) -> StoreResult<()> {
    let (local, reading) = require_writer_in(conn, task, me)?;
    reading.check_execution(conn, task, me)?;
    claim_if_needed(conn, task, me, &local, &reading)?;
    Ok(())
}

fn claim_if_needed(
    conn: &Connection,
    task: &TaskId,
    me: &OwnershipFacts,
    local: &MachineId,
    reading: &Reading,
) -> StoreResult<Option<TaskOwnershipEntry>> {
    if reading.claimed_here(local)
        && reading
            .owner
            .as_ref()
            .is_some_and(|owner| me.holds(local, owner))
    {
        return Ok(None);
    }
    append_in(
        conn,
        task,
        OwnershipKind::Claim,
        me.claimant()?.clone(),
        local,
        me.planning_connected,
    )
    .map(Some)
}

#[cfg(test)]
thread_local! {
    pub(crate) static CLOCK_MS: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

fn wall_clock_ms() -> i64 {
    #[cfg(test)]
    if let Some(at) = CLOCK_MS.with(std::cell::Cell::get) {
        return at;
    }
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

/// Claims use the wall clock and sort after every entry known for the Task.
fn next_order_in(conn: &Connection, task: &TaskId) -> StoreResult<i64> {
    let latest: i64 = conn.query_row(
        "SELECT COALESCE(max(ordered_at)+1,0) FROM task_ownership WHERE task_id=?1",
        [task.as_str()],
        |row| row.get(0),
    )?;
    Ok(wall_clock_ms().max(latest))
}

/// The tracker's order for an entry its comment carries: the comment's time.
pub(super) fn provider_order(created_at: Option<&str>) -> Option<i64> {
    created_at
        .and_then(|at| {
            time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339).ok()
        })
        .map(|at| (at.unix_timestamp_nanos() / 1_000_000) as i64)
}

/// Parse a marked ownership comment into the log of the Task that holds it.
/// Each Machine keeps the entry's own order. If it has none, the first
/// observation stamps the tracker's order. Repeated entries keep that stamp.
pub(super) fn ingest_marker_in(
    conn: &Connection,
    task: &TaskId,
    body: &str,
    ordered_at: Option<i64>,
    machine_names: &HashMap<MachineId, String>,
) -> StoreResult<bool> {
    let Some(entry) = parse_marker(body) else {
        return Ok(false);
    };
    ingest_entry_in(conn, task, entry, ordered_at, machine_names)
}

fn parse_marker(body: &str) -> Option<TaskOwnershipEntry> {
    let (_, rest) = body.split_once(MARKER)?;
    let (entry, _) = rest.split_once("-->")?;
    serde_json::from_str(entry.trim()).ok()
}

fn ingest_entry_in(
    conn: &Connection,
    task: &TaskId,
    entry: TaskOwnershipEntry,
    ordered_at: Option<i64>,
    machine_names: &HashMap<MachineId, String>,
) -> StoreResult<bool> {
    if entry.machine_id.is_none() || entry.order.is_none() != entry.seen.is_none() {
        return Ok(false);
    }
    let ordered_at = entry.order.or(ordered_at);
    let held = claimed_here_in(conn, task)?;
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO task_ownership(id,task_id,kind,person,person_key,machine_id,
             machine_label,at,ordered_at,writer_machine_id,written_here,person_id,seen)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,0,?11,?12)",
        params![
            entry.id.as_str(),
            task.as_str(),
            entry.kind.as_str(),
            entry.person,
            entry.person_key,
            entry.machine_id.as_ref().map(MachineId::as_str),
            entry.machine_label,
            entry.at,
            ordered_at,
            entry.writer_machine_id.as_ref().map(MachineId::as_str),
            entry.person_id,
            entry.seen.as_ref().map(OwnershipEntryId::as_str)
        ],
    )? > 0;
    if let (true, Some(id)) = (inserted, &entry.person_id) {
        name_person_in(conn, id, entry.person.as_deref())?;
    }
    if !inserted {
        if let Some(ordered_at) = ordered_at {
            conn.execute(
                "UPDATE task_ownership SET ordered_at=?2 WHERE id=?1 AND task_id=?3 AND ordered_at IS NULL",
                params![entry.id.as_str(), ordered_at, task.as_str()],
            )?;
        }
    }
    if inserted && entry.kind == OwnershipKind::Claim {
        notify_superseded_in(conn, task, &entry, held, machine_names)?;
    }
    Ok(inserted)
}

/// What an arriving claim means for this Machine's own, told to live Sessions
/// as direction. A later claim that this Machine's open claim outlives cancels
/// nothing; the claimant decides what to do. A claim made first, which this
/// Machine's claim (`held` before the arrival) was written without seeing,
/// holds the Task: the run here is interrupted and its work stays where it is.
/// `machine_names` is observed above SQL, read before the write.
fn notify_superseded_in(
    conn: &Connection,
    task: &TaskId,
    entry: &TaskOwnershipEntry,
    held: bool,
    machine_names: &HashMap<MachineId, String>,
) -> StoreResult<()> {
    let reading = reading_in(conn, task)?;
    let local = local_machine_in(conn)?;
    let (text, lost) = match (reading.owner, reading.superseded_by) {
        (Some(mut owner), Some(mut later)) => {
            label_owner(&mut owner, machine_names);
            label_owner(&mut later, machine_names);
            let id = task_label(conn, task)?;
            let text = format!(
                "Also claimed later by {later}. Nothing was cancelled for {owner}. Work stays in \
                 this checkout. Run `lf work claim {id}` before starting or continuing a Run here, \
                 or use `lf work unassign {id}` or `lf work move {id} --to <machine>` to end this claim."
            );
            (text, false)
        }
        (Some(mut first), None) if held && first.machine.id.as_ref() != Some(&local) => {
            label_owner(&mut first, machine_names);
            let id = task_label(conn, task)?;
            let text = format!(
                "{first} claimed this Task first, before this Machine had seen it, so the \
                 claim made here did not hold. The run here was stopped and its work stays \
                 in this checkout. Run `lf work claim {id}` to take the Task over."
            );
            (text, true)
        }
        _ => return Ok(()),
    };
    let steer = super::steers::save_in(
        conn,
        ("task", task.as_str()),
        &format!("ownership:{}", entry.id),
        "local",
        &loopflow_model::durable::Author::Named("Loopflow".into()),
        &text,
        crate::steer::SteerDeliveryMode::Immediate,
    )?;
    super::children::insert_task_event_in(
        conn,
        task,
        &crate::work::task::TaskEventKind::Steer { steer_id: steer.id },
    )?;
    if lost {
        super::children::insert_task_event_in(
            conn,
            task,
            &crate::work::task::TaskEventKind::Interrupt,
        )?;
    }
    Ok(())
}

fn linear_viewer(person: Option<&str>) -> Option<&str> {
    person?.strip_prefix("linear:").filter(|id| !id.is_empty())
}

/// Read each log once after inbound writes, including any ownership markers.
pub(super) fn reassert_in(
    conn: &Connection,
    tasks: &[TaskId],
    planning_connected: bool,
    tracker: Option<TrackerKind>,
) -> StoreResult<()> {
    if tasks.is_empty() {
        return Ok(());
    }
    let local = local_machine_in(conn)?;
    let person = local_person_in(conn)?;
    for (task, log) in logs_in(conn, tasks)? {
        let reading = read_log(&log, &local);
        if !reading.claimed_here(&local) {
            continue;
        }
        let holder = reading.owner.expect("a local claim has a holder");
        if reading.reassert {
            append_in(
                conn,
                &task,
                OwnershipKind::Claim,
                holder.clone().into(),
                &local,
                planning_connected,
            )?;
        }
        if tracker == Some(TrackerKind::Linear) {
            if let Some(viewer) = linear_viewer(holder.person_id.as_deref())
                .or_else(|| linear_viewer(person.as_deref()))
            {
                let open: bool = conn.query_row(
                    "SELECT planning_state IS NOT 'completed'
                     AND abandoned_at IS NULL AND planning_deleted_at IS NULL FROM tasks WHERE id=?1",
                    [task.as_str()], |row| row.get(0))?;
                if open {
                    assign_task_owner_in(conn, &task, Some(viewer))?;
                }
            }
        }
    }
    Ok(())
}

/// Repository evidence for the complete held set, acquired without configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldPlanningScope {
    pub machine: MachineId,
    pub repositories: HashMap<TaskId, (RepositoryId, String)>,
}

pub(super) fn held_planning_scope_in(
    conn: &Connection,
    machine: &MachineId,
) -> StoreResult<HeldPlanningScope> {
    let held = held_in(conn, machine)?;
    let mut query = conn.prepare(
        "SELECT t.id,t.repository_id,r.repo FROM json_each(?1) ids
         CROSS JOIN tasks t ON t.id=ids.value
         CROSS JOIN repository_plans r ON r.id=t.repository_id",
    )?;
    let repositories = query
        .query_map(
            [super::children::ids_json(
                held.iter().map(|held| held.task.as_str()),
            )],
            |row| {
                Ok((
                    TaskId::from_raw(row.get::<_, String>(0)?),
                    (
                        RepositoryId::from_raw(row.get::<_, String>(1)?),
                        row.get(2)?,
                    ),
                ))
            },
        )?
        .collect::<Result<HashMap<_, _>, _>>()?;
    Ok(HeldPlanningScope {
        machine: machine.clone(),
        repositories,
    })
}

impl SqliteStore {
    pub fn held_planning_scope(&self, machine: &MachineId) -> StoreResult<HeldPlanningScope> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        held_planning_scope_in(&snapshot, machine)
    }
}

/// Move each open Task an ended Machine still owns to this Machine, in its
/// owner's name: the claim survives and the log keeps the Machine as history.
/// `planning` was observed for the complete saved `scope`. Returns `None` without writing
/// if a new claim needs planning facts; roll back and read them before retrying.
pub(super) fn hand_back_in(
    conn: &Connection,
    machine: &MachineId,
    scope: &HeldPlanningScope,
    planning: &HashMap<TaskId, bool>,
) -> StoreResult<Option<Vec<TaskId>>> {
    if scope.machine != *machine || held_planning_scope_in(conn, machine)? != *scope {
        return Ok(None);
    }
    let local = local_machine_in(conn)?;
    let held = held_in(conn, machine)?;
    if held.iter().any(|held| !planning.contains_key(&held.task)) {
        return Ok(None);
    }
    let mut tasks = Vec::with_capacity(held.len());
    for HeldTask { task, owner, .. } in held {
        let planning_connected = planning[&task];
        append_in(
            conn,
            &task,
            OwnershipKind::Claim,
            owner.into(),
            &local,
            planning_connected,
        )?;
        tasks.push(task);
    }
    Ok(Some(tasks))
}

pub(super) fn ingest_task_marker_in(
    conn: &Connection,
    task: &TaskId,
    marker: &str,
    me: &OwnershipFacts,
) -> StoreResult<bool> {
    let mut names = me.declared_machines.clone();
    names.insert(
        me.scope.placement.local_machine.clone(),
        me.local_label.clone(),
    );
    let Some(entry) = parse_marker(marker).filter(|entry| entry.task_id == *task) else {
        return Ok(false);
    };
    ingest_entry_in(conn, task, entry, None, &names)
}

impl SqliteStore {
    /// This Machine belongs to the person `id` names, as their planning
    /// tracker knows them; `name` is how they are shown.
    pub fn record_local_person(&self, id: &str, name: Option<&str>) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        name_person_in(&tx, id, name)?;
        tx.execute(
            "UPDATE machines SET person_id=?1 WHERE is_local=1 AND person_id IS NOT ?1
             AND EXISTS(SELECT 1 FROM people WHERE id=?1)",
            [id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn needs_linear_viewer(&self) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        if linear_viewer(local_person_in(&tx)?.as_deref()).is_some() {
            return Ok(false);
        }
        let local = local_machine_in(&tx)?;
        Ok(!held_in(&tx, &local)?.is_empty())
    }

    pub fn assert_linear_assignee(&self, task: &TaskId) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        reassert_in(
            &tx,
            std::slice::from_ref(task),
            true,
            Some(TrackerKind::Linear),
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn saved_task_ownership(&self, task: &TaskId) -> StoreResult<(MachineId, TaskOwnership)> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        Ok((local_machine_in(&snapshot)?, ownership_in(&snapshot, task)?))
    }

    pub fn task_owned(&self, task: &TaskId) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        owned_in(&snapshot, task)
    }

    /// Whether this Machine holds an open claim that Linear should show.
    pub fn task_claimed_here(&self, task: &TaskId) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        claimed_here_in(&snapshot, task)
    }

    pub fn check_execution_ownership(&self, task: &TaskId, me: &OwnershipFacts) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        check_execution_in(&snapshot, task, me)
    }

    pub fn claim_task_prepared(
        &self,
        task: &TaskId,
        me: &OwnershipFacts,
    ) -> StoreResult<Option<Option<TaskOwnershipEntry>>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !me.matches_task_in(&tx, task)? {
            return Ok(None);
        }
        super::children::task_on(&tx, task)?.ok_or(StoreError::NotFound)?;
        let (local, reading) = require_writer_in(&tx, task, me)?;
        let entry = claim_if_needed(&tx, task, me, &local, &reading)?;
        tx.commit()?;
        Ok(Some(entry))
    }

    /// Move your claim to `target`; the Task's primary Session here is
    /// completed, and the target admits its own on first connect.
    pub fn move_claim_prepared(
        &self,
        task: &TaskId,
        target: &MachineId,
        me: &OwnershipFacts,
    ) -> StoreResult<Option<TaskOwnershipEntry>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !me.matches_task_in(&tx, task)? {
            return Ok(None);
        }
        let entry = hand_off_in(&tx, task, target, me)?;
        tx.commit()?;
        Ok(Some(entry))
    }

    /// Begin moving the Task to `target`: write its claim naming the target
    /// and record the move as leaving, in one
    /// transaction. Written before the move stops anything, so nothing here
    /// starts the Task again; its conversation travels with it, and the move
    /// completes it once taken.
    pub fn begin_task_move_prepared(
        &self,
        task: &TaskId,
        target: &MachineId,
        me: &OwnershipFacts,
    ) -> StoreResult<Option<TaskOwnershipEntry>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !me.matches_task_in(&tx, task)? {
            return Ok(None);
        }
        super::task_pause::require_settled_in(&tx, task)?;
        let entry = move_in(&tx, task, target, me)?;
        tx.execute(
            "DELETE FROM work_moves WHERE work_id=?1 AND state IN ('leaving','sent')",
            [task.as_str()],
        )?;
        tx.execute(
            "INSERT INTO work_moves(move_id,work_id,from_machine_id,to_machine_id,state,at,claim_id)
             VALUES(?6,?1,?2,?3,'leaving',?4,?5)",
            params![
                task.as_str(),
                local_machine_in(&tx)?.as_str(),
                target.as_str(),
                crate::rows::now_unix(),
                entry.id.as_str(),
                loopflow_model::durable::MoveId::new().as_str()
            ],
        )?;
        tx.commit()?;
        Ok(Some(entry))
    }

    /// Take back a claim this Machine sent if the move could not leave or the
    /// destination confirmed its launch started nothing. Nothing may follow
    /// the claim in the log. A failed move stays with its sender, while a failed
    /// launch restores the owner from before placement, if any.
    pub fn hand_back_prepared(
        &self,
        task: &TaskId,
        sent: &TaskOwnershipEntry,
        me: &OwnershipFacts,
    ) -> StoreResult<Option<TaskOwnershipEntry>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !me.matches_task_in(&tx, task)? {
            return Ok(None);
        }
        let local = local_machine_in(&tx)?;
        let rows = log_in(&tx, task)?;
        let Some((last, before)) = rows.split_last().filter(|(last, _)| {
            last.id == sent.id
                && last.kind == OwnershipKind::Claim
                && last.writer_machine_id.as_ref() == Some(&local)
        }) else {
            return Err(StoreError::InvalidAuthority(format!(
                "Task {task} changed hands after its move {}; it stays where that left it",
                sent.id
            )));
        };
        let leaving = tx.execute(
            "DELETE FROM work_moves WHERE work_id=?1 AND state='leaving' AND claim_id=?2",
            params![task.as_str(), sent.id.as_str()],
        )? > 0;
        let (kind, owner) = match read_log(before, &local).owner {
            Some(owner) => (OwnershipKind::Claim, owner),
            None if leaving => (OwnershipKind::Claim, last.owner()),
            None => (OwnershipKind::Unassign, last.owner()),
        };
        let entry = append_in(&tx, task, kind, owner.into(), &local, me.planning_connected)?;
        tx.commit()?;
        Ok(Some(entry))
    }

    /// Take in an entry another Machine wrote, before planning delivers its
    /// comment. Without a tracker it carries its own order, which its writer
    /// gave it after every entry it held for the Task.
    pub fn ingest_ownership_marker_prepared(
        &self,
        task: &TaskId,
        marker: &str,
        me: &OwnershipFacts,
    ) -> StoreResult<Option<bool>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !me.matches_task_in(&tx, task)? {
            return Ok(None);
        }
        let inserted = ingest_task_marker_in(&tx, task, marker, me)?;
        tx.commit()?;
        Ok(Some(inserted))
    }

    /// Fence existing watches before pushing. The release transaction also
    /// fences any watch registered while the checkout was being removed.
    pub fn stop_task_landings(&self, task: &TaskId) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        stop_landings_in(&conn, task)
    }

    pub fn check_unassign(&self, task: &TaskId, me: &OwnershipFacts) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        my_claim_in(&snapshot, task, me)?;
        super::task_pause::require_settled_in(&snapshot, task)
    }

    /// Release local execution even for a claim ended on an older build.
    pub fn unassign_task_prepared(
        &self,
        task: &TaskId,
        me: &OwnershipFacts,
    ) -> StoreResult<Option<Option<TaskOwnershipEntry>>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !me.matches_task_in(&tx, task)? {
            return Ok(None);
        }
        let claim = my_claim_in(&tx, task, me)?;
        super::task_pause::require_settled_in(&tx, task)?;
        if super::work_moves::move_in_flight_in(&tx, task)?.is_some() {
            return Err(StoreError::InvalidAuthority("Task move in flight".into()));
        }
        release_execution_in(&tx, task)?;
        let Some((local, holder)) = claim else {
            assign_task_owner_in(&tx, task, None)?;
            tx.commit()?;
            return Ok(Some(None));
        };
        let person = Person {
            name: me.person.name.clone(),
            key: me.person.key.clone().or(holder.person_key),
            id: me.person.id.clone().or(holder.person_id),
        };
        let entry = append_in(
            &tx,
            task,
            OwnershipKind::Unassign,
            person,
            &local,
            me.planning_connected,
        )?;
        tx.commit()?;
        Ok(Some(Some(entry)))
    }

    /// Queue the claiming person, or nobody, as Linear assignee unless Linear already shows it.
    pub fn assign_task_owner(&self, task: &TaskId, assignee: Option<&str>) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        assign_task_owner_in(&tx, task, assignee)?;
        tx.commit()?;
        Ok(())
    }
}

fn stop_landings_in(tx: &Connection, task: &TaskId) -> StoreResult<()> {
    tx.execute(
        "UPDATE pr_landings SET superseded_at=unixepoch(),generation=generation+1
         WHERE workspace_id IN (SELECT id FROM workspaces WHERE work_id=?1 AND ended_at IS NULL)
           AND superseded_at IS NULL AND state IN ('watching','repairing','blocked')",
        [task.as_str()],
    )?;
    Ok(())
}

fn release_execution_in(tx: &Connection, task: &TaskId) -> StoreResult<()> {
    let id = [task.as_str()];
    // A terminated carrier may have exited before recording its final step.
    let open = super::task_work::task_open_graph_pairs("?1");
    tx.execute(&format!(
        "UPDATE run_steps SET ended_at=unixepoch(),pid=NULL,os_started_at=NULL,error='Task unassigned'
         WHERE graph_lf_process_id IN (SELECT graph FROM ({open})) AND ended_at IS NULL"), id)?;
    tx.execute(&format!(
        "UPDATE run_attempts SET ended_at=unixepoch(),pid=NULL,os_started_at=NULL,error='Task unassigned'
         WHERE lf_process_id IN (SELECT graph FROM ({open}))"), id)?;
    super::runs::close_stop_in(tx, task)?;
    tx.execute(
        "UPDATE runs SET replaced_at=coalesce(replaced_at,unixepoch()), released_on_unassign=1
         WHERE rowid=(SELECT rowid FROM runs WHERE task_id=?1 AND is_primary=1 ORDER BY rowid DESC LIMIT 1)
           AND released_on_unassign=0", id)?;
    stop_landings_in(tx, task)?;
    super::workspaces::release_task_workspace_in(tx, task)?;
    tx.execute("DELETE FROM task_auto WHERE task_id=?1", id)?;
    tx.execute("DELETE FROM task_primary_sessions WHERE task_id=?1", id)?;
    tx.execute("DELETE FROM task_retirements WHERE task_id=?1", id)?;
    tx.execute("DELETE FROM work_local WHERE work_id=?1", id)?;
    tx.execute(
        "UPDATE agent_sessions SET completed_at=unixepoch()
         WHERE task_id=?1 AND primary_scope IS NULL AND completed_at IS NULL",
        id,
    )?;
    if tx.query_row(
        "SELECT planning_state IS 'started' FROM tasks WHERE id=?1",
        id,
        |r| r.get::<_, bool>(0),
    )? {
        super::task_state::decide_in(tx, task, "unstarted")?;
    }
    Ok(())
}

fn assign_task_owner_in(
    conn: &Connection,
    task: &TaskId,
    assignee: Option<&str>,
) -> StoreResult<()> {
    let current: Option<String> = conn.query_row(
        "SELECT planning_assignee FROM tasks WHERE id=?1",
        [task.as_str()],
        |row| row.get(0),
    )?;
    if current.as_deref() != assignee {
        super::planning_write::local(
            conn,
            &crate::work::edit::WorkEdit::for_target(
                task.as_str(),
                &[loopflow_model::plan::WorkValue::TaskAssignee(
                    assignee.map(str::to_owned),
                )],
            ),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{log_in, read_log, Reading};
    use crate::test_fixture::unowned_task as store_with_unowned_task;
    use loopflow_model::durable::{
        MachineId, MachineRef, OwnershipEntryId, OwnershipKind, TaskId, TaskOwner,
        TaskOwnershipEntry,
    };

    fn row(
        kind: OwnershipKind,
        person: &str,
        machine: &MachineId,
        writer: &MachineId,
    ) -> TaskOwnershipEntry {
        TaskOwnershipEntry {
            id: OwnershipEntryId::new(),
            task_id: TaskId::new(),
            kind,
            person: Some(person.into()),
            person_key: None,
            person_id: None,
            machine_id: Some(machine.clone()),
            machine_label: None,
            writer_machine_id: Some(writer.clone()),
            at: 1,
            order: None,
            seen: None,
        }
    }

    fn holder(person: &str, machine: &MachineId) -> Option<TaskOwner> {
        Some(TaskOwner {
            person: Some(person.into()),
            person_key: None,
            person_id: None,
            machine: MachineRef {
                id: Some(machine.clone()),
                label: None,
            },
        })
    }

    #[test]
    fn a_lost_concurrent_claim_does_not_authorize_execution() {
        let (_dir, store, task) = store_with_unowned_task();
        let me = crate::test_fixture::ownership(&store, store.task_scope(&task).unwrap());
        let mini = MachineId::new();
        let local = &me.owning_machine;
        let mut first = row(OwnershipKind::Claim, "Ada", &mini, &mini);
        first.person_key = Some("ada@example.com".into());
        let mut unseen = row(OwnershipKind::Claim, "Fixture", local, local);
        unseen.seen = Some(unseen.id.clone());
        let reading = read_log(&[first, unseen], local);
        let conn = store.conn.lock().unwrap();
        assert!(matches!(
            reading.check_execution(&conn, &task, &me),
            Err(crate::StoreError::TaskHeld { holder, .. }) if holder.who() == "Ada"
        ));
    }

    #[test]
    fn a_later_claim_wins_elsewhere_but_never_displaces_the_local_claim() {
        let (laptop, mini) = (MachineId::new(), MachineId::new());
        let rows = [
            row(OwnershipKind::Claim, "Jack", &laptop, &laptop),
            row(OwnershipKind::Claim, "Kim", &mini, &mini),
        ];
        assert_eq!(
            read_log(&rows, &laptop),
            Reading {
                shared: holder("Kim", &mini),
                owner: holder("Jack", &laptop),
                writer: Some(laptop.clone()),
                superseded_by: holder("Kim", &mini),
                reassert: false,
            }
        );
        let elsewhere = MachineId::new();
        assert_eq!(read_log(&rows, &elsewhere).owner, holder("Kim", &mini));
    }

    #[test]
    fn only_a_later_entry_written_here_ends_the_local_claim() {
        let (laptop, mini) = (MachineId::new(), MachineId::new());
        let mut rows = vec![
            row(OwnershipKind::Claim, "Jack", &laptop, &laptop),
            row(OwnershipKind::Claim, "Kim", &mini, &mini),
            row(OwnershipKind::Unassign, "Kim", &mini, &mini),
        ];
        let reading = read_log(&rows, &laptop);
        assert_eq!(reading.owner, holder("Jack", &laptop));
        assert_eq!(reading.superseded_by, None);
        assert!(reading.reassert);
        // The move: the same person's claim naming mini, written here.
        rows.push(row(OwnershipKind::Claim, "Jack", &mini, &laptop));
        assert_eq!(read_log(&rows, &laptop).owner, holder("Jack", &mini));
        // Every Machine stores the same rows and reads the same owner.
        assert_eq!(read_log(&rows, &mini).owner, holder("Jack", &mini));
        rows.push(row(OwnershipKind::Unassign, "Jack", &mini, &mini));
        assert_eq!(read_log(&rows, &laptop).owner, None);
    }

    #[test]
    fn only_open_linear_tasks_restore_the_claimants_assignee() {
        use crate::planning_sync::TrackerKind::{Asana, Linear};

        let (_dir, store, task) = store_with_unowned_task();
        store.record_local_person("linear:claimant", None).unwrap();
        let me = crate::test_fixture::ownership(&store, store.task_scope(&task).unwrap());
        store.claim_task_prepared(&task, &me).unwrap().unwrap();
        store.record_local_person("linear:viewer", None).unwrap();
        let mut conn = store.conn.lock().unwrap();
        for (tracker, state, expected) in [
            (None, "planning_state=NULL", None),
            (Some(Asana), "planning_state=NULL", None),
            (Some(Linear), "planning_state='completed'", None),
            (Some(Linear), "abandoned_at=1", None),
            (Some(Linear), "planning_deleted_at=1", None),
            (Some(Linear), "planning_state='started'", Some("claimant")),
        ] {
            let tx = conn.savepoint().unwrap();
            tx.execute(
                &format!("UPDATE tasks SET {state} WHERE id=?1"),
                [task.as_str()],
            )
            .unwrap();
            super::reassert_in(&tx, std::slice::from_ref(&task), tracker.is_some(), tracker)
                .unwrap();
            let assignee: Option<String> = tx
                .query_row(
                    "SELECT planning_assignee FROM tasks WHERE id=?1",
                    [task.as_str()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(assignee.as_deref(), expected, "{tracker:?} {state}");
        }
    }

    #[test]
    fn unstamped_entries_in_one_second_keep_their_written_order() {
        let (_dir, store, task) = store_with_unowned_task();
        let conn = store.conn.lock().unwrap();
        // Linear stamps tracker order later; until then a claim and the move
        // after it share a whole-second `at`, and the move's id may sort first.
        // An earlier lf wrote the move as `handoff`, which reads as a claim.
        for (id, kind) in [("own_zzzz", "claim"), ("own_aaaa", "handoff")] {
            conn.execute(
                "INSERT INTO task_ownership(id,task_id,kind,person,machine_id,at,ordered_at,written_here)
                 VALUES(?1,?2,?3,'Jack',?4,1,NULL,1)",
                rusqlite::params![id, task.as_str(), kind, MachineId::new().as_str()],
            )
            .unwrap();
        }
        let entries: Vec<(String, OwnershipKind)> = log_in(&conn, &task)
            .unwrap()
            .iter()
            .map(|row| (row.id.to_string(), row.kind))
            .collect();
        assert_eq!(
            entries,
            [
                ("own_zzzz".to_string(), OwnershipKind::Claim),
                ("own_aaaa".to_string(), OwnershipKind::Claim)
            ]
        );
    }

    #[test]
    fn a_recorded_entry_with_an_unknown_machine_is_owned_without_a_machine() {
        let laptop = MachineId::new();
        // Written as `recorded` before ownership travelled; it reads as a claim.
        let mut recorded = row(OwnershipKind::Claim, "", &laptop, &laptop);
        recorded.person = None;
        recorded.machine_id = None;
        assert_eq!(
            read_log(&[recorded], &laptop).owner,
            Some(TaskOwner {
                person: None,
                person_key: None,
                person_id: None,
                machine: MachineRef {
                    id: None,
                    label: None
                },
            })
        );
    }

    #[test]
    fn entries_a_released_lf_wrote_here_name_this_machine_as_their_writer() {
        use crate::migration_runner::{apply_before_migration, migration_section_sql};

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "task_machine_local",
        );
        let laptop = super::local_machine_in(&conn).unwrap();
        let mini = MachineId::new();
        for (id, machine, here) in [("own_here", &laptop, 1), ("own_there", &mini, 0)] {
            conn.execute(
                "INSERT INTO task_ownership(id,task_id,kind,person,machine_id,at,written_here)
                 VALUES(?1,'task_1','claim','Jack',?2,1,?3)",
                rusqlite::params![id, machine.as_str(), here],
            )
            .unwrap();
        }
        conn.execute_batch(&migration_section_sql("task_machine_local"))
            .unwrap();
        let writers: Vec<(String, Option<String>)> = conn
            .prepare("SELECT id,writer_machine_id FROM task_ownership ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            writers,
            [
                ("own_here".to_string(), Some(laptop.to_string())),
                ("own_there".to_string(), None)
            ]
        );
        // Still append-only, writer included.
        assert!(conn
            .execute("UPDATE task_ownership SET writer_machine_id=NULL", [])
            .is_err());
    }

    #[test]
    fn the_planning_journal_user_names_this_machines_person() {
        use crate::migration_runner::{apply_before_migration, migration_section_sql};

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "task_machine_local",
        );
        let key = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO planning_user(singleton,user_key) VALUES(1,?1)",
            [&key],
        )
        .unwrap();
        conn.execute_batch(&migration_section_sql("task_machine_local"))
            .unwrap();
        assert_eq!(
            super::local_person_in(&conn).unwrap(),
            Some(format!("journal:{key}"))
        );
    }
}
