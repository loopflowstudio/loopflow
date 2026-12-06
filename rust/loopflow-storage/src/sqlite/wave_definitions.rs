//! Saved Wave bootstrap inputs and atomic hierarchy registration.

use super::repositories::RepositoryRegistration;
use super::work_records::LegacyWaveImport;
use super::{plan_carriers, planning_write, SqliteStore};
use crate::work::edit::WorkEdit;
use crate::work::wave::{Wave, WaveLocator};
use crate::{StoreError, StoreResult};
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::WaveId;
use loopflow_model::plan::WorkValue as Edit;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaveBootstrapRow {
    pub id: WaveId,
    pub repo: String,
    pub name: String,
    pub parent: Option<WaveId>,
    pub retired_at: Option<i64>,
    pub superseded_by: Option<WaveId>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WaveBootstrapInputs {
    pub repository: RepositoryRegistration,
    pub waves: Vec<WaveBootstrapRow>,
    pub imported: std::collections::BTreeMap<String, WaveId>,
    authored: Vec<WaveId>,
}

const WAVE_BOOTSTRAP_SELECT: &str =
    "SELECT id,repo,name,parent_wave_id,retired_at,superseded_by_wave_id
     FROM waves WHERE repo=?1 AND retired_at IS NULL
     UNION SELECT id,repo,name,parent_wave_id,retired_at,superseded_by_wave_id FROM waves
     WHERE id IN (SELECT value FROM json_each(?2)) ORDER BY id";

fn bootstrap_inputs_in(
    conn: &Connection,
    repo: &str,
    authored: &[WaveId],
) -> StoreResult<WaveBootstrapInputs> {
    let mut query = conn.prepare(WAVE_BOOTSTRAP_SELECT)?;
    let waves = query
        .query_map(params![repo, serde_json::to_string(authored)?], |row| {
            Ok(WaveBootstrapRow {
                id: row.get(0)?,
                repo: row.get(1)?,
                name: row.get(2)?,
                parent: row.get(3)?,
                retired_at: row.get(4)?,
                superseded_by: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let repository = super::repositories::registration_in(conn, repo)?;
    let mut query =
        conn.prepare_cached("SELECT path,work_id FROM legacy_wave_imports WHERE repo_id=?1")?;
    let imported = query
        .query_map(
            [repository.selected.as_ref().map(RepositoryId::as_str)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
        .collect::<rusqlite::Result<_>>()?;
    Ok(WaveBootstrapInputs {
        repository,
        waves,
        imported,
        authored: authored.to_vec(),
    })
}

/// Keep the address and replace its local identity. The caller has validated
/// the arriving identity and holds the write transaction.
pub(super) fn adopt_wave_in(
    conn: &Connection,
    repo: &str,
    id: &WaveId,
    name: &str,
    parent: Option<&str>,
    origin: planning_write::WriteOrigin,
) -> StoreResult<bool> {
    let repository =
        super::repositories::repository_id_in(conn, repo)?.ok_or(StoreError::NotFound)?;
    let parent = parent.unwrap_or(repository.as_str());
    let Some(held) = release_work_name(conn, parent, name, id.as_str())? else {
        return Ok(false);
    };
    planning_write::create(
        conn,
        repo,
        &WorkEdit::for_target(
            id.as_str(),
            &[
                Edit::WaveName(name.to_owned()),
                Edit::WaveParent(Some(parent.to_owned())),
                Edit::WaveRetired(None),
            ],
        ),
        origin,
    )?;
    super::children::wave_project_in(conn, id)?;
    supersede_work_in(conn, repo, &held, id.as_str())?;
    plan_carriers::discard(conn, repo, "tasks", &held)?;
    Ok(true)
}

pub(super) fn release_work_name(
    conn: &Connection,
    parent: &str,
    name: &str,
    winner: &str,
) -> StoreResult<Option<String>> {
    let held: Option<String> = conn
        .prepare_cached(
            "UPDATE tasks SET abandoned_at=unixepoch(),planning_state='canceled'
         WHERE parent_task_id=?1 AND short_name IS NOT NULL AND lower(short_name)=lower(?2)
           AND abandoned_at IS NULL AND planning_completed_at IS NULL AND id<>?3
         RETURNING id",
        )?
        .query_row(params![parent, name, winner], |row| row.get(0))
        .optional()?;
    if let Some(id) = held.as_ref().filter(|id| WaveId::parse(id).is_ok()) {
        planning_write::save_released_wave(conn, id)?;
    }
    Ok(held)
}

/// Keep the arriving identity and its fields. Open descendants and local
/// attachments follow it. Ended descendants stay where their history belongs.
pub(super) fn supersede_work_in(
    conn: &Connection,
    repo: &str,
    previous: &str,
    winner: &str,
) -> StoreResult<()> {
    conn.prepare_cached(
        "UPDATE tasks SET superseded_by_id=?2,abandon_reason='adopted the shared Wave' WHERE id=?1",
    )?
    .execute(params![previous, winner])?;
    if WaveId::parse(previous).is_ok() {
        planning_write::save_released_wave(conn, previous)?;
    }
    let children = moved_ids(
        conn,
        "UPDATE tasks SET parent_task_id=?2
         WHERE parent_task_id=?1 AND abandoned_at IS NULL
           AND CASE WHEN short_name IS NOT NULL THEN planning_completed_at IS NULL
                    ELSE planning_state IS NOT 'completed' END
         RETURNING id",
        params![previous, winner],
    )?;
    let previous_wave = WaveId::parse(previous).ok();
    let winner_wave = WaveId::parse(winner).ok();
    let previous_project = previous_wave
        .as_ref()
        .map(|wave| super::children::held_wave_project_in(conn, wave))
        .transpose()?
        .flatten();
    let winner_project = winner_wave
        .as_ref()
        .map(|wave| super::children::held_wave_project_in(conn, wave))
        .transpose()?
        .flatten();
    for id in &children {
        conn.prepare_cached("UPDATE tasks SET project_id=?2 WHERE id=?1 AND project_id=?3")?
            .execute(params![
                id,
                winner_project.as_ref().map(|id| id.as_str()),
                previous_project.as_ref().map(|id| id.as_str())
            ])?;
        if WaveId::parse(id).is_ok()
            && conn
                .prepare_cached("SELECT short_name IS NOT NULL FROM tasks WHERE id=?1")?
                .query_row([id], |row| row.get::<_, bool>(0))?
        {
            planning_write::save_released_wave(conn, id)?;
        }
    }
    if let (Some(project), Some(wave)) = (&previous_project, &previous_wave) {
        conn.prepare_cached("UPDATE projects SET external_project_id=NULL WHERE id=?1")?
            .execute([project.as_str()])?;
        super::tracker_actions::retire_wave_in(conn, wave)?;
    }
    if repo == plan_carriers::PERSONAL_CHANNEL {
        // Repo roots under a replacement Org Area still publish on their Repo channel.
        let mut channels = std::collections::BTreeMap::<String, Vec<String>>::new();
        for id in children {
            if let Some(channel) = plan_carriers::owner_repo(conn, "tasks", &id)? {
                channels.entry(channel).or_default().push(id);
            }
        }
        for (channel, ids) in channels {
            plan_carriers::moved(conn, &channel, "tasks", "parent_id", &ids)?;
        }
    } else {
        plan_carriers::moved(conn, repo, "tasks", "parent_id", &children)?;
    }
    let copied = conn
        .prepare_cached(
            "INSERT OR IGNORE INTO work_settings(work_id,key,value_json,updated_at,cleared_at)
         SELECT ?2,key,value_json,updated_at,cleared_at FROM work_settings WHERE work_id=?1
         RETURNING work_id||':'||key",
        )?
        .query_map(params![previous, winner], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    plan_carriers::moved(conn, repo, "work_settings", "value", &copied)?;
    for key in super::work_records::settings_in(conn, previous)?.keys() {
        plan_carriers::discard(conn, repo, "work_settings", &format!("{previous}:{key}"))?;
    }
    for sql in [
        "UPDATE legacy_wave_imports SET work_id=?2 WHERE work_id=?1",
        "DELETE FROM work_settings WHERE work_id=?1 AND ?1<>?2",
        "INSERT OR IGNORE INTO work_pins(work_id,pinned_at)
         SELECT ?2,pinned_at FROM work_pins WHERE work_id=?1",
        "DELETE FROM work_pins WHERE work_id=?1 AND ?1<>?2",
    ] {
        conn.prepare_cached(sql)?
            .execute(params![previous, winner])?;
    }
    let mut movement = conn.prepare_cached(
        "UPDATE work_links AS previous SET work_id=?2,
             unlinked_at=COALESCE(previous.unlinked_at,CASE WHEN previous.domain='tracker' AND EXISTS(
                 SELECT 1 FROM work_links winner WHERE winner.work_id=?2
                    AND (winner.domain,winner.provider,winner.external_kind)=
                        (previous.domain,previous.provider,previous.external_kind)
                    AND winner.unlinked_at IS NULL
             ) THEN unixepoch() END)
         WHERE work_id=?1 RETURNING id,domain,provider,external_kind,external_id",
    )?;
    let moved = movement
        .query_map(params![previous, winner], |row| {
            Ok((
                row.get::<_, String>(0)?,
                loopflow_model::plan::LinkBinding {
                    domain: row.get(1)?,
                    provider: row.get(2)?,
                    external_kind: row.get(3)?,
                    external_id: row.get(4)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, binding) in moved {
        let ids = std::slice::from_ref(&id);
        plan_carriers::moved(conn, repo, "work_links", "work_id", ids)?;
        plan_carriers::moved(conn, repo, "work_links", "unlinked_at", ids)?;
        super::work_records::project_link(
            conn,
            winner,
            &binding,
            planning_write::WriteOrigin::Hub,
        )?;
    }
    if let Some(project) = previous_project {
        move_memory(conn, repo, project.as_str(), winner)?;
    }
    move_memory(conn, repo, previous, winner)
}

fn moved_ids(
    conn: &Connection,
    sql: &str,
    values: impl rusqlite::Params,
) -> StoreResult<Vec<String>> {
    let mut statement = conn.prepare_cached(sql)?;
    let ids = statement
        .query_map(values, |row| row.get::<_, Option<String>>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ids.into_iter().flatten().collect())
}

fn move_memory(conn: &Connection, repo: &str, old: &str, new: &str) -> StoreResult<()> {
    let notes = moved_ids(
        conn,
        "UPDATE work_memories SET owner_id=?3,owner_kind='wave' WHERE repo=?1 AND owner_id=?2
         RETURNING id",
        params![repo, old, new],
    )?;
    plan_carriers::moved(conn, repo, "work_memories", "memory_owner", &notes)
}

impl SqliteStore {
    pub fn retired_work_name(
        &self,
        repo: &str,
        parent: Option<&WaveId>,
        name: &str,
    ) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT 1 FROM tasks WHERE parent_task_id=COALESCE(?2,
                 (SELECT id FROM repository_plans WHERE repo=?1 AND selected=1))
             AND short_name IS NOT NULL AND abandoned_at IS NOT NULL
             AND lower(short_name)=lower(?3)",
        )?;
        Ok(query.exists(params![repo, parent, name])?)
    }

    pub fn wave_bootstrap_inputs(
        &self,
        repo: &str,
        authored: &[WaveId],
    ) -> StoreResult<WaveBootstrapInputs> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        bootstrap_inputs_in(&snapshot, repo, authored)
    }

    pub fn commit_wave_bootstrap(
        &self,
        repo: &str,
        inputs: &WaveBootstrapInputs,
        registration: Option<(&RepositoryRegistration, &RepositoryId)>,
        additions: &[WaveBootstrapRow],
        imports: &[LegacyWaveImport],
        objective: Option<(&WaveId, &str)>,
    ) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if bootstrap_inputs_in(&tx, repo, &inputs.authored)? != *inputs {
            return Ok(false);
        }
        if let Some((saved, id)) = registration {
            if !super::repositories::register_in(&tx, repo, saved, id, false)? {
                return Ok(false);
            }
        }
        if !additions.is_empty() {
            let occupied: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM waves WHERE id IN (SELECT value FROM json_each(?1)))",
                [serde_json::to_string(
                    &additions.iter().map(|wave| &wave.id).collect::<Vec<_>>(),
                )?],
                |row| row.get(0),
            )?;
            if occupied {
                return Ok(false);
            }
        }
        for wave in additions {
            if adopt_wave_in(
                &tx,
                repo,
                &wave.id,
                &wave.name,
                wave.parent.as_ref().map(WaveId::as_str),
                planning_write::WriteOrigin::Local,
            )? {
                continue;
            }
            planning_write::create(
                &tx,
                repo,
                &crate::work::edit::WorkEdit::for_target(
                    wave.id.as_str(),
                    &[
                        Edit::WaveName(wave.name.clone()),
                        Edit::WaveParent(wave.parent.as_ref().map(ToString::to_string)),
                    ],
                ),
                crate::sqlite::planning_write::WriteOrigin::Local,
            )?;
            // A Wave is made with its one Project.
            super::children::wave_project_in(&tx, &wave.id)?;
        }
        for legacy in imports {
            super::work_records::import_wave(&tx, repo, legacy)?;
        }
        if let Some((id, objective)) = objective {
            super::work_records::apply_work(
                &tx,
                repo,
                id.as_str(),
                &[loopflow_model::plan::PlanField::Description(Some(
                    objective.into(),
                ))],
                planning_write::WriteOrigin::Local,
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Retire Waves together through the planning writer, so the hub
    /// carries the removal. Rows, Projects, Tasks and Sessions stay readable;
    /// an already retired Wave keeps its original retirement.
    pub fn retire_waves(&self, waves: &[WaveId], reason: &str) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let at = crate::rows::now_unix();
        for wave in waves {
            let live: bool = tx.query_row(
                "SELECT abandoned_at IS NULL FROM tasks WHERE id=?1 AND short_name IS NOT NULL",
                [wave],
                |row| row.get(0),
            )?;
            if !live {
                continue;
            }
            tx.execute(
                "UPDATE tasks SET abandon_reason=?2 WHERE id=?1",
                params![wave, reason],
            )?;
            planning_write::local(
                &tx,
                &crate::work::edit::WorkEdit::for_target(
                    wave.as_str(),
                    &[Edit::WaveRetired(Some(at))],
                ),
            )?;
            // A removed Wave's unsent Project and Task changes never reach the tracker.
            super::tracker_actions::retire_wave_in(&tx, wave)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The most recently retired Wave at this address, if any.
    pub fn retired_wave_at(&self, locator: &WaveLocator) -> StoreResult<Option<Wave>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT id, name, repo, created_at, parent_wave_id, promoted_at,
                    retired_at, superseded_by_wave_id, retirement_reason, slug
             FROM wave_addresses
             WHERE repo=?1 AND slug=?2 AND retired_at IS NOT NULL
             ORDER BY retired_at DESC LIMIT 1",
            params![locator.repo().to_string(), locator.slug()],
            |row| Ok(crate::rows::map_wave_row(row)),
        )
        .optional()?
        .transpose()
    }

    /// Wave conversations (not Task Sessions) recorded for these Waves.
    pub fn wave_session_count(&self, waves: &[WaveId]) -> StoreResult<usize> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut count = 0usize;
        for wave in waves {
            count += conn.query_row(
                "SELECT COUNT(*) FROM agent_sessions WHERE wave_id=?1 AND task_id IS NULL",
                [wave],
                |row| row.get::<_, i64>(0),
            )? as usize;
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn released_waves_upgrade_and_removal_needs_no_successor() {
        use crate::migration_runner::{apply_before_migration, apply_pending_migrations};

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "wave_removal",
        );
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations/wave_removal_released.sql"
        )))
        .unwrap();
        apply_pending_migrations(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
        );

        let old: (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT superseded_by_wave_id, retirement_reason FROM waves WHERE id='wave-old'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(old, (Some("wave-live".into()), Some("relocated".into())));
        let addresses: Vec<String> = conn
            .prepare("SELECT slug FROM wave_addresses WHERE retired_at IS NULL ORDER BY slug")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(addresses, ["product", "product/desktop"]);

        conn.execute("UPDATE waves SET retired_at=9 WHERE id='wave-child'", [])
            .unwrap();
        assert!(
            conn.execute(
                "UPDATE waves SET retirement_reason='removed' WHERE id='wave-live'",
                []
            )
            .is_err(),
            "a live Wave carries no retirement reason"
        );
    }

    #[test]
    fn bootstrap_reads_use_indexes_beside_ten_thousand_tasks_and_waves() {
        use super::WAVE_BOOTSTRAP_SELECT;
        use crate::query_plans::{growing_scans, statements};

        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("store.db")).unwrap();
        let history = crate::test_fixture::repository(&store, "/history");
        {
            let conn = store.conn.lock().unwrap();
            conn.execute_batch(&format!(
                "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<10000)
                 INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
                 SELECT printf('task_%032x',x),'{history}',printf('H-%d',x),1 FROM n;
                 INSERT INTO workspaces(work_id,repo_id,path,branch)
                 SELECT id,repository_id,'/history/' || id,'main' FROM tasks WHERE repository_id='{history}';
                 WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<10000)
                 INSERT INTO waves(id,repo,name,created_at)
                 SELECT printf('%08x-0000-4000-8000-000000000000',x),'/history',printf('w%d',x),1 FROM n;"
            )).unwrap();
        }
        let traced = statements(&store, || {
            assert!(store
                .wave_bootstrap_inputs("/repo", &[])
                .unwrap()
                .waves
                .is_empty());
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));
        let conn = store.conn.lock().unwrap();
        let mut query = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {WAVE_BOOTSTRAP_SELECT}"))
            .unwrap();
        let plans = query
            .query_map(rusqlite::params!["/repo", "[]"], |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(
            !plans.iter().any(|step| step.starts_with("SCAN waves")),
            "{plans:?}"
        );
        assert!(
            plans
                .iter()
                .any(|step| step.contains("idx_waves_active_locator")),
            "{plans:?}"
        );
    }
}
