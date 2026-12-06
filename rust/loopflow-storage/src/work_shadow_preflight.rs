//! Recover the v1-imported placeholders that collide with unification.
//! Only called before that cut, inside the exclusive migration transaction.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, Connection};
use serde::Deserialize;

use crate::{StoreError, StoreResult};

#[derive(Debug)]
struct Candidate {
    repo: String,
    selected: bool,
    reasons: BTreeSet<String>,
}

fn candidates(conn: &Connection) -> StoreResult<BTreeMap<String, Candidate>> {
    // These are exactly the identities unification will insert. In particular,
    // every repository gets a root, but only selected repositories get Waves.
    let mut statement = conn.prepare(
        "WITH targets(id,repo_id,repo,selected,label,is_wave,wave_parent) AS (
             SELECT id,id,repo,selected,id,0,NULL FROM repository_plans
             UNION ALL
             SELECT w.id,r.id,r.repo,r.selected,'work:'||w.id,1,w.parent_wave_id
             FROM waves w JOIN repository_plans r ON r.repo=w.repo AND r.selected=1
         )
         SELECT t.id,c.repo,c.selected,
             t.repository_id IS NOT c.repo_id,
             t.issue_identifier IS NOT c.label,
             t.parent_task_id IS NOT NULL AND
                 (NOT c.is_wave OR (t.parent_task_id IS NOT c.repo_id AND
                                    t.parent_task_id IS NOT c.wave_parent)),
             t.project_id IS NOT NULL,
             t.external_issue_id IS NOT NULL,
             COALESCE(t.worktree,'')<>'' OR COALESCE(t.workspace_slug,'')<>'' OR
                 COALESCE(t.branch,'')<>'' OR COALESCE(t.base_commit,'')<>'' OR
                 t.parent_pr_id IS NOT NULL OR t.primary_session_id IS NOT NULL OR
                 t.checkout_machine_id IS NOT NULL OR t.completion_request IS NOT NULL OR
                 t.completion_error IS NOT NULL OR t.shipped_at IS NOT NULL OR
                 t.ship_lf_process_id IS NOT NULL OR t.ship_approved_lf_process_id IS NOT NULL OR
                 t.ship_stopped_at IS NOT NULL OR t.ship_stopped_lf_process_id IS NOT NULL OR
                 t.ship_stopped_person IS NOT NULL OR t.regressed_in IS NOT NULL OR
                 t.planning_pull_request IS NOT NULL OR t.planning_url IS NOT NULL OR
                 t.planning_branch_name IS NOT NULL OR t.planning_team_id IS NOT NULL OR
                 t.pm_snapshot_synced_at IS NOT NULL OR t.ship_restarts<>0 OR t.paused<>0
         FROM targets c JOIN tasks t ON t.id=c.id",
    )?;
    let mut rows = statement.query([])?;
    let mut candidates = BTreeMap::<String, Candidate>::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let candidate = match candidates.entry(id) {
            std::collections::btree_map::Entry::Vacant(entry) => entry.insert(Candidate {
                repo: row.get(1)?,
                selected: row.get(2)?,
                reasons: BTreeSet::new(),
            }),
            std::collections::btree_map::Entry::Occupied(entry) => {
                let candidate = entry.into_mut();
                candidate
                    .reasons
                    .insert("matches both a repository root and a Wave".into());
                candidate
            }
        };
        for (index, reason) in [
            "belongs to a different repository",
            "does not have the synthetic issue identifier",
            "has an unexpected parent_task_id",
            "has a project_id",
            "has an external_issue_id",
            "has Task-owned checkout, execution, shipping or tracker fields",
        ]
        .into_iter()
        .enumerate()
        {
            if row.get::<_, bool>(index + 3)? {
                candidate.reasons.insert(reason.into());
            }
        }
    }
    Ok(candidates)
}

fn task_references(conn: &Connection) -> StoreResult<Vec<(String, String)>> {
    let mut statement = conn.prepare(
        "SELECT m.name,f.\"from\"
         FROM sqlite_master m, pragma_foreign_key_list(m.name) f
         WHERE m.type='table' AND f.\"table\"='tasks'
           AND NOT (m.name='tasks' AND f.\"from\"='parent_task_id')",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

// The old upload format uses a `task` kind. Read only the identifying parts;
// current PlanRecord cannot decode these pages.
#[derive(Deserialize)]
struct StagedPage {
    records: Vec<StagedRecord>,
    next: Option<(String, String)>,
}

#[derive(Deserialize)]
struct StagedRecord {
    kind: String,
    id: String,
}

fn check_staged_pages(
    conn: &Connection,
    candidates: &mut BTreeMap<String, Candidate>,
) -> StoreResult<()> {
    let mut statement =
        conn.prepare("SELECT repository_id,page FROM plan_outgoing WHERE page IS NOT NULL")?;
    let mut pages = statement.query([])?;
    while let Some(row) = pages.next()? {
        let repository: String = row.get(0)?;
        let page = row
            .get_ref(1)?
            .as_str()
            .ok()
            .and_then(|page| serde_json::from_str::<StagedPage>(page).ok());
        let Some(page) = page else {
            for candidate in candidates.values_mut() {
                candidate
                    .reasons
                    .insert(format!("unreadable staged upload for {repository}"));
            }
            continue;
        };
        let ids = page
            .records
            .iter()
            .filter(|record| record.kind == "task")
            .map(|record| &record.id)
            .chain(
                page.next
                    .as_ref()
                    .filter(|(table, _)| table == "tasks")
                    .map(|(_, id)| id),
            );
        for id in ids {
            if let Some(candidate) = candidates.get_mut(id) {
                candidate
                    .reasons
                    .insert(format!("has a staged upload for {repository}"));
            }
        }
    }
    Ok(())
}

pub(super) fn preflight(conn: &Connection) -> StoreResult<BTreeSet<(String, String)>> {
    let mut candidates = candidates(conn)?;
    if candidates.is_empty() {
        return Ok(BTreeSet::new());
    }

    // Parent links refer to the Work identity that will be reinserted, not
    // evidence of a second Task. Independent Task references are different.
    let references = task_references(conn)?;
    for (table, column) in &references {
        let mut statement = conn.prepare(&format!(
            "SELECT EXISTS(SELECT 1 FROM {} WHERE {}=?1)",
            identifier(table),
            identifier(column),
        ))?;
        for (id, candidate) in &mut candidates {
            if statement.query_row([id], |row| row.get::<_, bool>(0))? {
                candidate
                    .reasons
                    .insert(format!("referenced by {table}.{column}"));
            }
        }
    }
    let mut unlinked = conn.prepare(
        "SELECT EXISTS(SELECT 1 FROM creation_receipts WHERE task_id=?1),
                EXISTS(SELECT 1 FROM task_ownership WHERE task_id=?1),
                EXISTS(SELECT 1 FROM work_memories WHERE owner_kind='task' AND owner_id=?1),
                EXISTS(SELECT 1 FROM plan_unsent WHERE owner_table='tasks' AND owner_id=?1),
                EXISTS(SELECT 1 FROM plan_changes WHERE owner_table='tasks' AND owner_id=?1 AND repo<>?2)",
    )?;
    for (id, candidate) in &mut candidates {
        unlinked.query_row(params![id, candidate.repo], |row| {
            for (index, reason) in [
                "has a creation receipt",
                "has a Task ownership entry",
                "owns a Task memory",
                "has unsent Task edits",
                "has a Task changefeed entry in another repository",
            ]
            .into_iter()
            .enumerate()
            {
                if row.get::<_, bool>(index)? {
                    candidate.reasons.insert(reason.into());
                }
            }
            Ok(())
        })?;
    }
    check_staged_pages(conn, &mut candidates)?;

    let conflicts = candidates
        .iter()
        .filter(|(_, candidate)| !candidate.reasons.is_empty())
        .map(|(id, candidate)| {
            format!(
                "  {id}: {}",
                candidate
                    .reasons
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .collect::<Vec<_>>();
    if !conflicts.is_empty() {
        return Err(StoreError::InvalidData(format!(
            "cannot verify pre-unification Work shadows:\n{}\nThe store is unchanged. Reconcile these rows before upgrading. The installed lf can still open the store.",
            conflicts.join("\n")
        )));
    }

    let mut repos = BTreeSet::new();
    for (id, candidate) in candidates {
        conn.execute(
            "DELETE FROM plan_changes WHERE repo=?1 AND owner_table='tasks' AND owner_id=?2",
            params![candidate.repo, id],
        )?;
        conn.execute("DELETE FROM tasks WHERE id=?1", [id])?;
        if candidate.selected {
            repos.insert(candidate.repo);
        }
    }

    let mut peers = BTreeSet::new();
    let mut reset = conn.prepare(
        "UPDATE plan_carriers SET seen_seq=NULL WHERE repo=?1 AND carrier='hub' RETURNING peer",
    )?;
    for repo in repos {
        let rows = reset.query_map([&repo], |row| row.get::<_, String>(0))?;
        for peer in rows {
            peers.insert((repo.clone(), peer?));
        }
    }
    Ok(peers)
}

pub(super) fn gate_uploads(
    conn: &Connection,
    peers: BTreeSet<(String, String)>,
) -> StoreResult<()> {
    if peers.is_empty() {
        return Ok(());
    }
    let available: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('plan_carriers') WHERE name='replay_before_upload')",
        [],
        |row| row.get(0),
    )?;
    if !available {
        return Err(StoreError::InvalidData(
            "Work shadow recovery requires the plan carrier replay gate migration".into(),
        ));
    }
    let mut statement = conn.prepare(
        "UPDATE plan_carriers SET replay_before_upload=1 WHERE repo=?1 AND carrier='hub' AND peer=?2",
    )?;
    for (repo, peer) in peers {
        if statement.execute(params![repo, peer])? != 1 {
            return Err(StoreError::InvalidData(format!(
                "Work shadow recovery could not gate uploads for {repo} to {peer}"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migration_runner::{
        apply_before_migration, apply_sqlite_preview, apply_sqlite_with_backup, migration_backups,
    };
    use crate::test_fixture::{build, observers};

    const ROOT: &str = "repo_11111111111111111111111111111111";
    const WAVE: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

    fn seed(conn: &Connection, shadows: bool) {
        apply_before_migration(&observers(), &build(), conn, "unify_work_tree");
        conn.execute_batch(include_str!(
            "../tests/fixtures/migrations/unify_work_tree_seed.sql"
        ))
        .unwrap();
        if shadows {
            conn.execute_batch(include_str!(
                "../tests/fixtures/migrations/work_shadow_seed.sql"
            ))
            .unwrap();
        }
    }

    fn scalar<T: rusqlite::types::FromSql>(conn: &Connection, sql: &str) -> T {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn backup_has_shadows_and_upgrade_restores_work_without_losing_links_or_edits() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("loopflow.db");
        let conn = Connection::open(&path).unwrap();
        seed(&conn, true);
        let parents = |conn: &Connection| {
            let mut query = conn
                .prepare("SELECT id,parent_task_id FROM tasks WHERE id BETWEEN printf('task_%032x',1001) AND printf('task_%032x',1012) ORDER BY id")
                .unwrap();
            query
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let expected = parents(&conn);
        assert_eq!(expected.iter().filter(|(_, id)| id == ROOT).count(), 10);
        assert_eq!(expected.iter().filter(|(_, id)| id == WAVE).count(), 2);

        apply_sqlite_with_backup(&build(), &conn, &path, &observers()).unwrap();
        let backups = migration_backups(&path);
        assert_eq!(backups.len(), 1);
        let backup =
            Connection::open_with_flags(&backups[0], rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        assert_eq!(scalar::<i64>(&backup, "SELECT count(*) FROM tasks WHERE planning_revision=1 AND issue_title LIKE 'Imported %'"), 2);
        assert_eq!(
            scalar::<i64>(
                &backup,
                "SELECT seen_seq FROM plan_carriers WHERE repo='/repo' AND carrier='hub'"
            ),
            25642
        );

        assert_eq!(parents(&conn), expected);
        assert_eq!(
            scalar::<String>(
                &conn,
                "SELECT short_name FROM tasks WHERE id='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'"
            ),
            "platform"
        );
        assert_eq!(scalar::<String>(&conn, "SELECT issue_title FROM tasks WHERE id=repository_id AND id='repo_11111111111111111111111111111111'"), "repo");
        assert_eq!(scalar::<i64>(&conn, "SELECT count(*) FROM projects WHERE wave_id='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'"), 2);
        assert_eq!(
            scalar::<String>(
                &conn,
                "SELECT owner_id FROM work_memories WHERE body='A note on the legacy Wave'"
            ),
            WAVE
        );
        assert_eq!(
            scalar::<i64>(
                &conn,
                "SELECT count(*) FROM plan_changes WHERE seq IN (20,22)"
            ),
            0
        );
        assert_eq!(
            scalar::<String>(
                &conn,
                "SELECT owner_id FROM plan_changes WHERE seq=24 AND owner_table='tasks'"
            ),
            WAVE
        );
        assert_eq!(
            scalar::<i64>(
                &conn,
                "SELECT count(*) FROM plan_unsent WHERE field='title' AND owner_id IN
            ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','task_11111111111111111111111111111111')"
            ),
            2
        );

        let mut query = conn.prepare(
            "SELECT repo,carrier,seen_seq,bootstrapped,replay_before_upload FROM plan_carriers ORDER BY repo,carrier",
        ).unwrap();
        let carriers = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, bool>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            carriers,
            [
                ("/other".into(), "hub".into(), Some(63), true, false),
                ("/repo".into(), "git".into(), Some(42), false, false),
                ("/repo".into(), "hub".into(), None, true, true),
            ]
        );
    }

    #[test]
    fn ambiguous_collisions_leave_all_shadows_and_the_cursor_unchanged() {
        let source = Connection::open_in_memory().unwrap();
        seed(&source, true);
        for (change, id, reason) in [
            ("UPDATE tasks SET issue_identifier='REAL-1' WHERE id=?1", ROOT, "synthetic issue identifier"),
            ("UPDATE tasks SET parent_task_id='task_11111111111111111111111111111111' WHERE id=?1", ROOT, "unexpected parent_task_id"),
            ("UPDATE tasks SET project_id='proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa' WHERE id=?1", WAVE, "project_id"),
            ("UPDATE tasks SET external_issue_id='real-issue' WHERE id=?1", WAVE, "external_issue_id"),
            ("UPDATE tasks SET branch='a-real-branch' WHERE id=?1", WAVE, "Task-owned"),
            ("INSERT INTO task_checkouts(task_id,worktree,branch) VALUES(?1,'/local','branch')", WAVE, "task_checkouts.task_id"),
            ("INSERT INTO task_prs(id,task_id,sequence,slug,branch,base_commit,created_at,updated_at)
              VALUES('pr_11111111111111111111111111111111',?1,1,'test','','',1,1)", WAVE, "task_prs.task_id"),
            ("INSERT INTO agent_sessions(id,title,title_source,created_at,task_id,input_published,cwd)
              VALUES('session_11111111111111111111111111111111','Local','human',1,?1,0,'/repo')", WAVE, "agent_sessions.task_id"),
            ("INSERT INTO task_creation_intents(task_id,repository_id,title,description)
              VALUES(?1,'repo_11111111111111111111111111111111','Local','')", WAVE, "task_creation_intents.task_id"),
            ("INSERT INTO creation_receipts(request_id,task_id,kind,fingerprint,run,milestone,created_at,updated_at)
              VALUES('local',?1,'task','hash',1,'local',1,1)", ROOT, "creation receipt"),
            ("INSERT INTO task_events(id,task_id,kind_json,created_at) VALUES(42,?1,'{}',7)", ROOT, "task_events.task_id"),
            ("INSERT INTO plan_unsent(repo,owner_table,owner_id,field) VALUES('/repo','tasks',?1,'task_title')", WAVE, "unsent Task edits"),
            ("UPDATE plan_changes SET repo='/other' WHERE owner_table='tasks' AND owner_id=?1", ROOT, "changefeed entry in another repository"),
            ("INSERT INTO plan_outgoing(repository_id,hub_id,seq,page) VALUES(?1,'hub',1,'{')", ROOT, "unreadable staged upload"),
            (r#"INSERT INTO plan_outgoing(repository_id,hub_id,seq,page)
              VALUES('repo_11111111111111111111111111111111','hub',1,json_object(
                  'records',json_array(json_object('kind','task','id',?1,'fields',json('[]'))),'next',NULL))"#,
             WAVE, "staged upload"),
            (r#"INSERT INTO plan_outgoing(repository_id,hub_id,seq,page)
              VALUES('repo_11111111111111111111111111111111','hub',1,json_object(
                  'records',json('[]'),'next',json_array('tasks',?1)))"#,
             WAVE, "staged upload"),
        ] {
            let mut conn = Connection::open_in_memory().unwrap();
            rusqlite::backup::Backup::new(&source, &mut conn)
                .unwrap()
                .run_to_completion(128, std::time::Duration::ZERO, None)
                .unwrap();
            conn.execute(change, [id]).unwrap_or_else(|error| panic!("{reason} fixture: {error}"));
            let error = apply_sqlite_preview(&build(), &conn, &observers()).unwrap_err().to_string();
            assert!(error.contains(id) && error.contains(reason), "{error}");
            assert!(error.contains("The store is unchanged"), "{error}");
            assert_eq!(scalar::<i64>(&conn, "SELECT count(*) FROM tasks WHERE issue_title LIKE 'Imported %'"), 2);
            assert_eq!(scalar::<i64>(&conn, "SELECT count(*) FROM plan_changes WHERE seq IN (10,11)"), 2);
            assert_eq!(scalar::<i64>(&conn, "SELECT seen_seq FROM plan_carriers WHERE repo='/repo' AND carrier='hub'"), 25642);
            assert_eq!(scalar::<i64>(&conn, "SELECT count(*) FROM pragma_table_info('plan_carriers') WHERE name='replay_before_upload'"), 0);
        }
    }

    #[test]
    fn unaffected_store_translates_its_cursor_without_gating_uploads() {
        let conn = Connection::open_in_memory().unwrap();
        seed(&conn, false);
        conn.execute(
            "INSERT INTO plan_carriers(repo,carrier,peer,seen_seq,bootstrapped) VALUES('/repo','hub','hub',31,1)",
            [],
        ).unwrap();
        apply_sqlite_preview(&build(), &conn, &observers()).unwrap();
        let carrier = "SELECT seen_seq FROM plan_carriers WHERE repo='/repo' AND carrier='hub' AND bootstrapped=1 AND replay_before_upload=0";
        assert_eq!(scalar::<i64>(&conn, carrier), 63);
    }

    #[test]
    fn quick_check_rolls_back_a_repair_when_the_upgraded_store_is_invalid() {
        let conn = Connection::open_in_memory().unwrap();
        seed(&conn, true);
        conn.execute_batch(
            "PRAGMA ignore_check_constraints=ON;
             UPDATE tasks SET planning_rank=-1 WHERE id='task_11111111111111111111111111111111';
             PRAGMA ignore_check_constraints=OFF;",
        )
        .unwrap();

        let error = apply_sqlite_preview(&build(), &conn, &observers())
            .unwrap_err()
            .to_string();
        assert!(error.contains("SQLite quick_check"), "{error}");
        assert_eq!(
            scalar::<i64>(
                &conn,
                "SELECT count(*) FROM tasks WHERE issue_title LIKE 'Imported %'"
            ),
            2
        );
        assert_eq!(
            scalar::<i64>(
                &conn,
                "SELECT seen_seq FROM plan_carriers WHERE repo='/repo' AND carrier='hub'"
            ),
            25642
        );
    }
}
