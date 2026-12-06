//! Work records exchanged by the hub. The released schema still names the
//! Work table `tasks` and keeps tracker delivery on its existing outbox.
use std::collections::{BTreeMap, HashMap};

use loopflow_model::durable::{RepositoryId, TaskId};
use loopflow_model::id::{WaveId, WorkId, WorkSelector};
use loopflow_model::plan::{LinkBinding, PlanField, WorkValue};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use super::planning_write::{self, WriteOrigin};
use super::SqliteStore;
use crate::work::edit::WorkEdit;
use crate::{StoreError, StoreResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkSettings {
    pub id: WorkId,
    pub short_name: Option<String>,
    pub values: BTreeMap<String, Value>,
    pub cleared: Vec<String>,
    pub local: BTreeMap<String, Value>,
    pub legacy_imported: bool,
}

#[derive(Debug)]
pub struct LocalWorkSetting {
    pub owner: WorkId,
    pub key: String,
    pub value_json: String,
}

#[derive(Debug)]
pub struct LegacyWaveImport {
    pub path: String,
    pub id: WaveId,
    pub description: Option<String>,
    pub settings: BTreeMap<String, Value>,
    pub initiative: Option<String>,
}

pub(super) fn import_wave(
    conn: &Connection,
    repo: &str,
    legacy: &LegacyWaveImport,
) -> StoreResult<()> {
    let id = legacy.id.as_str();
    let repository: String = conn
        .prepare_cached("SELECT repository_id FROM tasks WHERE id=?1")?
        .query_row([id], |row| row.get(0))?;
    let imported = conn
        .prepare_cached("SELECT 1 FROM legacy_wave_imports WHERE work_id=?1")?
        .exists([id])?;
    let inserted = conn
        .prepare_cached(
            "INSERT OR IGNORE INTO legacy_wave_imports(repo_id,path,work_id) VALUES(?1,lower(?2),?3)",
        )?
        .execute(params![repository, legacy.path, id])?;
    if imported || inserted == 0 {
        return Ok(());
    }
    let mut fields = Vec::new();
    if let Some(description) = &legacy.description {
        fields.push(PlanField::Description(Some(description.clone())));
    }
    apply_work(conn, repo, id, &fields, WriteOrigin::Local)?;
    let existing = settings_in(conn, id)?;
    for (key, value) in flatten_settings(&legacy.settings) {
        if loopflow_model::plan::host_local_setting(&key) {
            conn.prepare_cached(
                "INSERT OR IGNORE INTO local_work_settings(work_id,key,value_json) VALUES(?1,?2,?3)",
            )?.execute(params![id, key, serde_json::to_string(&value)?])?;
        } else if !existing.contains_key(&key) {
            save_setting(conn, id, &key, Some(&value), WriteOrigin::Local)?;
        }
    }
    if let Some(initiative) = &legacy.initiative {
        let exists = conn.prepare_cached(
            "SELECT 1 FROM work_links WHERE work_id=?1
             AND domain='tracker' AND provider='linear' AND external_kind='initiative'
             UNION ALL
             SELECT 1 FROM work_links WHERE repo_id=(SELECT repository_id FROM tasks WHERE id=?1)
               AND domain='tracker' AND provider='linear' AND external_id=?2 AND unlinked_at IS NULL",
        )?.exists(params![id, initiative])?;
        if !exists {
            let binding = PlanField::Binding(LinkBinding {
                domain: "tracker".into(),
                provider: "linear".into(),
                external_kind: "initiative".into(),
                external_id: initiative.clone(),
            });
            validate(&binding)?;
            apply_link(
                conn,
                repo,
                &format!("link_{id}_initiative"),
                &[
                    PlanField::LinkOwner(WorkId::parse(id).map_err(invalid)?),
                    binding,
                ],
                WriteOrigin::Local,
            )?;
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct WorkBrief {
    pub id: WorkId,
    pub path: String,
    pub description: Option<String>,
    pub legacy_imported: bool,
}

fn named_lineage() -> String {
    format!(
        "{}, named_lineage AS (
        SELECT l.id,l.depth,l.repository,t.short_name,t.issue_description,
               group_concat(t.short_name,'/') OVER (ORDER BY l.depth DESC) AS path
        FROM lineage l CROSS JOIN tasks t ON t.id=l.id
    )",
        crate::work::ancestry::lineage("?1")
    )
}

const LEGACY_IMPORTED: &str = "EXISTS(SELECT 1 FROM legacy_wave_imports i WHERE i.work_id=l.id)
    OR EXISTS(SELECT 1 FROM legacy_wave_imports i WHERE i.repo_id=l.repository AND i.path=lower(l.path))";

pub(super) fn settings_in(conn: &Connection, id: &str) -> StoreResult<BTreeMap<String, Value>> {
    let mut query =
        conn.prepare_cached("SELECT key,value_json FROM work_settings WHERE work_id=?1")?;
    let mut rows = query.query([id])?;
    let mut settings = BTreeMap::new();
    while let Some(row) = rows.next()? {
        settings.insert(
            row.get(0)?,
            serde_json::from_str(&row.get::<_, String>(1)?)?,
        );
    }
    Ok(settings)
}

macro_rules! field {
    ($values:expr, $variant:ident) => {
        $values.iter().find_map(|field| match field {
            PlanField::$variant(value) => Some(value),
            _ => None,
        })
    };
}

pub(super) fn insert_leaf(at: &mut Value, key: &str, value: Value) {
    let Some((head, tail)) = key.split_once('.') else {
        if !at.is_object() {
            *at = Value::Object(Default::default());
        }
        at.as_object_mut()
            .expect("object initialized")
            .insert(key.into(), value);
        return;
    };
    if !at.is_object() {
        *at = Value::Object(Default::default());
    }
    let child = at
        .as_object_mut()
        .expect("object initialized")
        .entry(head)
        .or_insert(Value::Null);
    insert_leaf(child, tail, value);
}

fn insert_declaration(document: &mut BTreeMap<String, Value>, key: &str, value: Value) {
    // A tombstone is not a null declaration. It falls through to other layers.
    if !value.is_null() {
        if let Some((head, rest)) = key.split_once('.') {
            insert_leaf(document.entry(head.into()).or_default(), rest, value);
        } else {
            document.insert(key.into(), value);
        }
    }
}

fn flatten_settings(document: &BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    fn collect(leaves: &mut BTreeMap<String, Value>, key: String, value: &Value) {
        match value {
            Value::Object(children) => {
                for (child, value) in children {
                    collect(leaves, format!("{key}.{child}"), value);
                }
            }
            _ => {
                leaves.insert(key, value.clone());
            }
        }
    }
    let mut leaves = BTreeMap::new();
    for (key, value) in document {
        collect(&mut leaves, key.clone(), value);
    }
    leaves
}

pub(super) fn setting_target(id: &str) -> StoreResult<(WorkId, &str)> {
    let (owner, key) = id
        .split_once(':')
        .ok_or_else(|| invalid("missing Work setting key"))?;
    Ok((WorkId::parse(owner).map_err(invalid)?, key))
}

fn validate_setting_key(key: &str) -> StoreResult<()> {
    if key.split('.').any(str::is_empty) || key.chars().any(char::is_control) {
        return Err(invalid("invalid Work setting key"));
    }
    if loopflow_model::plan::host_local_setting(key) {
        return Err(invalid(format!(
            "{key} is Machine-local; use lf config set --global"
        )));
    }
    Ok(())
}

fn save_setting(
    conn: &Connection,
    owner: &str,
    key: &str,
    value: Option<&Value>,
    origin: WriteOrigin,
) -> StoreResult<()> {
    validate_setting_key(key)?;
    if value.is_some_and(Value::is_object) {
        return Err(invalid("a Work setting must be a leaf, not an object"));
    }
    let value = value.filter(|value| !value.is_null());
    let changed = conn
        .prepare_cached(
            "INSERT INTO work_settings(work_id,key,value_json,updated_at,cleared_at)
         VALUES(?1,?2,?3,unixepoch(),CASE WHEN ?3='null' THEN unixepoch() END)
         ON CONFLICT(work_id,key) DO UPDATE SET value_json=excluded.value_json,
             cleared_at=excluded.cleared_at,updated_at=excluded.updated_at
         WHERE work_settings.value_json IS NOT excluded.value_json",
        )?
        .execute(params![owner, key, serde_json::to_string(&value)?])?;
    if changed != 0 {
        super::plan_carriers::record_change(
            conn,
            "work_settings",
            &format!("{owner}:{key}"),
            &["value"],
            origin,
            false,
        )?;
    }
    Ok(())
}

pub(super) fn apply_setting(
    conn: &Connection,
    repo: &str,
    id: &str,
    fields: &[PlanField],
    origin: WriteOrigin,
) -> StoreResult<()> {
    let (owner, key) = setting_target(id)?;
    validate_setting_key(key)?;
    if super::plan_carriers::owner_repo(conn, "tasks", owner.as_str())?.as_deref() != Some(repo) {
        return Err(StoreError::InvalidAuthority(
            "Work setting owner is not in this channel".into(),
        ));
    }
    if field!(fields, SettingOwner).is_some_and(|declared| declared != &owner) {
        return Err(invalid("Work setting owner does not match its ID"));
    }
    if let Some(value) = field!(fields, SettingValue) {
        save_setting(conn, owner.as_str(), key, value.as_ref(), origin)?;
    }
    Ok(())
}

fn settings_schema_present(conn: &Connection) -> StoreResult<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM sqlite_schema WHERE name='local_work_settings'")?
        .exists([])?)
}

fn settings_lineages(
    conn: &Connection,
    requests: &[&TaskId],
) -> StoreResult<HashMap<TaskId, Vec<WorkSettings>>> {
    let mut query = conn.prepare_cached(&format!(
        "WITH RECURSIVE lineage(root,id,parent,repository,depth) AS (
            SELECT t.id,t.id,t.parent_task_id,t.repository_id,0
            FROM json_each(?1) r CROSS JOIN tasks t ON t.id=r.value
            UNION ALL
            SELECT l.root,t.id,t.parent_task_id,t.repository_id,l.depth+1
            FROM lineage l CROSS JOIN tasks t ON t.id=l.parent WHERE l.depth<64
         ), named_lineage AS (
            SELECT l.root,l.id,l.depth,l.repository,t.short_name,
                   group_concat(CASE WHEN l.repository IS NOT NULL THEN t.short_name END,'/')
                       OVER (PARTITION BY l.root ORDER BY l.depth DESC) AS path
            FROM lineage l CROSS JOIN tasks t ON t.id=l.id
         )
         SELECT l.root,l.id,l.short_name,s.key,s.value_json,s.cleared_at,{LEGACY_IMPORTED},
                l.depth,0 AS machine_local
         FROM named_lineage l LEFT JOIN work_settings s ON s.work_id=l.id
         UNION ALL
         SELECT l.root,l.id,l.short_name,s.key,s.value_json,NULL,{LEGACY_IMPORTED},
                l.depth,1
         FROM named_lineage l CROSS JOIN local_work_settings s ON s.work_id=l.id
         ORDER BY 1,8 DESC,9,4"
    ))?;
    let mut rows = query.query([serde_json::to_string(requests)?])?;
    let mut chains = HashMap::<TaskId, Vec<WorkSettings>>::new();
    while let Some(row) = rows.next()? {
        let chain = chains
            .entry(TaskId::from_raw(row.get::<_, String>(0)?))
            .or_default();
        let id: WorkId = row.get(1)?;
        if chain.last().is_none_or(|item| item.id != id) {
            chain.push(WorkSettings {
                id,
                short_name: row.get(2)?,
                values: BTreeMap::new(),
                cleared: Vec::new(),
                local: BTreeMap::new(),
                legacy_imported: row.get(6)?,
            });
        }
        if let Some(key) = row.get::<_, Option<String>>(3)? {
            let owner = chain.last_mut().expect("the declaration has an owner");
            if row.get::<_, bool>(8)? {
                owner
                    .local
                    .insert(key, serde_json::from_str(&row.get::<_, String>(4)?)?);
            } else if row.get::<_, Option<i64>>(5)?.is_some() {
                owner.cleared.push(key);
            } else {
                insert_declaration(
                    &mut owner.values,
                    &key,
                    serde_json::from_str(&row.get::<_, String>(4)?)?,
                );
            }
        }
    }
    Ok(chains)
}

impl SqliteStore {
    /// Stored declarations from My Work to the selected Work, in one snapshot.
    pub fn work_settings_lineage(
        &self,
        repo: &str,
        address: Option<&str>,
    ) -> StoreResult<Vec<WorkSettings>> {
        use crate::work::ancestry::select_in;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        // Read-only config also runs before the Machine has upgraded its store.
        if !settings_schema_present(&tx)? {
            return Ok(Vec::new());
        }
        let Some(root) = super::repositories::repository_id_in(&tx, repo)? else {
            return Ok(Vec::new());
        };
        let id = match address {
            Some(address) => match select_in(&tx, &root, &WorkSelector::parse(address))? {
                Some(id) => id,
                None => return Ok(Vec::new()),
            },
            None => WorkId::parse(root.as_str()).map_err(invalid)?,
        };
        let id = TaskId::from_raw(id.to_string());
        Ok(settings_lineages(&tx, &[&id])?
            .remove(&id)
            .unwrap_or_default())
    }

    pub fn personal_settings(&self) -> StoreResult<Option<WorkSettings>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        if !settings_schema_present(&conn)? {
            return Ok(None);
        }
        let root = TaskId::from_raw(WorkId::personal_root().to_string());
        Ok(settings_lineages(&conn, &[&root])?
            .remove(&root)
            .and_then(|mut chain| chain.pop()))
    }

    /// Resolve settings for already identified Work in one planning read.
    pub fn work_settings_for(
        &self,
        requests: &[&TaskId],
    ) -> StoreResult<HashMap<TaskId, Vec<WorkSettings>>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        settings_lineages(&conn, requests)
    }

    /// The staging table contains only unreconciled values from released Work.
    pub fn pending_local_settings(
        &self,
        repo: &RepositoryId,
    ) -> StoreResult<Vec<LocalWorkSetting>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT s.work_id,s.key,s.value_json FROM local_work_settings s
             CROSS JOIN tasks t ON t.id=s.work_id WHERE t.repository_id=?1 ORDER BY s.work_id,s.key"
        )?;
        let mut rows = query.query([repo.as_str()])?;
        let mut pending = Vec::new();
        while let Some(row) = rows.next()? {
            pending.push(LocalWorkSetting {
                owner: row.get(0)?,
                key: row.get(1)?,
                value_json: row.get(2)?,
            });
        }
        Ok(pending)
    }

    /// Retire only the values actually considered by a successful file edit.
    pub fn finish_local_settings_export(&self, exported: &[LocalWorkSetting]) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        {
            let mut delete = tx.prepare_cached(
                "DELETE FROM local_work_settings WHERE work_id=?1 AND key=?2 AND value_json=?3",
            )?;
            for setting in exported {
                delete.execute(params![setting.owner, setting.key, setting.value_json])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// A stored brief takes precedence over an older checkout's GOAL.md.
    pub fn work_brief(&self, work: &WorkId, path: &str) -> StoreResult<(Option<String>, bool)> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT NULLIF(t.issue_description,''),
                    EXISTS(SELECT 1 FROM legacy_wave_imports i WHERE i.work_id=t.id)
                    OR EXISTS(SELECT 1 FROM legacy_wave_imports i WHERE i.repo_id=t.repository_id AND i.path=lower(?2))
             FROM tasks t WHERE t.id=?1",
        )?;
        Ok(query
            .query_row(params![work, path], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?
            .unwrap_or_default())
    }

    /// The saved briefs of a named Work and its named ancestors, root first.
    pub fn work_briefs(&self, repo: &str, address: &str) -> StoreResult<Vec<WorkBrief>> {
        use crate::work::ancestry::select_in;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        if !tx
            .prepare_cached("SELECT 1 FROM sqlite_schema WHERE name='legacy_wave_imports'")?
            .exists([])?
        {
            return Ok(Vec::new());
        }
        let Some(root) = super::repositories::repository_id_in(&tx, repo)? else {
            return Ok(Vec::new());
        };
        let Some(id) = select_in(&tx, &root, &WorkSelector::parse(address))? else {
            return Ok(Vec::new());
        };
        let mut query = tx.prepare_cached(&format!(
            "{} SELECT l.id,l.path,NULLIF(l.issue_description,''),{LEGACY_IMPORTED}
             FROM named_lineage l WHERE l.short_name IS NOT NULL ORDER BY l.depth DESC",
            named_lineage(),
        ))?;
        let briefs = query
            .query_map([id], |row| {
                Ok(WorkBrief {
                    id: row.get(0)?,
                    path: row.get(1)?,
                    description: row.get(2)?,
                    legacy_imported: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(briefs)
    }

    /// Apply a document edit as leaf changes in the same transaction as the Hub queue.
    pub fn edit_work_settings<T>(
        &self,
        repo: &str,
        work: &WorkId,
        clear: Option<&str>,
        edit: impl FnOnce(&mut BTreeMap<String, Value>) -> StoreResult<T>,
    ) -> StoreResult<T> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if super::plan_carriers::owner_repo(&tx, "tasks", work.as_str())?.as_deref() != Some(repo) {
            return Err(StoreError::NotFound);
        }
        let before = settings_in(&tx, work.as_str())?;
        let mut document = BTreeMap::new();
        for (key, value) in &before {
            insert_declaration(&mut document, key, value.clone());
        }
        let result = edit(&mut document)?;
        let after = flatten_settings(&document);
        for (key, value) in &after {
            if before.get(key) != Some(value) {
                save_setting(&tx, work.as_str(), key, Some(value), WriteOrigin::Local)?;
            }
        }
        for (key, value) in &before {
            if !value.is_null() && !after.contains_key(key) {
                save_setting(&tx, work.as_str(), key, None, WriteOrigin::Local)?;
            }
        }
        if let Some(key) = clear.filter(|key| {
            // Unsetting an undeclared leaf is still an edit. For a map,
            // its existing leaves (if any) were cleared above.
            let prefix = format!("{key}.");
            !before.keys().any(|existing| existing.starts_with(&prefix))
        }) {
            save_setting(&tx, work.as_str(), key, None, WriteOrigin::Local)?;
        }
        tx.commit()?;
        Ok(result)
    }
}

pub(super) fn read(conn: &Connection, table: &str, id: &str) -> StoreResult<Vec<PlanField>> {
    use PlanField::*;
    match table {
        "tasks" => {
            let mut query = conn.prepare_cached(
                "SELECT parent_task_id,
                        short_name,issue_title,issue_description,planning_rank,
                        planning_assignee,planning_due_date,planning_deleted_at,planning_branch_name,
                        planning_state,COALESCE(abandoned_at,unixepoch(planning_completed_at)),
                        abandon_reason,superseded_by_id,planning_pull_request,remote_url
                 FROM tasks WHERE id=?1",
            )?;
            let mut rows = query.query([id])?;
            let row = rows.next()?.ok_or(StoreError::NotFound)?;
            let mut fields = vec![
                Parent(row.get(0)?),
                ShortName(row.get(1)?),
                Title(row.get(2)?),
                Description(row.get(3)?),
                Rank(row.get(4)?),
                Assignee(row.get(5)?),
                DueDate(row.get(6)?),
                DeletedAt(row.get(7)?),
                Branch(row.get(8)?),
                Status(row.get(9)?),
                EndedAt(row.get(10)?),
                EndReason(row.get(11)?),
                SupersededBy(row.get(12)?),
                RemoteUrl(row.get(14)?),
            ];
            if let Some(pr) = row.get::<_, Option<String>>(13)? {
                fields.push(PullRequest(serde_json::from_str(&pr)?));
            }
            Ok(fields)
        }
        "work_settings" => {
            let (owner, key) = setting_target(id)?;
            validate_setting_key(key)?;
            let (value, cleared): (String, bool) = conn.prepare_cached(
                "SELECT value_json,cleared_at IS NOT NULL FROM work_settings WHERE work_id=?1 AND key=?2",
            )?.query_row(params![owner, key], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?.ok_or(StoreError::NotFound)?;
            let value = if cleared {
                None
            } else {
                Some(serde_json::from_str::<Value>(&value)?)
            };
            if value.as_ref().is_some_and(Value::is_object) {
                return Err(invalid("a Work setting must be a leaf, not an object"));
            }
            Ok(vec![SettingOwner(owner), SettingValue(value)])
        }
        super::usage_rollups::TABLE => Ok(vec![UsageRollup(super::usage_rollups::read(
            conn,
            &super::usage_rollups::RollupKey::parse(id)?,
        )?)]),
        "work_links" => {
            let mut query = conn.prepare_cached(
                "SELECT work_id,domain,provider,external_kind,external_id,external_identifier,
                        external_url,external_scope_id,config_json,unlinked_at
                 FROM work_links WHERE id=?1",
            )?;
            let mut rows = query.query([id])?;
            let row = rows.next()?.ok_or(StoreError::NotFound)?;
            Ok(vec![
                LinkOwner(row.get(0)?),
                Binding(LinkBinding {
                    domain: row.get(1)?,
                    provider: row.get(2)?,
                    external_kind: row.get(3)?,
                    external_id: row.get(4)?,
                }),
                ExternalIdentifier(row.get(5)?),
                ExternalUrl(row.get(6)?),
                ExternalScope(row.get(7)?),
                LinkConfig(
                    row.get::<_, Option<String>>(8)?
                        .map(|json| serde_json::from_str(&json))
                        .transpose()?,
                ),
                UnlinkedAt(row.get(9)?),
            ])
        }
        "work_memories" => Ok(conn
            .prepare_cached(
                "SELECT COALESCE(m.owner_id,r.id),m.body,m.source,m.created_at,m.retired_at
             FROM work_memories m LEFT JOIN repository_plans r ON r.repo=m.repo AND r.selected=1
             WHERE m.id=?1",
            )?
            .query_row([id], |row| {
                Ok(vec![
                    MemoryOwner(row.get(0)?),
                    MemoryText(row.get(1)?),
                    MemorySource(row.get(2)?),
                    MemoryCreatedAt(row.get(3)?),
                    MemoryRetiredAt(row.get(4)?),
                ])
            })
            .optional()?
            .ok_or(StoreError::NotFound)?),
        "task_comments" => {
            let mut query = conn.prepare_cached(
                "SELECT task_id,body,author,created_at FROM task_comments WHERE id=?1",
            )?;
            let mut rows = query.query([id])?;
            let row = rows.next()?.ok_or(StoreError::NotFound)?;
            Ok(vec![
                CommentTask(row.get(0)?),
                CommentContent(loopflow_model::plan::CommentContent {
                    body: row.get(1)?,
                    author: serde_json::from_str(&row.get::<_, String>(2)?)?,
                    created_at: row.get(3)?,
                }),
            ])
        }
        _ => unreachable!("plan tables are exhaustive"),
    }
}

pub(super) fn table(field: &PlanField) -> &'static str {
    use PlanField::*;
    match field {
        Parent(_) | ShortName(_) | Title(_) | Description(_) | Rank(_) | Assignee(_)
        | DueDate(_) | DeletedAt(_) | Branch(_) | Status(_) | EndedAt(_) | EndReason(_)
        | SupersededBy(_) | PullRequest(_) | RemoteUrl(_) => "tasks",
        SettingOwner(_) | SettingValue(_) => "work_settings",
        UsageRollup(_) => super::usage_rollups::TABLE,
        LinkOwner(_)
        | Binding(_)
        | ExternalIdentifier(_)
        | ExternalUrl(_)
        | ExternalScope(_)
        | LinkConfig(_)
        | UnlinkedAt(_) => "work_links",
        MemoryOwner(_) | MemoryText(_) | MemoryRetiredAt(_) | MemorySource(_)
        | MemoryCreatedAt(_) => "work_memories",
        CommentTask(_) | CommentContent(_) => "task_comments",
    }
}

pub(super) fn reference(field: &PlanField) -> Option<&WorkId> {
    match field {
        PlanField::Parent(id) | PlanField::SupersededBy(id) => id.as_ref(),
        PlanField::LinkOwner(id)
        | PlanField::SettingOwner(id)
        | PlanField::MemoryOwner(id)
        | PlanField::CommentTask(id) => Some(id),
        _ => None,
    }
}

pub(super) fn target(table: &str, id: &str) -> StoreResult<String> {
    match table {
        super::usage_rollups::TABLE => {
            super::usage_rollups::RollupKey::parse(id)?;
            Ok(id.into())
        }
        "tasks" => WorkId::parse(id).map(|id| id.to_string()).map_err(invalid),
        "work_settings" => {
            let (owner, key) = setting_target(id)?;
            validate_setting_key(key)?;
            Ok(format!("{owner}:{key}"))
        }
        "work_links"
            if id.starts_with("link_")
                && !id[5..].is_empty()
                && !id
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\')) =>
        {
            Ok(id.into())
        }
        "work_links" => Err(invalid("invalid Work link ID")),
        _ => crate::work::edit::canonical_target(table, id),
    }
}

fn invalid(error: impl ToString) -> StoreError {
    StoreError::InvalidData(error.to_string())
}

pub(super) fn validate(field: &PlanField) -> StoreResult<()> {
    match field {
        PlanField::ShortName(Some(name)) => crate::work::edit::validate_work_name(name)?,
        PlanField::Binding(binding) => {
            let allowed = match binding.domain.as_str() {
                "tracker" => matches!(
                    (binding.provider.as_str(), binding.external_kind.as_str()),
                    ("linear", "project" | "issue" | "initiative")
                        | ("asana", "project" | "task" | "portfolio")
                ),
                "docs" => {
                    matches!(binding.provider.as_str(), "notion" | "git")
                        && matches!(binding.external_kind.as_str(), "page" | "folder")
                }
                "chat" => {
                    matches!(binding.provider.as_str(), "discord" | "slack")
                        && matches!(binding.external_kind.as_str(), "channel" | "thread")
                }
                _ => false,
            };
            if !allowed
                || binding.external_id.trim().is_empty()
                || binding.external_id.chars().any(char::is_control)
            {
                return Err(invalid("invalid Work link binding"));
            }
        }
        PlanField::ExternalUrl(Some(url)) => {
            let authority = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .and_then(|url| url.split(['/', '?', '#']).next());
            if authority.is_none_or(|host| host.is_empty() || host.contains(['@', '\\']))
                || url.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(invalid("invalid Work link URL"));
            }
        }
        PlanField::RemoteUrl(Some(url)) => {
            let authority = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .or_else(|| url.strip_prefix("ssh://"))
                .and_then(|url| url.split_once('/').map(|(host, _)| host));
            let scp = url
                .strip_prefix("git@")
                .and_then(|url| url.split_once(':'))
                .is_some_and(|(host, path)| {
                    !host.is_empty()
                        && !host.contains(['/', '@'])
                        && !path.is_empty()
                        && !path.starts_with('/')
                });
            if (!authority.is_some_and(|host| {
                let host = host
                    .strip_prefix("git@")
                    .filter(|_| url.starts_with("ssh://"))
                    .unwrap_or(host);
                !host.is_empty() && !host.contains('@')
            }) && !scp)
                || url.contains(['\\', '?', '#'])
                || url.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(invalid(
                    "repository remote must be a network URL without credentials",
                ));
            }
        }
        PlanField::MemoryText(text) => {
            crate::work::edit::validate(&WorkValue::MemoryText(text.clone()))?
        }
        PlanField::PullRequest(pr) => {
            crate::work::edit::validate(&WorkValue::TaskPullRequest(pr.clone()))?
        }
        _ => {}
    }
    Ok(())
}

fn set_columns(
    conn: &Connection,
    table: &str,
    id: &str,
    columns: &BTreeMap<&str, Value>,
    revision: &str,
) -> StoreResult<()> {
    if columns.is_empty() {
        return Ok(());
    }
    let assignments = columns
        .keys()
        .map(|key| format!("{key}=json_extract(?2,'$.{key}')"))
        .collect::<Vec<_>>()
        .join(",");
    conn.prepare_cached(&format!(
        "UPDATE {table} SET {assignments}{revision} WHERE id=?1"
    ))?
    .execute(params![id, serde_json::to_string(columns)?])?;
    Ok(())
}

pub(super) fn save_work(
    conn: &Connection,
    repo: &str,
    id: &WorkId,
    fields: &[PlanField],
    tracker: Option<crate::planning_sync::TrackerKind>,
) -> StoreResult<()> {
    let before = match read(conn, "tasks", id.as_str()) {
        Ok(fields) => fields,
        Err(StoreError::NotFound) => Vec::new(),
        Err(error) => return Err(error),
    };
    let created = apply_work(conn, repo, id.as_str(), fields, WriteOrigin::Local)?;
    if repo != super::plan_carriers::PERSONAL_CHANNEL {
        queue_work_changes(conn, id.as_str(), fields, &before, created, tracker)?;
    }
    Ok(())
}

pub(super) fn apply_work(
    conn: &Connection,
    repo: &str,
    id: &str,
    fields: &[PlanField],
    origin: WriteOrigin,
) -> StoreResult<bool> {
    use PlanField::*;
    let before = match read(conn, "tasks", id) {
        Ok(fields) => fields,
        Err(StoreError::NotFound) => Vec::new(),
        Err(error) => return Err(error),
    };
    use super::plan_carriers::PERSONAL_CHANNEL;
    let repository = if repo == PERSONAL_CHANNEL {
        None
    } else {
        Some(super::repositories::repository_id_in(conn, repo)?.ok_or(StoreError::NotFound)?)
    };
    let repository_id = repository.as_ref().map(|id| id.as_str());
    let created = before.is_empty();
    if !created
        && !conn
            .prepare_cached("SELECT 1 FROM tasks WHERE id=?1 AND repository_id IS ?2")?
            .exists(params![id, repository_id])?
    {
        return Err(StoreError::InvalidAuthority(
            "Work belongs to another channel".into(),
        ));
    }
    let parent = field!(fields, Parent)
        .or_else(|| field!(before, Parent))
        .ok_or_else(|| invalid("missing Work parent"))?;
    let personal_root = WorkId::personal_root();
    if (id == personal_root.as_str()) != parent.is_none() {
        return Err(invalid("only My Work has no parent"));
    }
    let repo_root = Some(id) == repository_id;
    if !repo_root && id.starts_with("repo_") {
        return Err(invalid("a repository root belongs to its own channel"));
    }
    if !repo_root && field!(fields, RemoteUrl).is_some_and(Option::is_some) {
        return Err(invalid("only a repository can have a remote URL"));
    }
    let name = field!(fields, ShortName)
        .or_else(|| field!(before, ShortName))
        .and_then(Option::as_deref);
    if repository.is_none() && id != personal_root.as_str() && name.is_none() {
        return Err(invalid("an Org Area needs a name"));
    }
    let ended = field!(fields, EndedAt)
        .or_else(|| field!(before, EndedAt))
        .copied()
        .flatten();
    if origin == WriteOrigin::Local && ended.is_none() {
        if let (Some(parent), Some(name)) = (parent, name) {
            let existing: Option<WorkId> = conn.prepare_cached(
                "SELECT id FROM tasks WHERE parent_task_id=?1 AND lower(short_name)=lower(?2)
                 AND short_name IS NOT NULL AND abandoned_at IS NULL AND planning_completed_at IS NULL
                 AND id<>?3",
            )?.query_row(params![parent, name, id], |row| row.get(0)).optional()?;
            if let Some(existing) = existing {
                let label = super::work_tree::label(conn, &existing)?;
                return Err(invalid(format!("Work {label} already uses this name")));
            }
        }
    }
    let replaced = if origin == WriteOrigin::Hub && ended.is_none() {
        match (parent, name) {
            (Some(parent), Some(name)) => {
                super::wave_definitions::release_work_name(conn, parent.as_str(), name, id)?
            }
            _ => None,
        }
    } else {
        None
    };
    if created {
        let parent = parent
            .as_ref()
            .ok_or_else(|| invalid("missing Work parent"))?;
        let known: bool = conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND repository_id IS ?2)",
            )?
            .query_row(params![parent, repository_id], |row| row.get(0))?;
        if !known {
            return Err(StoreError::InvalidAuthority(
                "parent Work is not known to this Machine".into(),
            ));
        }
        let identifier = format!("lf-{}", id.trim_start_matches("task_").replace('-', ""));
        conn.prepare_cached(
            "INSERT INTO tasks(id,repository_id,parent_task_id,issue_identifier,created_at,updated_at)
             VALUES(?1,?2,?3,?4,unixepoch(),unixepoch())",
        )?.execute(params![id, repository_id, parent, identifier])?;
    }
    if let Some(parent) = parent.as_ref().filter(|_| {
        !created
            && field!(fields, Parent) != field!(before, Parent)
            && field!(fields, Parent).is_some()
    }) {
        if let Some(refusal) = planning_write::parent_refusal(conn, id, parent.as_str())? {
            return Err(StoreError::InvalidAuthority(refusal.into()));
        }
    }
    let mut columns = BTreeMap::new();
    let mut changed = Vec::new();
    for field in fields.iter().filter(|field| !before.contains(field)) {
        changed.push(field.field());
        let column = match field {
            Parent(_) => "parent_task_id",
            ShortName(_) => "short_name",
            Title(_) => "issue_title",
            Description(_) => "issue_description",
            Rank(_) => "planning_rank",
            Assignee(_) => "planning_assignee",
            DueDate(_) => "planning_due_date",
            DeletedAt(_) => "planning_deleted_at",
            Branch(_) => "planning_branch_name",
            Status(_) => "planning_state",
            EndReason(_) => "abandon_reason",
            SupersededBy(_) => "superseded_by_id",
            PullRequest(_) => "planning_pull_request",
            RemoteUrl(_) => "remote_url",
            EndedAt(_) => continue,
            _ => unreachable!("validated Work field"),
        };
        columns.insert(column, field.value()?);
    }
    if columns.contains_key("planning_state") || changed.contains(&"ended_at") {
        let completed = field!(fields, Status)
            .or_else(|| field!(before, Status))
            .and_then(Option::as_deref)
            == Some("completed");
        columns.insert("abandoned_at", ended.filter(|_| !completed).into());
        columns.insert(
            "planning_completed_at",
            conn.query_row(
                "SELECT strftime('%Y-%m-%dT%H:%M:%SZ',?1,'unixepoch')",
                [ended.filter(|_| completed)],
                |row| row.get::<_, Option<String>>(0),
            )?
            .into(),
        );
    }
    set_columns(
        conn,
        "tasks",
        id,
        &columns,
        ",planning_revision=planning_revision+1,updated_at=unixepoch()",
    )?;
    if repository.is_some() && (created || !changed.is_empty()) {
        project_for_work(conn, id, name, created, &changed)?;
    }
    if let Some(previous) = replaced {
        super::wave_definitions::supersede_work_in(conn, repo, &previous, id)?;
        super::plan_carriers::discard(conn, repo, "tasks", &previous)?;
    }
    if created || !changed.is_empty() {
        super::plan_carriers::record_change(conn, "tasks", id, &changed, origin, created)?;
        if let (Some(_), WriteOrigin::Spoke(Some(tracker))) = (&repository, origin) {
            queue_work_changes(conn, id, fields, &before, created, Some(tracker))?;
        }
    }
    Ok(created)
}

// The Task/Project readers and tracker adapters still use these columns
// while the Work board and tracker projection move to the tree.
fn project_for_work(
    conn: &Connection,
    id: &str,
    name: Option<&str>,
    created: bool,
    changed: &[&str],
) -> StoreResult<()> {
    // Renaming existing Work keeps the released mirrors it already had.
    if (name.is_some() || changed.contains(&"short_name"))
        && WaveId::parse(id).is_ok()
        && (created
            || conn
                .prepare_cached("SELECT 1 FROM waves WHERE id=?1")?
                .exists([id])?)
    {
        planning_write::save_released_wave(conn, id)?;
        conn.prepare_cached(
            "UPDATE projects SET
                 description=COALESCE(w.issue_description,''),project_summary=COALESCE(w.issue_title,''),
                 status=CASE WHEN w.planning_state IN ('backlog','planned','started','paused','completed','canceled')
                             THEN w.planning_state ELSE projects.status END,planning_rank=w.planning_rank
             FROM tasks w WHERE w.id=?1 AND wave_id=w.id
             AND (projects.description,projects.project_summary,projects.status,projects.planning_rank) IS NOT
                 (COALESCE(w.issue_description,''),COALESCE(w.issue_title,''),
                  CASE WHEN w.planning_state IN ('backlog','planned','started','paused','completed','canceled')
                       THEN w.planning_state ELSE projects.status END,w.planning_rank)",
        )?.execute([id])?;
    }
    if created || changed.contains(&"parent_id") {
        conn.prepare_cached(
            "UPDATE tasks AS w SET project_id=COALESCE(
                (SELECT p.id FROM projects p WHERE p.wave_id=parent.id
                 ORDER BY p.id='proj_' || replace(p.wave_id,'-','') DESC,p.created_at,p.id LIMIT 1),
                parent.project_id)
             FROM tasks parent WHERE w.id=?1 AND parent.id=w.parent_task_id AND w.short_name IS NULL",
        )?.execute([id])?;
    }
    Ok(())
}

fn queue_work_changes(
    conn: &Connection,
    id: &str,
    fields: &[PlanField],
    before: &[PlanField],
    created: bool,
    tracker: Option<crate::planning_sync::TrackerKind>,
) -> StoreResult<()> {
    if created {
        return Ok(());
    }
    let project = project_handle("?1");
    let project: Option<String> = conn
        .prepare_cached(&format!("SELECT {project}"))?
        .query_row([id], |row| row.get(0))?;
    if let Some(project) = project {
        for field in fields.iter().filter(|field| !before.contains(field)) {
            let value = match field {
                PlanField::Title(Some(title)) => WorkValue::ProjectSummary(title.clone()),
                PlanField::Description(text) => WorkValue::ProjectDescription(text.clone()),
                PlanField::Status(Some(status)) => {
                    match serde_json::from_value(status.clone().into()) {
                        Ok(status) => WorkValue::ProjectStatus(status),
                        Err(_) => continue,
                    }
                }
                _ => continue,
            };
            super::tracker_actions::enqueue_change(conn, "projects", &project, &value)?;
        }
    }
    for field in fields.iter().filter(|field| !before.contains(field)) {
        let value = match field {
            PlanField::Title(value) => WorkValue::TaskTitle(value.clone()),
            PlanField::Description(value) => WorkValue::TaskDescription(value.clone()),
            PlanField::Assignee(value) => WorkValue::TaskAssignee(value.clone()),
            PlanField::DueDate(value) => WorkValue::TaskDueDate(value.clone()),
            PlanField::DeletedAt(value) => WorkValue::TaskDeletedAt(*value),
            PlanField::Parent(parent) => {
                let parent = parent
                    .as_ref()
                    .map(|parent| {
                        conn.prepare_cached(
                            "SELECT CASE WHEN id<>repository_id AND
                            (short_name IS NULL OR external_issue_id IS NOT NULL) THEN id END
                         FROM tasks WHERE id=?1",
                        )?
                        .query_row([parent], |row| row.get::<_, Option<String>>(0))
                        .map_err(StoreError::from)
                    })
                    .transpose()?
                    .flatten();
                WorkValue::TaskParent(parent)
            }
            PlanField::Status(state) => {
                let completed_at = conn
                    .prepare_cached("SELECT planning_completed_at FROM tasks WHERE id=?1")?
                    .query_row([id], |row| row.get(0))?;
                WorkValue::Disposition(loopflow_model::plan::Disposition {
                    planning_state: state.clone(),
                    planning_completed: i64::from(state.as_deref() == Some("completed")),
                    planning_completed_at: completed_at,
                })
            }
            PlanField::PullRequest(pr)
                if pr.phase == loopflow_model::plan::PublishedPrPhase::Open
                    || before.iter().any(
                        |field| matches!(field, PlanField::PullRequest(old) if old.url == pr.url),
                    ) =>
            {
                super::tracker_actions::queue_pr_link(conn, id, pr, tracker)?;
                continue;
            }
            _ => continue,
        };
        super::tracker_actions::enqueue_change(conn, "tasks", id, &value)?;
    }
    Ok(())
}

pub(super) fn queue_creation(
    conn: &Connection,
    id: &str,
    tracker: Option<crate::planning_sync::TrackerKind>,
) -> StoreResult<()> {
    let inserted = conn.prepare_cached(
            "INSERT INTO task_creation_intents(task_id,project_id,title,description,due_date,repository_id,parent_task_id)
             SELECT w.id,w.project_id,COALESCE(w.issue_title,w.issue_identifier),COALESCE(w.issue_description,''),
                    w.planning_due_date,w.repository_id,
                    CASE WHEN parent.id<>parent.repository_id AND
                        (parent.short_name IS NULL OR parent.external_issue_id IS NOT NULL) THEN parent.id END
             FROM tasks w LEFT JOIN tasks parent ON parent.id=w.parent_task_id
             WHERE w.id=?1 AND w.id<>w.repository_id AND w.short_name IS NULL AND w.parent_task_id IS NOT NULL AND w.external_issue_id IS NULL"
        )?.execute([id])?;
    if let Some(tracker) = tracker.filter(|_| inserted != 0) {
        super::tracker_actions::enqueue_spoke_creation(conn, id, tracker)?;
    }
    Ok(())
}

pub(super) fn apply_link(
    conn: &Connection,
    repo: &str,
    id: &str,
    fields: &[PlanField],
    origin: WriteOrigin,
) -> StoreResult<()> {
    use PlanField::*;
    let before = match read(conn, "work_links", id) {
        Ok(fields) => fields,
        Err(StoreError::NotFound) => Vec::new(),
        Err(error) => return Err(error),
    };
    let owner = field!(fields, LinkOwner)
        .or_else(|| field!(before, LinkOwner))
        .ok_or_else(|| invalid("missing Work link owner"))?;
    let binding = field!(fields, Binding)
        .or_else(|| field!(before, Binding))
        .ok_or_else(|| invalid("missing Work link binding"))?;
    if field!(before, Binding).is_some_and(|old| old != binding) {
        return Err(invalid(
            "changing a link's provider identity requires relinking",
        ));
    }
    let created = before.is_empty();
    let repository =
        super::repositories::repository_id_in(conn, repo)?.ok_or(StoreError::NotFound)?;
    let removed = field!(fields, UnlinkedAt)
        .or_else(|| field!(before, UnlinkedAt))
        .copied()
        .flatten();
    if removed.is_none() {
        let mut query = conn.prepare_cached(
            "UPDATE work_links SET unlinked_at=unixepoch(),updated_at=unixepoch()
             WHERE id<>?6 AND id IN (
                SELECT id FROM work_links WHERE work_id=?1 AND domain='tracker' AND domain=?2
                AND provider=?3 AND external_kind=?4 AND unlinked_at IS NULL
                UNION
                SELECT id FROM work_links WHERE repo_id=?7 AND domain=?2 AND provider=?3
                AND external_id=?5 AND unlinked_at IS NULL
             ) RETURNING id,work_id,external_kind,external_id",
        )?;
        let displaced = query
            .query_map(
                params![
                    owner,
                    binding.domain,
                    binding.provider,
                    binding.external_kind,
                    binding.external_id,
                    id,
                    repository.as_str()
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (previous, previous_owner, kind, external) in displaced {
            if origin == WriteOrigin::Hub {
                super::plan_carriers::discard(conn, repo, "work_links", &previous)?;
            } else {
                super::plan_carriers::record_change(
                    conn,
                    "work_links",
                    &previous,
                    &["unlinked_at"],
                    origin,
                    false,
                )?;
            }
            if previous_owner != owner.as_str() {
                project_link(
                    conn,
                    &previous_owner,
                    &LinkBinding {
                        domain: binding.domain.clone(),
                        provider: binding.provider.clone(),
                        external_kind: kind,
                        external_id: external,
                    },
                    WriteOrigin::Hub,
                )?;
            }
        }
    }
    if created {
        conn.prepare_cached(
            "INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,
                                    unlinked_at,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,unixepoch(),unixepoch())",
        )?
        .execute(params![
            id,
            repository.as_str(),
            owner,
            binding.domain,
            binding.provider,
            binding.external_kind,
            binding.external_id,
            removed
        ])?;
    }
    let mut columns = BTreeMap::new();
    let mut changed = Vec::new();
    for field in fields.iter().filter(|field| !before.contains(field)) {
        if matches!(field, Binding(_)) {
            continue;
        }
        changed.push(field.field());
        columns.insert(field.field(), field.value()?);
    }
    set_columns(conn, "work_links", id, &columns, ",updated_at=unixepoch()")?;
    if created || !changed.is_empty() {
        super::plan_carriers::record_change(conn, "work_links", id, &changed, origin, created)?;
        if let Some(old_owner) = field!(before, LinkOwner).filter(|old| *old != owner) {
            project_link(conn, old_owner.as_str(), binding, origin)?;
        }
        let tracker_origin = if created { WriteOrigin::Hub } else { origin };
        project_link(conn, owner.as_str(), binding, tracker_origin)?;
    }
    Ok(())
}

/// Resolve the released Project handle through its Work's active tracker link.
/// Callers with a particular tracker always supply it.
pub(super) const PROJECT_DESTINATION: &str = "FROM projects p
    JOIN work_links l ON l.work_id=p.wave_id AND l.domain='tracker'
       AND l.external_kind='project' AND l.unlinked_at IS NULL
    WHERE p.id=?1 AND (?2 IS NULL OR l.provider=?2)
    ORDER BY l.provider LIMIT 1";

/// Project readback for a link with no released Project handle.
pub(super) fn read_project(
    conn: &Connection,
    repo: &str,
    work: &str,
    link: &str,
    observed_at: i64,
    url: Option<String>,
    edits: &[WorkValue],
) -> StoreResult<()> {
    use PlanField::*;
    let previous = read(conn, "work_links", link)?;
    let mut config = field!(previous, LinkConfig)
        .cloned()
        .flatten()
        .unwrap_or_default();
    let mut work_fields = Vec::new();
    let mut link_fields = Vec::new();
    if url.is_some() {
        link_fields.push(ExternalUrl(url));
    }
    for edit in edits {
        match edit {
            WorkValue::ProjectSlug(slug) => link_fields.push(ExternalIdentifier(slug.clone())),
            WorkValue::ProjectName(Some(name)) => {
                config.insert("name".into(), Value::String(name.clone()));
            }
            WorkValue::ProjectSummary(summary) if !summary.is_empty() => {
                work_fields.push(Title(Some(summary.clone())));
            }
            WorkValue::ProjectDescription(description) => {
                work_fields.push(Description(description.clone()));
            }
            WorkValue::ProjectStatus(status) => {
                work_fields.push(Status(Some(status.as_str().into())));
            }
            _ => {}
        }
    }
    link_fields.push(LinkConfig(Some(config)));
    apply_work(conn, repo, work, &work_fields, WriteOrigin::Tracker)?;
    apply_link(conn, repo, link, &link_fields, WriteOrigin::Tracker)?;
    conn.prepare_cached("UPDATE work_links SET synced_at=?2 WHERE id=?1 AND synced_at IS NOT ?2")?
        .execute(params![link, observed_at])?;
    Ok(())
}

/// The released Project handle attached to a Work, used in tracker action payloads.
pub(super) fn project_handle(work: &str) -> String {
    format!(
        "(SELECT p.id FROM projects p WHERE p.wave_id={work}
          ORDER BY p.id='proj_' || replace(p.wave_id,'-','') DESC,p.created_at,p.id LIMIT 1)"
    )
}

impl SqliteStore {
    pub fn project_destination(
        &self,
        project: &loopflow_model::durable::ProjectId,
        tracker: crate::planning_sync::TrackerKind,
    ) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let external = conn
            .prepare_cached(&format!("SELECT l.external_id {PROJECT_DESTINATION}"))?
            .query_row(params![project.as_str(), tracker.as_str()], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(external)
    }

    /// The tracker Project an issue creation inherits from its Work.
    pub fn issue_project(
        &self,
        task: &TaskId,
        tracker: crate::planning_sync::TrackerKind,
    ) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let link = crate::work::ancestry::nearest_project_link("?1", "?2");
        let mut query = conn.prepare_cached(&format!(
            "SELECT external_id FROM work_links WHERE id={link}"
        ))?;
        Ok(query
            .query_row(params![task.as_str(), tracker.as_str()], |row| row.get(0))
            .optional()?)
    }
}

pub(super) fn project_link(
    conn: &Connection,
    owner: &str,
    binding: &LinkBinding,
    origin: WriteOrigin,
) -> StoreResult<()> {
    if binding.domain != "tracker" {
        return Ok(());
    }
    match binding.external_kind.as_str() {
        "project" => {
            let Ok(wave) = WaveId::parse(owner) else {
                return Ok(());
            };
            let Some(project) = super::children::held_wave_project_in(conn, &wave)? else {
                return Ok(());
            };
            let name: Option<String> = conn
                .prepare_cached(
                    "SELECT json_extract(config_json,'$.name') FROM work_links
                 WHERE work_id=?1 AND domain='tracker' AND provider=?2
                   AND external_kind='project' AND unlinked_at IS NULL",
                )?
                .query_row(params![owner, binding.provider], |row| row.get(0))
                .optional()?
                .flatten();
            let old = super::children::project_in(conn, &project)?;
            conn.prepare_cached(
                "UPDATE projects AS p SET external_project_id=l.external_id,
                     project_slug=COALESCE(l.external_identifier,p.project_slug),
                     project_name=COALESCE(json_extract(l.config_json,'$.name'),p.project_name)
                 FROM (SELECT 1) LEFT JOIN work_links l ON l.work_id=?2 AND l.domain='tracker'
                    AND l.provider=?3 AND l.external_kind='project' AND l.unlinked_at IS NULL
                 WHERE p.id=?1",
            )?
            .execute(params![project.as_str(), owner, binding.provider])?;
            if matches!(origin, WriteOrigin::Spoke(Some(_)))
                && name.as_deref().is_some_and(|name| name != old.name)
            {
                super::tracker_actions::enqueue_change(
                    conn,
                    "projects",
                    project.as_str(),
                    &WorkValue::ProjectName(name),
                )?;
            }
        }
        "issue" | "task" => {
            let task = TaskId::from_raw(owner);
            let previous = super::children::short_task_id(conn, &task)?;
            conn.prepare_cached(
                "UPDATE tasks AS w SET external_issue_id=l.external_id,
                        issue_identifier=COALESCE(l.external_identifier,'lf-' || replace(
                            CASE WHEN w.id LIKE 'task_%' THEN substr(w.id,6) ELSE w.id END,'-','')),
                        planning_url=l.external_url,planning_team_id=l.external_scope_id
                 FROM (SELECT 1) LEFT JOIN work_links l ON l.work_id=?1 AND l.domain='tracker'
                    AND l.provider=?2 AND l.external_kind=?3 AND l.unlinked_at IS NULL
                 WHERE w.id=?1",
            )?
            .execute(params![owner, binding.provider, binding.external_kind])?;
            super::sessions::repair_task_titles_in(conn, &task, previous.as_deref())?;
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn apply_memory(
    conn: &Connection,
    repo: &str,
    id: &str,
    fields: &[PlanField],
    origin: WriteOrigin,
) -> StoreResult<()> {
    let before = match read(conn, "work_memories", id) {
        Ok(fields) => fields,
        Err(StoreError::NotFound) => Vec::new(),
        Err(error) => return Err(error),
    };
    let created = before.is_empty();
    let missing = || invalid("missing Work memory field");
    if created {
        let owner = field!(fields, MemoryOwner).ok_or_else(missing)?;
        let (kind, owner) = memory_owner(conn, owner)?;
        conn.prepare_cached(
            "INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?7)",
        )?.execute(params![id,repo,kind,owner,field!(fields,MemoryText).ok_or_else(missing)?,
            field!(fields,MemorySource).ok_or_else(missing)?,field!(fields,MemoryCreatedAt).ok_or_else(missing)?])?;
    }
    let mut changed = Vec::new();
    let mut columns = BTreeMap::new();
    for field in fields.iter().filter(|field| !before.contains(field)) {
        changed.push(field.field());
        let column = match field {
            PlanField::MemoryOwner(owner) => {
                let (kind, owner) = memory_owner(conn, owner)?;
                columns.insert("owner_kind", kind.into());
                columns.insert("owner_id", owner.into());
                continue;
            }
            PlanField::MemoryText(_) => "body",
            PlanField::MemoryRetiredAt(_) => "retired_at",
            PlanField::MemorySource(_) => "source",
            PlanField::MemoryCreatedAt(_) => "created_at",
            _ => unreachable!("validated Work memory field"),
        };
        columns.insert(column, field.value()?);
    }
    set_columns(
        conn,
        "work_memories",
        id,
        &columns,
        ",updated_at=MAX(created_at,unixepoch())",
    )?;
    if created || !changed.is_empty() {
        super::plan_carriers::record_change(conn, "work_memories", id, &changed, origin, created)?;
    }
    Ok(())
}

pub(super) fn memory_owner<'a>(
    conn: &Connection,
    owner: &'a WorkId,
) -> StoreResult<(&'static str, Option<&'a str>)> {
    Ok(conn
        .prepare_cached("SELECT id IS repository_id,repository_id IS NULL OR short_name IS NOT NULL FROM tasks WHERE id=?1")?
        .query_row([owner], |row| {
            Ok(if row.get::<_, bool>(0)? {
                ("repository", None)
            } else if row.get::<_, bool>(1)? {
                ("wave", Some(owner.as_str()))
            } else {
                ("task", Some(owner.as_str()))
            })
        })?)
}

pub(super) fn apply_comment(
    conn: &Connection,
    repo: &str,
    id: &str,
    fields: &[PlanField],
    origin: WriteOrigin,
) -> StoreResult<Vec<WorkEdit>> {
    let edits = fields
        .iter()
        .map(|field| WorkEdit {
            target: id.into(),
            change: match field {
                PlanField::CommentTask(task) => WorkValue::CommentTask(task.to_string()),
                PlanField::CommentContent(content) => WorkValue::CommentContent(content.clone()),
                _ => unreachable!("validated comment field"),
            },
        })
        .collect::<Vec<_>>();
    planning_write::create(conn, repo, &edits, origin)?;
    Ok(edits)
}

/// Refresh the link written by existing tracker issue adapters.
pub(super) fn save_issue_link(conn: &Connection, id: &str, origin: WriteOrigin) -> StoreResult<()> {
    use super::plan_carriers::record_change;
    let mut retire = conn.prepare_cached(
        "UPDATE work_links SET unlinked_at=unixepoch(),updated_at=unixepoch()
         WHERE work_id=?1 AND domain='tracker' AND external_kind IN ('issue','task') AND unlinked_at IS NULL
           AND external_id IS NOT (SELECT external_issue_id FROM tasks WHERE id=?1)
         RETURNING id",
    )?;
    let retired = retire
        .query_map([id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in retired {
        record_change(conn, "work_links", &id, &["unlinked_at"], origin, false)?;
    }
    let link = conn.prepare_cached(
        "WITH binding AS MATERIALIZED (
             SELECT w.id,w.repository_id,w.external_issue_id,w.issue_identifier,w.planning_url,w.planning_team_id,
                    COALESCE(o.tracker,holding.provider,'linear') AS provider
             FROM tasks w JOIN repository_plans r ON r.id=w.repository_id
             LEFT JOIN work_links holding ON holding.work_id=w.id AND holding.domain='tracker'
               AND holding.external_kind IN ('issue','task') AND holding.unlinked_at IS NULL
             LEFT JOIN tracker_items o ON (o.repo,o.tracker,o.id)=(r.repo,(
                 SELECT tracker FROM tracker_items WHERE repo=r.repo AND id=w.external_issue_id
                 AND tracker IN ('linear','asana') ORDER BY observed_at DESC,tracker LIMIT 1
             ),w.external_issue_id)
             WHERE w.id=?1 AND w.external_issue_id IS NOT NULL
         )
         INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,external_identifier,
                                external_url,external_scope_id,created_at,updated_at)
         SELECT COALESCE(l.id,CASE WHEN first.id IS NULL THEN 'link_' || b.id ELSE ?2 END),
                b.repository_id,b.id,'tracker',b.provider,CASE b.provider WHEN 'asana' THEN 'task' ELSE 'issue' END,
                b.external_issue_id,b.issue_identifier,b.planning_url,b.planning_team_id,unixepoch(),unixepoch()
         FROM binding b
         LEFT JOIN work_links l ON l.work_id=b.id AND l.domain='tracker'
            AND l.external_kind IN ('issue','task') AND l.unlinked_at IS NULL
         LEFT JOIN work_links first ON first.id='link_' || b.id
         WHERE true
         ON CONFLICT(id) DO UPDATE SET
           external_identifier=excluded.external_identifier,external_url=excluded.external_url,
           external_scope_id=excluded.external_scope_id,updated_at=excluded.updated_at
         WHERE (external_identifier,external_url,external_scope_id) IS NOT
               (excluded.external_identifier,excluded.external_url,excluded.external_scope_id)
         RETURNING id",
    )?.query_row(params![id,format!("link_{}",uuid::Uuid::new_v4())], |row| row.get::<_, String>(0)).optional()?;
    if let Some(id) = link {
        record_change(
            conn,
            "work_links",
            &id,
            &[
                "binding",
                "work_id",
                "external_identifier",
                "external_url",
                "external_scope_id",
            ],
            origin,
            false,
        )?;
    }
    Ok(())
}
