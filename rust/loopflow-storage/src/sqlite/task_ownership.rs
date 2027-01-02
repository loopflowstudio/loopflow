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
use crate::{ClaimRejection, StoreError, StoreResult};
use loopflow_model::comment::{TaskComment, TaskCommentAuthor};
use loopflow_model::durable::{
    MachineId, OwnershipEntryId, OwnershipKind, RepositoryId, TaskOwner, TaskOwnership,
    TaskOwnershipEntry,
};
use loopflow_model::id::WorkId;

use super::children::ids_json;
use super::SqliteStore;

const MARKER: &str = "<!-- loopflow-ownership:";

pub(super) fn log_in(conn: &Connection, task: &WorkId) -> StoreResult<Vec<TaskOwnershipEntry>> {
    Ok(logs_in(conn, &ids_json([task.as_str()]))?
        .remove(task)
        .unwrap_or_default())
}

/// Each Task's ownership log, in one statement.
pub(super) fn logs_in(
    conn: &Connection,
    ids: &str,
) -> StoreResult<HashMap<WorkId, Vec<TaskOwnershipEntry>>> {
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
    let mut rows = statement.query([ids])?;
    let mut logs = HashMap::<WorkId, Vec<TaskOwnershipEntry>>::new();
    while let Some(row) = rows.next()? {
        let entry = TaskOwnershipEntry {
            id: OwnershipEntryId::from_raw(row.get::<_, String>(0)?),
            kind: serde_json::from_value(row.get::<_, String>(1)?.into())?,
            person: row.get(2)?,
            person_key: row.get(3)?,
            machine_id: row.get::<_, Option<String>>(4)?.map(MachineId::from_raw),
            machine_label: row.get(5)?,
            at: row.get(6)?,
            writer_machine_id: row.get::<_, Option<String>>(7)?.map(MachineId::from_raw),
            task_id: row.get(8)?,
            person_id: row.get(9)?,
            seen: row
                .get::<_, Option<String>>(10)?
                .map(OwnershipEntryId::from_raw),
            order: row.get(11)?,
        };
        logs.entry(entry.task_id.clone()).or_default().push(entry);
    }
    Ok(logs)
}

/// The synchronized claim used by planning, independent of this Machine's local hold.
pub(super) fn planning_owner(log: &[TaskOwnershipEntry]) -> Option<TaskOwner> {
    standing(log)
        .entries
        .last()
        .and_then(|entry| holder_after(entry))
}

/// Each listed Task's ownership as this Machine reads it, with Machine
/// labels as written; Tasks without an owner are absent.
pub(super) fn ownerships_in(
    conn: &Connection,
    ids: &str,
) -> StoreResult<(MachineId, HashMap<WorkId, TaskOwnership>)> {
    let local = local_machine_in(conn)?;
    let mut owned = HashMap::new();
    for (task, log) in logs_in(conn, ids)? {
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
pub struct Reading {
    /// The shared holder can differ from an open local claim after takeover.
    pub(super) shared: Option<TaskOwner>,
    owner: Option<TaskOwner>,
    writer: Option<MachineId>,
    superseded_by: Option<TaskOwner>,
    /// This Machine holds an open claim that the tracker order no longer shows,
    /// for a reason other than a later claim.
    reassert: bool,
}

struct StandingLog<'a> {
    entries: Vec<&'a TaskOwnershipEntry>,
    rejected: Vec<(&'a OwnershipEntryId, ClaimRejection)>,
}

impl StandingLog<'_> {
    fn rejection(&self, id: &OwnershipEntryId) -> Option<&ClaimRejection> {
        self.rejected
            .iter()
            .find_map(|(key, why)| (*key == id).then_some(why))
    }
}

/// Only a claim that saw the holder may displace it. An incomplete chain
/// stays out of effect until its missing ancestor arrives.
fn standing(rows: &[TaskOwnershipEntry]) -> StandingLog<'_> {
    let mut log = StandingLog {
        entries: Vec::with_capacity(rows.len()),
        rejected: Vec::new(),
    };
    for (index, row) in rows.iter().enumerate() {
        if let (OwnershipKind::Claim, Some(held), Some(seen)) =
            (&row.kind, log.entries.last(), &row.seen)
        {
            if held.kind != OwnershipKind::Unassign && *seen != held.id {
                // next_order_in places each parent before its descendants.
                let why = if let Some(parent) = log.rejection(seen) {
                    parent.clone()
                } else if *seen == row.id || rows[..index].iter().any(|prior| prior.id == *seen) {
                    ClaimRejection::Lost
                } else {
                    ClaimRejection::MissingAncestry {
                        missing: seen.clone(),
                    }
                };
                log.rejected.push((&row.id, why));
                continue;
            }
        }
        log.entries.push(row);
    }
    log
}

pub(super) fn read_log(rows: &[TaskOwnershipEntry], local: &MachineId) -> Reading {
    read_standing(&standing(rows).entries, local)
}

fn read_standing(rows: &[&TaskOwnershipEntry], local: &MachineId) -> Reading {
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
pub(super) fn local_person_in(conn: &Connection) -> StoreResult<Option<String>> {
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

fn reading_in(conn: &Connection, task: &WorkId) -> StoreResult<Reading> {
    Ok(read_log(&log_in(conn, task)?, &local_machine_in(conn)?))
}

/// Apply observed display labels without changing the saved owner.
pub fn label_owner(owner: &mut TaskOwner, names: &HashMap<MachineId, String>) {
    if let Some(label) = owner.machine.id.as_ref().and_then(|id| names.get(id)) {
        owner.machine.label = Some(label.clone());
    }
}

pub(super) fn ownership_in(conn: &Connection, task: &WorkId) -> StoreResult<TaskOwnership> {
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
    pub(super) task: WorkId,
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
        let rows = statement.query_map([machine.as_str()], |row| row.get::<_, WorkId>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let ids = ids_json(candidates.iter().map(WorkId::as_str));
    let (_, mut ownerships) = ownerships_in(conn, &ids)?;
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

pub(super) fn owned_in(conn: &Connection, task: &WorkId) -> StoreResult<bool> {
    Ok(reading_in(conn, task)?.owner.is_some())
}

/// Whether this Machine holds the Task by a claim nobody has claimed after.
fn claimed_here_in(conn: &Connection, task: &WorkId) -> StoreResult<bool> {
    let local = local_machine_in(conn)?;
    Ok(read_log(&log_in(conn, task)?, &local).claimed_here(&local))
}

impl Reading {
    /// Only execution routing accepts a destination delegated by the selected hub.
    /// Ask for Git identity only if it can change the result.
    pub fn claimed_machine(
        &self,
        hub: Option<&MachineId>,
        knows: impl Fn(&MachineId) -> bool,
        person_id: Option<&str>,
        matches_key: impl FnOnce(&str) -> bool,
    ) -> Option<&MachineId> {
        let holder = self.owner.as_ref()?;
        let machine = holder.machine.id.as_ref()?;
        let delegated = hub.is_some() && self.writer.as_ref() == hub;
        ((delegated || knows(machine)) && holds(person_id, matches_key, holder, knows))
            .then_some(machine)
    }

    fn route(
        &self,
        local: &MachineId,
        me: &OwnershipFacts,
        hub: Option<&MachineId>,
    ) -> (MachineId, bool) {
        match self.claimed_machine(
            hub,
            |machine| me.knows_machine(local, machine),
            me.person.id.as_deref(),
            |key| me.person.key.as_deref() == Some(key),
        ) {
            Some(machine) => (machine.clone(), true),
            None => (me.owning_machine.clone(), false),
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
        task: &WorkId,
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
    task: &WorkId,
    me: &OwnershipFacts,
) -> StoreResult<()> {
    reading_in(conn, task)?.check_execution(conn, task, me)
}

fn task_label(conn: &Connection, task: &WorkId) -> StoreResult<String> {
    Ok(super::children::short_task_id(conn, task)?.unwrap_or_else(|| task.to_string()))
}

fn require_mine_in(
    conn: &Connection,
    task: &WorkId,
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
fn holds(
    person_id: Option<&str>,
    matches_key: impl FnOnce(&str) -> bool,
    holder: &TaskOwner,
    is_mine: impl Fn(&MachineId) -> bool,
) -> bool {
    if holder.person_id.is_some() && holder.person_id.as_deref() == person_id {
        return true;
    }
    if let Some(key) = &holder.person_key {
        return matches_key(key);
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
        holds(
            self.person.id.as_deref(),
            |key| self.person.key.as_deref() == Some(key),
            holder,
            |machine| self.machines.contains(machine),
        )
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
        holds(
            self.person.id.as_deref(),
            |key| self.person.key.as_deref() == Some(key),
            holder,
            |machine| self.knows_machine(local, machine),
        )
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
    pub fn matches_task_in(&self, conn: &Connection, task: &WorkId) -> StoreResult<bool> {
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
    task: &WorkId,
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
    task: &WorkId,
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
    task: &WorkId,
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
    task: &WorkId,
    target: &MachineId,
    me: &OwnershipFacts,
) -> StoreResult<TaskOwnershipEntry> {
    let person = match my_claim_in(conn, task, me)? {
        Some((local, holder)) => {
            if holder.machine.id.as_ref() == Some(target) {
                return Err(StoreError::InvalidData(if *target == local {
                    format!("Task {task} is already on this Machine")
                } else {
                    format!(
                        "Task {task} is already on Machine {}",
                        holder.machine.name()
                    )
                }));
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
    task: &WorkId,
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

/// The marked text an entry travels in; `parse_marker` reads it.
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
    task: &WorkId,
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
    // Unstamped tracker entries sort by time, then insertion order. A
    // peer's faster clock must not put its earlier claim after this one.
    let mut at = crate::rows::now_unix();
    let (order, seen) = if planning_connected {
        let latest: Option<i64> = conn.query_row(
            "SELECT MAX(at) FROM task_ownership WHERE task_id=?1",
            [task.as_str()],
            |row| row.get(0),
        )?;
        at = at.max(latest.unwrap_or(at));
        (None, None)
    } else {
        let seen = standing(&log_in(conn, task)?)
            .entries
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
        at,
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

fn start_claimed_task(conn: &Connection, task: &WorkId) -> StoreResult<()> {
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
pub(super) fn claim_in(conn: &Connection, task: &WorkId, me: &OwnershipFacts) -> StoreResult<()> {
    let (local, reading) = require_writer_in(conn, task, me)?;
    reading.check_execution(conn, task, me)?;
    claim_if_needed(conn, task, me, &local, &reading)?;
    Ok(())
}

fn claim_if_needed(
    conn: &Connection,
    task: &WorkId,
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
fn next_order_in(conn: &Connection, task: &WorkId) -> StoreResult<i64> {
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
    task: &WorkId,
    body: &str,
    ordered_at: Option<i64>,
    machine_names: &HashMap<MachineId, String>,
) -> StoreResult<()> {
    if let Some(entry) = parse_marker(body) {
        ingest_entries_in(conn, task, [&entry], ordered_at, machine_names)?;
    }
    Ok(())
}

fn ingest_entries_in<'a>(
    conn: &Connection,
    task: &WorkId,
    entries: impl IntoIterator<Item = &'a TaskOwnershipEntry>,
    ordered_at: Option<i64>,
    machine_names: &HashMap<MachineId, String>,
) -> StoreResult<()> {
    let held = claimed_here_in(conn, task)?;
    let mut last_claim = None;
    for entry in entries {
        if insert_entry_row_in(conn, task, entry, ordered_at)? && entry.kind == OwnershipKind::Claim
        {
            last_claim = Some(entry);
        }
    }
    // Intermediate claims (including a failed transfer) are history.
    if let Some(claim) = last_claim {
        notify_superseded_in(conn, task, claim, held, machine_names)?;
    }
    Ok(())
}

pub fn parse_marker(body: &str) -> Option<TaskOwnershipEntry> {
    let (_, rest) = body.split_once(MARKER)?;
    let (entry, _) = rest.split_once("-->")?;
    serde_json::from_str(entry.trim()).ok()
}

fn insert_entry_row_in(
    conn: &Connection,
    task: &WorkId,
    entry: &TaskOwnershipEntry,
    ordered_at: Option<i64>,
) -> StoreResult<bool> {
    if entry.machine_id.is_none() || entry.order.is_none() != entry.seen.is_none() {
        return Ok(false);
    }
    let ordered_at = entry.order.or(ordered_at);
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
    task: &WorkId,
    entry: &TaskOwnershipEntry,
    held: bool,
    machine_names: &HashMap<MachineId, String>,
) -> StoreResult<()> {
    let rows = log_in(conn, task)?;
    let log = standing(&rows);
    let local = local_machine_in(conn)?;
    let reading = read_standing(&log.entries, &local);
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
            // A marker-only move may stand again as the rest of the plan arrives.
            let latest = rows.iter().rev().find(|row| {
                row.kind == OwnershipKind::Claim && row.machine_id.as_ref() == Some(&local)
            });
            if matches!(
                latest.and_then(|row| log.rejection(&row.id)),
                Some(ClaimRejection::MissingAncestry { .. })
            ) {
                return Ok(());
            }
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
        crate::steer::SteerMessage::unkeyed(&text, crate::steer::SteerDeliveryMode::Immediate),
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
    tasks: &[WorkId],
    planning_connected: bool,
    tracker: Option<TrackerKind>,
) -> StoreResult<()> {
    if tasks.is_empty() {
        return Ok(());
    }
    let local = local_machine_in(conn)?;
    let person = local_person_in(conn)?;
    let ids = ids_json(tasks.iter().map(WorkId::as_str));
    for (task, log) in logs_in(conn, &ids)? {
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
        if tracker != Some(TrackerKind::Linear) {
            continue;
        }
        if let Some(viewer) =
            linear_viewer(holder.person_id.as_deref()).or_else(|| linear_viewer(person.as_deref()))
        {
            assign_task_owner_in(conn, &task, Some(viewer))?;
        }
    }
    Ok(())
}

/// Repository evidence for the complete held set, acquired without configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldPlanningScope {
    pub machine: MachineId,
    pub repositories: HashMap<WorkId, (RepositoryId, String)>,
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
            [ids_json(held.iter().map(|held| held.task.as_str()))],
            |row| Ok((row.get::<_, WorkId>(0)?, (row.get(1)?, row.get(2)?))),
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
    planning: &HashMap<WorkId, bool>,
) -> StoreResult<Option<Vec<WorkId>>> {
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

pub(super) fn ingest_task_entries_in(
    conn: &Connection,
    task: &WorkId,
    entries: &[TaskOwnershipEntry],
    me: &OwnershipFacts,
) -> StoreResult<()> {
    let mut names = me.declared_machines.clone();
    names.insert(
        me.scope.placement.local_machine.clone(),
        me.local_label.clone(),
    );
    let entries = entries.iter().filter(|entry| entry.task_id == *task);
    ingest_entries_in(conn, task, entries, None, &names)
}

pub(super) fn require_arrival_owner_in(
    conn: &Connection,
    task: &WorkId,
    claim: Option<&TaskOwnershipEntry>,
    me: &OwnershipFacts,
) -> StoreResult<()> {
    let log = log_in(conn, task)?;
    let standing = standing(&log);
    let tip = standing.entries.last().copied();
    let local_claim = |entry: &&TaskOwnershipEntry| {
        entry.task_id == *task
            && entry.kind == OwnershipKind::Claim
            && entry.machine_id.as_ref() == Some(&me.scope.placement.local_machine)
    };
    let claim = claim.filter(local_claim);
    if let (Some(sent), Some(current)) = (claim, tip.filter(local_claim)) {
        if sent.id == current.id {
            return require_mine_in(conn, task, me, &current.owner());
        }
    }
    let holder = tip.and_then(holder_after).map(|mut owner| {
        if owner.machine.id.as_ref() == Some(&me.scope.placement.local_machine) {
            owner.machine.label = Some(me.local_label.clone());
        } else {
            label_owner(&mut owner, &me.declared_machines);
        }
        Box::new(owner)
    });
    Err(StoreError::MoveRefused {
        task: task.clone(),
        holder,
        why: claim.and_then(|sent| standing.rejection(&sent.id)).cloned(),
    })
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

    pub fn assert_linear_assignee(&self, task: &WorkId) -> StoreResult<()> {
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

    pub fn saved_task_ownership(&self, task: &WorkId) -> StoreResult<(MachineId, TaskOwnership)> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        Ok((local_machine_in(&snapshot)?, ownership_in(&snapshot, task)?))
    }

    pub fn task_owned(&self, task: &WorkId) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        owned_in(&snapshot, task)
    }

    /// Whether this Machine holds an open claim that Linear should show.
    pub fn task_claimed_here(&self, task: &WorkId) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        claimed_here_in(&snapshot, task)
    }

    pub fn check_execution_ownership(&self, task: &WorkId, me: &OwnershipFacts) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        check_execution_in(&snapshot, task, me)
    }

    pub fn claim_task_prepared(
        &self,
        task: &WorkId,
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
        task: &WorkId,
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
        task: &WorkId,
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
        task: &WorkId,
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

    /// Take in a moved Task’s ownership history before planning delivers it.
    pub fn ingest_ownership_log_prepared(
        &self,
        task: &WorkId,
        entries: &[TaskOwnershipEntry],
        me: &OwnershipFacts,
    ) -> StoreResult<Option<()>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !me.matches_task_in(&tx, task)? {
            return Ok(None);
        }
        ingest_task_entries_in(&tx, task, entries, me)?;
        tx.commit()?;
        Ok(Some(()))
    }

    /// Fence existing watches before pushing. The release transaction also
    /// fences any watch registered while the checkout was being removed.
    pub fn stop_task_landings(&self, task: &WorkId) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        stop_landings_in(&conn, task)
    }

    pub fn check_unassign(&self, task: &WorkId, me: &OwnershipFacts) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        my_claim_in(&snapshot, task, me)?;
        super::task_pause::require_settled_in(&snapshot, task)
    }

    /// Release local execution even for a claim ended on an older build.
    pub fn unassign_task_prepared(
        &self,
        task: &WorkId,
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
}

fn stop_landings_in(tx: &Connection, task: &WorkId) -> StoreResult<()> {
    tx.execute(
        "UPDATE pr_landings SET superseded_at=unixepoch(),generation=generation+1
         WHERE workspace_id IN (SELECT id FROM workspaces WHERE work_id=?1 AND ended_at IS NULL)
           AND superseded_at IS NULL AND state IN ('watching','repairing','blocked')",
        [task.as_str()],
    )?;
    Ok(())
}

fn release_execution_in(tx: &Connection, task: &WorkId) -> StoreResult<()> {
    let id = [task.as_str()];
    // An attempt may have exited before recording its final step.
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
    task: &WorkId,
    assignee: Option<&str>,
) -> StoreResult<()> {
    // Unassign can clear a closed Task. Only open Tasks restore an assignee.
    let change: bool = conn
        .prepare_cached(
            "SELECT planning_assignee IS NOT ?2 AND
                (?2 IS NULL OR (planning_state IS NOT 'completed'
                 AND abandoned_at IS NULL AND planning_deleted_at IS NULL))
             FROM tasks WHERE id=?1",
        )?
        .query_row(params![task.as_str(), assignee], |row| row.get(0))?;
    if change {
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
        MachineId, MachineRef, OwnershipEntryId, OwnershipKind, TaskOwner, TaskOwnershipEntry,
    };
    use loopflow_model::id::WorkId;

    #[test]
    fn unstamped_move_follows_a_claim_from_a_faster_clock() {
        let (_home, store, task) = store_with_unowned_task();
        let me = crate::test_fixture::ownership(&store, store.task_scope(&task).unwrap());
        let here = store.saved_local_machine().unwrap().id;
        let peer = MachineId::new();
        let mut first = row(OwnershipKind::Claim, "Jack", &here, &peer);
        first.task_id = task.clone();
        first.at = crate::rows::now_unix() + 600;
        let conn = store.conn.lock().unwrap();
        super::insert_entry_row_in(&conn, &task, &first, None).unwrap();
        let moved =
            super::append_in(&conn, &task, OwnershipKind::Claim, me.person, &peer, true).unwrap();
        assert_eq!(log_in(&conn, &task).unwrap(), [first, moved]);
    }

    fn row(
        kind: OwnershipKind,
        person: &str,
        machine: &MachineId,
        writer: &MachineId,
    ) -> TaskOwnershipEntry {
        TaskOwnershipEntry {
            id: OwnershipEntryId::new(),
            task_id: WorkId::new(),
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

    #[test]
    fn descendants_inherit_a_loss_or_the_first_missing_entry() {
        use crate::ClaimRejection::{Lost, MissingAncestry};
        let peer = MachineId::new();
        let claim = || row(OwnershipKind::Claim, "Ada", &peer, &peer);
        let mut first = claim();
        first.seen = Some(first.id.clone());
        let mut second = claim();
        second.seen = Some(first.id.clone());
        let mut root = claim();
        root.seen = Some(root.id.clone());
        let mut sibling = claim();
        sibling.seen = Some(first.id.clone());
        let mut child = claim();
        child.seen = Some(sibling.id.clone());
        let mut release = row(OwnershipKind::Unassign, "Ada", &peer, &peer);
        release.seen = Some(second.id.clone());
        let mut moved = claim();
        moved.seen = Some(release.id.clone());
        let mut next = claim();
        next.seen = Some(moved.id.clone());
        let tracker = claim();
        let rows = [first, second, root, sibling, child, moved, next, tracker];
        let log = super::standing(&rows);
        assert_eq!(log.entries, [&rows[0], &rows[1], &rows[7]]);
        for entry in &rows[2..5] {
            assert_eq!(log.rejection(&entry.id), Some(&Lost));
        }
        for entry in &rows[5..7] {
            assert_eq!(
                log.rejection(&entry.id),
                Some(&MissingAncestry {
                    missing: release.id.clone()
                })
            );
        }
        assert_eq!(super::standing(&rows[5..7]).entries.len(), 2);
        let mut complete = rows.to_vec();
        complete.insert(5, release);
        assert_eq!(
            super::standing(&complete).entries[2..],
            complete[5..].iter().collect::<Vec<_>>()
        );
    }

    #[test]
    fn partial_history_does_not_interrupt_a_move_but_loss_and_take_back_do() {
        for scenario in ["partial", "race", "take-back"] {
            let (_home, store, task) = store_with_unowned_task();
            let local = store.saved_local_machine().unwrap().id;
            let peer = MachineId::new();
            let mut moved = row(OwnershipKind::Claim, "Ada", &local, &peer);
            moved.task_id = task.clone();
            moved.order = Some(3);
            let mut first = row(OwnershipKind::Claim, "Ada", &peer, &peer);
            first.task_id = task.clone();
            first.order = Some(1);
            first.seen = Some(first.id.clone());
            let mut back = first.clone();
            back.id = OwnershipEntryId::new();
            back.order = Some(2);
            moved.seen = Some(back.id.clone());
            match scenario {
                "race" => moved.seen = Some(moved.id.clone()),
                "take-back" => {
                    first.order = Some(4);
                    first.seen = Some(moved.id.clone());
                }
                _ => {}
            }
            let ingest = |entry: &TaskOwnershipEntry| {
                let me = crate::test_fixture::ownership(&store, store.task_scope(&task).unwrap());
                store
                    .ingest_ownership_log_prepared(&task, std::slice::from_ref(entry), &me)
                    .unwrap()
                    .unwrap();
            };
            ingest(&moved);
            assert!(store.task_claimed_here(&task).unwrap());
            ingest(&first);
            assert!(!store.task_claimed_here(&task).unwrap());
            if scenario == "partial" {
                ingest(&back);
                assert!(store.task_claimed_here(&task).unwrap());
                assert_eq!(store.latest_interrupt_id(&task).unwrap(), 0);
                assert!(store.pending_task_steers(&task).unwrap().is_empty());
            } else {
                assert!(store.latest_interrupt_id(&task).unwrap() > 0);
                assert_eq!(store.pending_task_steers(&task).unwrap().len(), 1);
            }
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
