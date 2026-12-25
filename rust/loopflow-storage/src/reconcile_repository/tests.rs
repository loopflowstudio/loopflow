use std::path::PathBuf;

use super::*;
use crate::migration_runner;
use tempfile::TempDir;

const SOURCE: &str = "repo_019a4f2c110070008000000000000002";
const TARGET: &str = "repo_0199a2f1000070008000000000000001";
const SHARED: &str = "task_019a4f2c110070008000000000000003";
const LOCAL: &str = "task_019a4f2c110070008000000000000004";

struct Pair {
    _dir: TempDir,
    db: PathBuf,
    peer: PathBuf,
    backup: PathBuf,
    machine: PathBuf,
    source: RepositoryId,
    target: RepositoryId,
}

impl Pair {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let pair = Self {
            db: dir.path().join("copy.db"),
            peer: dir.path().join("peer.db"),
            backup: dir.path().join("rollback.db"),
            machine: dir.path().join("machine.db"),
            _dir: dir,
            source: RepositoryId::parse(SOURCE).unwrap(),
            target: RepositoryId::parse(TARGET).unwrap(),
        };
        for (path, channel, repo) in [
            (&pair.db, SOURCE, "/checkout"),
            (&pair.peer, TARGET, "/other"),
        ] {
            crate::test_database::copy(path).unwrap();
            let db = Connection::open(path).unwrap();
            db.execute(
                "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,?2,1)",
                [channel, repo],
            )
            .unwrap();
            db.execute(
                "INSERT INTO tasks(id,repository_id,issue_identifier,created_at,short_name)
                        VALUES(?1,?2,'shared',1,'wave')",
                [SHARED, channel],
            )
            .unwrap();
        }
        pair.local(&format!(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('{TARGET}','/checkout',0);
             INSERT INTO tasks(id,repository_id,issue_identifier,created_at,parent_task_id,issue_description)
                VALUES('{LOCAL}','{SOURCE}','local',2,'{SHARED}','authored');
             INSERT INTO task_creation_intents(task_id,repository_id,title,description,parent_task_id)
                VALUES('{LOCAL}','{SOURCE}','title','brief','{SHARED}');
             INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,created_at,updated_at)
                VALUES('link_1','{SOURCE}','{SHARED}','tracker','linear','issue','ext',1,2);
             INSERT INTO workspaces(work_id,repo_id,path,ended_at)
                VALUES('{LOCAL}','{SOURCE}','/checkout/branch',NULL),
                      (NULL,'{SOURCE}','/checkout/reserved',NULL),
                      (NULL,'{SOURCE}','/checkout/ended',42);
             INSERT INTO task_comments(id,task_id,body,author) VALUES('comment','{LOCAL}','body','{{}}');
             INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at)
                VALUES('memory','/checkout','wave','{SHARED}','memo','stub',1,2);
             INSERT INTO work_settings(work_id,key,value_json,updated_at) VALUES('{LOCAL}','yolo','true',2);
             INSERT INTO plan_changes(repo,owner_table,owner_id)
                VALUES('/checkout','tasks','{SOURCE}'),('/checkout','tasks','{SHARED}');
             INSERT INTO plan_received VALUES('{TARGET}','sender',41,'[]');"
        ));
        pair
    }

    fn local(&self, sql: &str) {
        Connection::open(&self.db)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    fn peer(&self, sql: &str) {
        Connection::open(&self.peer)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    fn options(&self) -> ReconcileOptions<'_> {
        ReconcileOptions {
            db: &self.db,
            peer_db: Some(&self.peer),
            backup: Some(&self.backup),
            from: &self.source,
            to: &self.target,
            dry_run: false,
            preserve_spoke_abandonment: &[],
        }
    }

    fn run(&self) -> Result<ReconcileReport> {
        reconcile_repository(&self.options(), &self.machine)
    }

    fn select_target(&self) {
        self.local(&format!(
            "UPDATE repository_plans SET selected=0 WHERE id='{SOURCE}';
                            UPDATE repository_plans SET selected=1 WHERE id='{TARGET}';"
        ));
    }
}

fn exists(db: &Connection, sql: &str) -> bool {
    db.prepare(sql).unwrap().exists([]).unwrap()
}

#[test]
fn hub_republishes_every_moved_owner_and_keeps_a_reusable_rollback_file() {
    let pair = Pair::new();
    let db = Connection::open(&pair.db).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    db.execute(
        "UPDATE tasks SET remote_url='https://example.test/project' WHERE id=?1",
        [SOURCE],
    )
    .unwrap();
    let before = crate::migration_schema::product_schema(&db).unwrap();
    let preview = reconcile_repository(
        &ReconcileOptions {
            dry_run: true,
            ..pair.options()
        },
        &pair.machine,
    )
    .unwrap();
    assert!(!pair.backup.exists());
    assert!(exists(
        &db,
        &format!("SELECT 1 FROM repository_plans WHERE id='{SOURCE}' AND selected=1")
    ));
    let result = pair.run().unwrap();
    assert_eq!(preview, result);
    assert!(!result.spoke);
    assert_eq!(
        result.movement.unwrap(),
        Movement {
            proof: ProofSummary {
                shared: 1,
                local_only: 1
            },
            work_links: 1,
            workspaces: 3,
            task_creation_intents: 1,
            published: 7,
            abandonments: 0,
        }
    );
    assert_eq!(
        before,
        crate::migration_schema::product_schema(&db).unwrap()
    );
    for sql in [
        format!("SELECT 1 FROM tasks WHERE id='{LOCAL}' AND sync_channel='{TARGET}' AND parent_task_id='{SHARED}' AND issue_description='authored'"),
        format!("SELECT 1 FROM tasks WHERE id='{SHARED}' AND parent_task_id='{TARGET}'"),
        format!("SELECT 1 FROM tasks WHERE id='{TARGET}' AND remote_url='https://example.test/project'"),
        format!("SELECT 1 FROM workspaces WHERE repo_id='{TARGET}' AND work_id='{LOCAL}' AND path='/checkout/branch'"),
        format!("SELECT 1 FROM workspaces WHERE repo_id='{TARGET}' AND work_id IS NULL AND path='/checkout/reserved' AND ended_at IS NULL"),
        format!("SELECT 1 FROM workspaces WHERE repo_id='{TARGET}' AND work_id IS NULL AND path='/checkout/ended' AND ended_at=42"),
        format!("SELECT 1 FROM task_creation_intents WHERE repository_id='{TARGET}' AND task_id='{LOCAL}' AND description='brief'"),
        format!("SELECT 1 FROM work_links WHERE repo_id='{TARGET}' AND work_id='{SHARED}' AND external_id='ext'"),
        format!("SELECT 1 FROM plan_received WHERE repository_id='{TARGET}' AND seq=41 AND not_taken='[]'"),
        format!("SELECT 1 FROM plan_changes WHERE owner_table='work_settings' AND owner_id='{LOCAL}:yolo'"),
        "SELECT 1 WHERE (SELECT count(*) FROM plan_changes WHERE seq>2)=7".into(),
        "SELECT 1 WHERE NOT EXISTS(SELECT 1 FROM plan_unsent)".into(),
    ] {
        assert!(exists(&db,&sql),"{sql}");
    }
    for column in ["repository_id", "sync_channel"] {
        assert!(db
            .execute(
                &format!("UPDATE tasks SET {column}=?1 WHERE id=?2"),
                [SOURCE, SHARED]
            )
            .is_err());
    }
    let again = reconcile_repository(
        &ReconcileOptions {
            peer_db: None,
            ..pair.options()
        },
        &pair.machine,
    )
    .unwrap();
    assert!(again.movement.is_none());
    let restored = Connection::open(&pair.backup).unwrap();
    assert!(exists(
        &restored,
        &format!("SELECT 1 FROM tasks WHERE id='{SOURCE}' AND remote_url IS NOT NULL")
    ));
    assert!(exists(
        &restored,
        &format!("SELECT 1 FROM tasks WHERE sync_channel='{SOURCE}' AND id='{LOCAL}'")
    ));
    assert_eq!(
        before,
        crate::migration_schema::product_schema(&restored).unwrap()
    );
}

const CARRIER: &str = "INSERT INTO plan_carriers(repo,carrier,peer,seen_seq,bootstrapped)
                    VALUES('/checkout','hub','hub',800,1)";

#[test]
fn spoke_queues_whole_records_without_disturbing_an_inflight_page_or_newer_edits() {
    let pair = Pair::new();
    pair.local(CARRIER);
    assert_eq!(pair.run(), Err(ReconcileError::SpokeSelectsSource));
    pair.select_target();
    pair.local(&format!(
        "INSERT INTO plan_outgoing VALUES('{TARGET}','hub',3,'pending');
         INSERT INTO plan_unsent VALUES('/checkout','tasks','{LOCAL}','title'),
                                       ('/checkout','tasks','{TARGET}','description');"
    ));
    let report = pair.run().unwrap();
    assert!(report.spoke);
    assert_eq!(report.movement.unwrap().published, 6);
    let db = Connection::open(&pair.db).unwrap();
    assert!(exists(&db,"SELECT 1 FROM plan_carriers WHERE seen_seq=800 AND bootstrapped=1 AND replay_before_upload=0"));
    assert!(exists(&db,&format!("SELECT 1 FROM plan_outgoing WHERE repository_id='{TARGET}' AND seq=3 AND page='pending'")));
    assert!(exists(
        &db,
        "SELECT 1 WHERE (SELECT count(*) FROM plan_unsent WHERE field='')=6"
    ));
    assert!(exists(
        &db,
        &format!("SELECT 1 FROM plan_unsent WHERE owner_id='{LOCAL}' AND field='title'")
    ));
    assert!(exists(
        &db,
        &format!("SELECT 1 FROM plan_unsent WHERE owner_id='{TARGET}' AND field='description'")
    ));
    assert!(pair.run().unwrap().movement.is_none());
}

#[test]
fn spoke_refuses_to_upload_a_missing_end_or_reason_over_hub_evidence() {
    let pair = Pair::new();
    pair.local(CARRIER);
    pair.select_target();
    pair.peer(&format!(
        "UPDATE tasks SET abandoned_at=42,abandon_reason='keep' WHERE id='{SHARED}'"
    ));
    for update in [
        "abandoned_at=NULL",
        "abandoned_at=42",
        "abandoned_at=43,abandon_reason='keep'",
    ] {
        pair.local(&format!("UPDATE tasks SET {update} WHERE id='{SHARED}'"));
        assert!(matches!(
            pair.run(),
            Err(ReconcileError::Conflict {
                table: "tasks",
                count: 1,
                ..
            })
        ));
        assert!(!pair.backup.exists());
    }
    pair.local(&format!(
        "UPDATE tasks SET abandoned_at=42 WHERE id='{SHARED}'"
    ));
    assert!(pair.run().unwrap().spoke);
}

#[test]
fn retained_source_moves_without_switching_a_hub_or_overwriting_a_backup() {
    let pair = Pair::new();
    pair.select_target();
    pair.local("PRAGMA journal_mode=DELETE;");
    std::fs::write(&pair.backup, b"keep").unwrap();
    assert_eq!(pair.run(), Err(ReconcileError::Backup));
    assert_eq!(std::fs::read(&pair.backup).unwrap(), b"keep");
    let report = reconcile_repository(
        &ReconcileOptions {
            backup: None,
            ..pair.options()
        },
        &pair.machine,
    )
    .unwrap();
    assert!(report.movement.is_some());
    assert!(pair.db.with_file_name("copy.db.pre-reconcile").exists());
    pair.local(&format!(
        "INSERT INTO plan_unsent VALUES('/checkout','tasks','{SOURCE}','description')"
    ));
    assert_eq!(
        pair.run(),
        Err(ReconcileError::Verification("empty source locator"))
    );
}

#[test]
fn no_project_path_or_remote_substitutes_for_shared_work() {
    let pair = Pair::new();
    assert_eq!(
        reconcile_repository(
            &ReconcileOptions {
                peer_db: None,
                ..pair.options()
            },
            &pair.machine
        ),
        Err(ReconcileError::InsufficientProof)
    );
    pair.peer("DELETE FROM tasks WHERE short_name='wave'");
    let project="
        INSERT INTO waves(id,name,repo,created_at) VALUES('wave','name','/checkout',1);
        INSERT INTO projects(id,wave_id,created_at) VALUES('proj_019a4f2c110070008000000000000005','wave',1);
        UPDATE tasks SET remote_url='https://example.test/project' WHERE id=sync_channel;";
    pair.local(project);
    pair.peer(&format!(
        "UPDATE repository_plans SET repo='/checkout'; {project}"
    ));
    pair.local(&format!(
        "UPDATE tasks SET project_id='proj_019a4f2c110070008000000000000005' WHERE id='{LOCAL}'"
    ));
    pair.peer(&format!(
        "INSERT INTO tasks(id,repository_id,project_id,issue_identifier,created_at)
            VALUES('independent','{TARGET}','proj_019a4f2c110070008000000000000005','independent',1);"));
    assert_eq!(pair.run(), Err(ReconcileError::InsufficientProof));
    assert!(!pair.backup.exists());
}

#[test]
fn ambiguous_peer_rejects_even_with_other_shared_work() {
    for (sql, table) in [
        (format!("INSERT INTO tasks(id,issue_identifier,created_at) VALUES('{LOCAL}','personal',1)"),"tasks"),
        (format!("INSERT INTO repository_plans(id,repo,selected) VALUES('third','/third',1);
                  INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES('{LOCAL}','third','other',1)"),"tasks"),
        (format!("UPDATE tasks SET short_name='renamed' WHERE id='{SHARED}';
                  INSERT INTO tasks(id,repository_id,short_name,issue_identifier,created_at)
                       VALUES('other','{TARGET}','WAVE','other',1)"),"tasks"),
        (format!("INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,created_at,updated_at)
                   VALUES('other','{TARGET}','{TARGET}','tracker','linear','issue','ext',1,2)"),"work_links"),
    ] {
        let pair = Pair::new();
        pair.peer(&sql);
        assert_conflict(&pair, table);
    }
    let pair = Pair::new();
    pair.peer("UPDATE repository_plans SET selected=0");
    assert_eq!(pair.run(), Err(ReconcileError::InsufficientProof));
}

fn assert_conflict(pair: &Pair, expected: &str) {
    let error = pair.run().unwrap_err();
    assert!(
        matches!(error,ReconcileError::Conflict{table,count:1,..} if table==expected),
        "{expected}: {error}"
    );
    assert!(!pair.backup.exists());
    assert!(exists(
        &Connection::open(&pair.db).unwrap(),
        &format!("SELECT 1 FROM tasks WHERE id='{SHARED}' AND sync_channel='{SOURCE}'")
    ));
}

#[test]
fn unsafe_root_state_channels_and_collisions_stop_before_backup() {
    for (table, sql) in [
        ("plan_received", format!("INSERT INTO plan_received VALUES('{SOURCE}','sender',2,'[]')")),
        ("plan_outgoing", format!("INSERT INTO plan_outgoing VALUES('{SOURCE}','hub',1,'page')")),
        ("creation_dispatches", format!("INSERT INTO creation_dispatches VALUES('id','hash','dest','{SOURCE}','{LOCAL}')")),
        ("legacy_wave_imports", format!("INSERT INTO legacy_wave_imports VALUES('{SOURCE}','file','{SHARED}'),('{TARGET}','file','{TARGET}')")),
        ("rental_repositories", format!("INSERT INTO rentals(id,ondemand,provider,provider_name,by_hand,hardware,usd_per_hour,cap_usd,deadline,state,created_at)
             VALUES('rent_1','pool','test','test',1,'{{}}','0','0',0,'ended',0);
             INSERT INTO rental_repositories VALUES('rent_1','{SOURCE}')")),
        ("tasks", format!("UPDATE tasks SET issue_description='private' WHERE id='{SOURCE}'")),
        ("tasks", format!("UPDATE tasks SET parent_task_id='{TARGET}' WHERE id='{SOURCE}'")),
        ("local_work_settings", format!("INSERT INTO local_work_settings VALUES('{SOURCE}','key','true')")),
        ("task_comments", format!("INSERT INTO task_comments(id,task_id,body,author) VALUES('new','{SOURCE}','private','{{}}')")),
        ("usage_daily_rollups", format!("INSERT INTO usage_daily_rollups(machine_id,day,work_id,skill,agent,turn_count,priced_turns,metered_turns,input_tokens,cached_input_tokens,cache_write_tokens,output_tokens,reasoning_tokens,updated_at)
              VALUES('here','day','{SOURCE}','test','test',0,0,0,0,0,0,0,0,1)")),
        ("usage_hourly_rollups", format!("INSERT INTO usage_hourly_rollups(machine_id,hour,work_id,skill,agent,turn_count,priced_turns,metered_turns,input_tokens,cached_input_tokens,cache_write_tokens,output_tokens,reasoning_tokens,updated_at)
              VALUES('here','hour','{SOURCE}','test','test',0,0,0,0,0,0,0,0,1)")),
        ("tasks", format!("INSERT INTO tasks(id,repository_id,issue_identifier,created_at,short_name) VALUES('other','{TARGET}','other',1,'WAVE')")),
        ("workspaces", format!("INSERT INTO workspaces(work_id,repo_id,path) VALUES('{LOCAL}','{TARGET}','/elsewhere')")),
        ("workspaces", format!("UPDATE workspaces SET work_id='{TARGET}' WHERE ended_at IS NOT NULL")),
        ("work_links", format!("UPDATE work_links SET repo_id='{TARGET}'")),
        ("tasks", format!("UPDATE tasks SET parent_task_id='{}' WHERE id='{LOCAL}'",loopflow_model::id::WorkId::PERSONAL_ROOT_ID)),
        ("tasks", format!("UPDATE tasks SET superseded_by_id='{SOURCE}' WHERE id='{LOCAL}'")),
        ("plan_changes", format!("UPDATE plan_changes SET repo='/elsewhere' WHERE owner_id='{SHARED}'")),
        ("plan_unsent", format!("INSERT INTO plan_unsent VALUES('/elsewhere','tasks','{LOCAL}','title')")),
        ("work_memories","UPDATE work_memories SET repo='/elsewhere'".to_owned()),
    ] {
        let pair = Pair::new();
        pair.local(&sql);
        assert_conflict(&pair, table);
    }
}

#[test]
fn external_key_collisions_cover_each_tracker() {
    for provider in ["linear", "asana"] {
        let pair = Pair::new();
        pair.local(&format!(
            "UPDATE work_links SET provider='{provider}';
             INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,created_at,updated_at)
              VALUES('other','{TARGET}','{TARGET}','tracker','{provider}','issue','ext',1,2)"
        ));
        assert_conflict(&pair, "work_links");
    }
}

#[test]
fn invalid_mapping_schema_and_protocol_do_not_write() {
    let pair = Pair::new();
    for target in [&pair.source, &RepositoryId::new()] {
        assert_eq!(
            reconcile_repository(
                &ReconcileOptions {
                    to: target,
                    ..pair.options()
                },
                &pair.machine
            ),
            Err(ReconcileError::Mapping)
        );
    }
    pair.local(&format!(
        "UPDATE repository_plans SET repo='/elsewhere/checkout' WHERE id='{TARGET}'"
    ));
    assert_eq!(pair.run(), Err(ReconcileError::Mapping));
    for sql in [
        "UPDATE plan_epoch SET protocol_version=protocol_version+1",
        "DROP TRIGGER task_repository_is_fixed",
        "DROP TRIGGER task_sync_channel_is_fixed",
    ] {
        let pair = Pair::new();
        pair.local(sql);
        assert_eq!(pair.run(), Err(ReconcileError::Schema));
        assert!(!pair.backup.exists());
    }
}

#[test]
fn refuses_the_machine_inode_before_opening_and_a_busy_copy_without_waiting() {
    let pair = Pair::new();
    std::fs::hard_link(&pair.db, &pair.machine).unwrap();
    assert_eq!(pair.run(), Err(ReconcileError::OwnStore));
    let pair = Pair::new();
    let writer = Connection::open(&pair.db).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(pair.run(), Err(ReconcileError::Busy));
    assert!(!pair.backup.exists());
}

#[test]
fn failure_during_publication_rolls_back_the_move_and_restores_guards() {
    let pair = Pair::new();
    // Exhaust AUTOINCREMENT so the first publication fails after the move.
    pair.local("UPDATE sqlite_sequence SET seq=9223372036854775807 WHERE name='plan_changes'");
    assert_eq!(pair.run(), Err(ReconcileError::Database));
    assert!(pair.backup.exists());
    let db = Connection::open(&pair.db).unwrap();
    assert!(exists(&db,&format!("SELECT 1 FROM tasks WHERE sync_channel='{SOURCE}' AND id='{SHARED}' AND parent_task_id='{SOURCE}'")));
    assert!(exists(
        &db,
        &format!("SELECT 1 FROM repository_plans WHERE id='{SOURCE}' AND selected=1")
    ));
    assert!(exists(
        &db,
        &format!("SELECT 1 FROM work_links WHERE repo_id='{SOURCE}'")
    ));
    assert!(migration_runner::current_schema(&db).unwrap());
}

#[test]
fn a_missing_sqlite_sidecar_is_not_a_safe_rollback_path() {
    let pair = Pair::new();
    let path = pair.machine.with_file_name("machine.db-wal");
    let options = ReconcileOptions {
        backup: Some(&path),
        ..pair.options()
    };
    assert_eq!(
        reconcile_repository(&options, &pair.machine),
        Err(ReconcileError::Backup)
    );
    assert!(!path.exists());
}

#[test]
fn misplaced_creation_intent_keeps_the_original_mapping() {
    let pair = Pair::new();
    pair.local("INSERT INTO waves(id,name,repo,created_at) VALUES('wave','name','/other',1);
        INSERT INTO projects(id,wave_id,created_at) VALUES('proj_019a4f2c110070008000000000000005','wave',1);
        UPDATE task_creation_intents SET project_id='proj_019a4f2c110070008000000000000005'");
    assert_conflict(&pair, "task_creation_intents");
}

#[test]
fn spoke_move_requires_idle_target_differences_to_be_resolved_or_queued() {
    let pair = Pair::new();
    pair.local(CARRIER);
    pair.select_target();
    let sibling = format!(
        "INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
         VALUES('sibling','{TARGET}','sibling',1);
         INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,created_at,updated_at)
         VALUES('link_sibling','{TARGET}','sibling','docs','notion','page','doc',1,1)"
    );
    pair.local(&sibling);
    pair.peer(&sibling);
    pair.local("UPDATE tasks SET abandoned_at=51 WHERE id='sibling'");
    assert_conflict(&pair, "tasks");
    pair.local(
        "INSERT INTO plan_unsent VALUES('/checkout','tasks','sibling','ended_at');
        UPDATE work_links SET external_url='https://example.test/doc' WHERE id='link_sibling'",
    );
    assert_conflict(&pair, "work_links");
    pair.peer(
        "UPDATE work_links SET external_url='https://example.test/other' WHERE id='link_sibling'",
    );
    assert_conflict(&pair, "work_links");
    pair.local(
        "INSERT INTO plan_unsent VALUES('/checkout','work_links','link_sibling','external_url')",
    );
    assert!(pair.run().unwrap().spoke);
}
