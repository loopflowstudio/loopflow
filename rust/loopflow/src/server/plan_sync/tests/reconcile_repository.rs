use super::{
    apply_here, changes_here, exchange, opening, Connection, MachineId, Path, PlanApplyRequest,
    PlanField, RepositoryId, Result, SqliteStore, SyncScope, TestHub, WorkId, BUDGET,
};
use loopflow_storage::reconcile_repository::{
    reconcile_repository, reoffer_spoke_fields, FieldReport, ReconcileOptions,
};
use loopflow_storage::sqlite::plan_carriers::NotTaken;
use loopflow_storage::test_fixture;

#[derive(Clone, Copy, PartialEq)]
enum Diverged {
    Hub,
    Spoke,
}

struct Pair {
    repo: String,
    diverged: Diverged,
    hub: SqliteStore,
    spoke: SqliteStore,
    hub_id: MachineId,
    source: RepositoryId,
    target: RepositoryId,
    wave: WorkId,
    shared: WorkId,
    canonical: WorkId,
}

fn bind(store: &SqliteStore, repo: &str, id: &RepositoryId) -> Result<()> {
    let registration = store.repository_registration(repo)?;
    assert!(store.register_repository(repo, &registration, id, true, None)?);
    Ok(())
}

fn reoffer(
    hub: &Path,
    spoke: &Path,
    source: &RepositoryId,
    target: &RepositoryId,
) -> Result<FieldReport> {
    let options = ReconcileOptions {
        db: spoke,
        peer_db: Some(hub),
        from: source,
        to: target,
        backup: None,
        dry_run: false,
        preserve_spoke_abandonment: &[],
    };
    Ok(reoffer_spoke_fields(
        &options,
        &hub.with_added_extension("pre-reconcile"),
        &[],
        &spoke.with_file_name("machine.db"),
    )?)
}

impl Pair {
    fn new(dir: &Path, diverged: Diverged) -> Result<Self> {
        let hub = opening::open_ephemeral(&dir.join("hub/loopflow.db"))?;
        let spoke = opening::open_ephemeral(&dir.join("spoke/loopflow.db"))?;
        let hub_id = hub.saved_local_machine()?.id;
        let checkout = dir.join("repo");
        std::fs::create_dir(&checkout)?;
        let repo = checkout.to_str().unwrap();
        let target = test_fixture::repository(&hub, repo);
        test_fixture::bind_repository(&spoke, repo, &target);
        let source = RepositoryId::new();
        let canonical = WorkId::new();
        let wave = WorkId::new();
        let shared = WorkId::new();
        let local = WorkId::new();

        for (side, store) in [(Diverged::Hub, &hub), (Diverged::Spoke, &spoke)] {
            // One Task already on the canonical channel, and a Wave and
            // child stamped with different repository IDs across Machines.
            store.save_work(
                &canonical,
                &[
                    PlanField::Parent(Some(WorkId::from(&target))),
                    PlanField::Title(Some("Canonical".into())),
                ],
                None,
            )?;
            let root = if side == diverged {
                bind(store, repo, &source)?;
                &source
            } else {
                &target
            };
            store.save_work(
                &wave,
                &[
                    PlanField::Parent(Some(WorkId::from(root))),
                    PlanField::ShortName(Some("shared".into())),
                    PlanField::Title(Some("Shared wave".into())),
                ],
                None,
            )?;
            store.save_work(
                &shared,
                &[
                    PlanField::Parent(Some(wave.clone())),
                    PlanField::Title(Some("Shared child".into())),
                ],
                None,
            )?;
            if side != diverged {
                continue;
            }

            store.save_work(
                &local,
                &[
                    PlanField::Parent(Some(wave.clone())),
                    PlanField::Title(Some("Only on one Machine".into())),
                ],
                None,
            )?;
            store.add_memory(&wave, "Remember this", "cli")?;
            let db = Connection::open(store.path().unwrap())?;
            db.execute_batch(&format!(
                r#"INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,created_at,updated_at)
                   VALUES('link_{shared}','{source}','{shared}','tracker','linear','issue','linear-id',1,2),
                         ('link_{local}','{source}','{local}','tracker','asana','task','1234',1,2);
                   INSERT INTO task_comments(id,task_id,body,author)
                   VALUES('5678','{local}','Keep this comment','{{"kind":"integration"}}');
                   INSERT INTO work_settings(work_id,key,value_json,updated_at) VALUES('{local}','yolo','true',1);"#
            ))?;
            db.execute(
                "INSERT INTO workspaces(work_id,repo_id,path) VALUES(?1,?2,?3)",
                rusqlite::params![local.as_str(), source.as_str(), format!("{repo}/branch")],
            )?;
            db.execute(
                "INSERT INTO plan_changes(repo,owner_table,owner_id)
                 VALUES(?1,'work_links','link_'||?2),(?1,'work_links','link_'||?3),
                       (?1,'task_comments','5678'),(?1,'work_settings',?3||':yolo')",
                [repo, shared.as_str(), local.as_str()],
            )?;
            if side == Diverged::Spoke {
                bind(store, repo, &target)?;
            }
        }

        // Simulate migration with a cursor already past the stranded records.
        // A full bootstrap would hide a failure to republish them.
        spoke.select_carrier(
            repo,
            &SyncScope::repository(target.clone()),
            hub_id.as_str(),
        )?;
        Connection::open(spoke.path().unwrap())?.execute(
            "UPDATE plan_carriers SET bootstrapped=1,seen_seq=?1 WHERE repo=?2 AND carrier='hub'",
            rusqlite::params![hub.plan_change_sequence()?, repo],
        )?;
        Ok(Self {
            repo: repo.to_owned(),
            diverged,
            hub,
            spoke,
            hub_id,
            source,
            target,
            wave,
            shared,
            canonical,
        })
    }

    fn repair(mut self, expected_fields: Option<FieldReport>) -> Result<Self> {
        let seen = self.seen()?;
        let hub = self.hub.path().unwrap();
        let spoke = self.spoke.path().unwrap();
        drop((self.hub, self.spoke));
        let (db, peer) = match self.diverged {
            Diverged::Hub => (&hub, &spoke),
            Diverged::Spoke => (&spoke, &hub),
        };
        let report = reconcile_repository(
            &ReconcileOptions {
                db,
                from: &self.source,
                to: &self.target,
                peer_db: Some(peer),
                backup: None,
                dry_run: false,
                preserve_spoke_abandonment: &[],
            },
            &db.with_file_name("machine.db"),
        )?;
        assert_eq!(report.spoke, self.diverged == Diverged::Spoke);
        if let Some(expected) = expected_fields {
            let offer = || reoffer(&hub, &spoke, &self.source, &self.target);
            assert_eq!(offer()?, expected);
            assert_eq!(offer()?, FieldReport::default());
        }
        self.hub = opening::open_ephemeral(&hub)?;
        self.spoke = opening::open_ephemeral(&spoke)?;
        assert_eq!(self.seen()?, seen);
        Ok(self)
    }

    fn stage(&self) -> Result<PlanApplyRequest> {
        Ok(self
            .spoke
            .stage_plan_upload(
                &self.repo,
                &SyncScope::repository(self.target.clone()),
                self.hub_id.as_str(),
                None,
                BUDGET,
            )?
            .unwrap()
            .0)
    }

    fn unsent(&self) -> Result<usize> {
        Ok(self
            .spoke
            .plan_unsent(&self.repo, self.hub_id.as_str(), 10)?
            .count)
    }

    fn seen(&self) -> Result<i64> {
        let held = self.spoke.plan_carrier(&self.repo)?.unwrap();
        assert!(held.may_upload());
        Ok(held.seen_seq.unwrap())
    }

    fn round(&self) -> Result<(usize, usize)> {
        let before = self.seen()?;
        let mut client = TestHub::new(&self.hub, changes_here);
        let result = exchange(&self.spoke, &self.repo, &self.hub_id, &mut client);
        assert!(self.seen()? >= before);
        result?;
        Ok((client.uploaded, client.downloaded))
    }

    fn assert_idle(&self) -> Result<()> {
        assert_eq!(self.round()?, (0, 0));
        assert_eq!(self.unsent()?, 0);
        assert_eq!(
            self.spoke.plan_carrier(&self.repo)?.unwrap().not_taken,
            None
        );
        Ok(())
    }

    fn assert_converged(&self) -> Result<()> {
        // Compare stored records directly. The carrier itself can silently
        // skip records whose owner belongs to an unselected repository.
        let db = Connection::open(self.hub.path().unwrap())?;
        db.execute(
            "ATTACH DATABASE ?1 AS spoke",
            [self.spoke.path().unwrap().to_str().unwrap()],
        )?;
        for (expected, query) in [
            (5, "SELECT id,parent_task_id,short_name,issue_title,issue_description FROM db.tasks
                 WHERE repository_id=?1 AND sync_channel=?1"),
            (2, "SELECT id,work_id,domain,provider,external_kind,external_id,unlinked_at FROM db.work_links WHERE repo_id=?1"),
            (1, "SELECT id,task_id,body,author FROM db.task_comments WHERE task_id IN (SELECT id FROM db.tasks WHERE sync_channel=?1)"),
            (1, "SELECT id,owner_id,body,source FROM db.work_memories WHERE owner_id IN (SELECT id FROM db.tasks WHERE sync_channel=?1)"),
            (1, "SELECT work_id,key,value_json FROM db.work_settings WHERE work_id IN (SELECT id FROM db.tasks WHERE sync_channel=?1)"),
        ] {
            let hub = query.replace("db.", "main.");
            let spoke = query.replace("db.", "spoke.");
            let target = [self.target.as_str()];
            let count: usize = db.query_row(&format!("SELECT count(*) FROM ({hub})"), target, |r| r.get(0))?;
            assert_eq!(count, expected, "{query}");
            for diff in [format!("{hub} EXCEPT {spoke}"), format!("{spoke} EXCEPT {hub}")] {
                assert!(!db.prepare(&diff)?.exists(target)?, "{diff}");
            }
        }
        Ok(())
    }
}

#[test]
fn apply_reads_tracker_settings_from_the_hub_home() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pair = Pair::new(dir.path(), Diverged::Hub)?;
    bind(&pair.hub, &pair.repo, &pair.target)?;
    pair.spoke.save_work(
        &pair.canonical,
        &[PlanField::Title(Some("In flight".into()))],
        None,
    )?;
    let request = pair.stage()?;

    let ambient = tempfile::tempdir()?;
    std::fs::write(ambient.path().join("config.yaml"), "tracker: [")?;
    let _lock = loopflow_execution::journal::test_env_lock();
    let _home = loopflow_execution::config::environment::EnvVarGuard::set(
        "LF_HOME",
        ambient.path().to_str().unwrap(),
    );
    assert!(apply_here(&pair.hub, &request)?.not_taken.is_empty());
    Ok(())
}

#[test]
fn rebinding_alone_refuses_shared_work_and_repair_converges_incrementally() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pair = Pair::new(dir.path(), Diverged::Hub)?;
    assert!(pair
        .round()
        .unwrap_err()
        .to_string()
        .contains("no longer bound"));
    bind(&pair.hub, &pair.repo, &pair.target)?;
    pair.spoke.save_work(
        &pair.shared,
        &[PlanField::Title(Some("From spoke".into()))],
        None,
    )?;
    let error = pair.round().unwrap_err();
    assert!(error
        .downcast_ref::<NotTaken>()
        .unwrap()
        .reason
        .contains("Work belongs to another repository"));
    assert_eq!(pair.unsent()?, 1);

    bind(&pair.hub, &pair.repo, &pair.source)?;
    let pair = pair.repair(None)?;
    let (up, down) = pair.round()?;
    assert!(up > 0 && down > 0);
    pair.round()?;
    pair.assert_idle()?;
    pair.assert_converged()?;
    assert_eq!(
        pair.hub.work_by_id(&pair.shared)?.unwrap().title,
        "From spoke"
    );
    pair.repair(None)?.assert_idle()
}

#[test]
fn lost_reply_preserves_an_accepted_page_and_concurrent_edits() -> Result<()> {
    lost_reply(false)
}

#[test]
fn lost_reply_preserves_a_refusal_until_the_next_upload() -> Result<()> {
    lost_reply(true)
}

fn lost_reply(refused: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pair = Pair::new(dir.path(), Diverged::Hub)?;
    bind(&pair.hub, &pair.repo, &pair.target)?;
    let task = if refused {
        pair.shared.clone()
    } else {
        pair.canonical.clone()
    };
    let mut fields = vec![PlanField::Title(Some("In flight".into()))];
    if !refused {
        fields.push(PlanField::Description(Some("In flight".into())));
    }
    pair.spoke.save_work(&task, &fields, None)?;
    let frozen = pair.stage()?;
    let receipt = apply_here(&pair.hub, &frozen)?;
    assert_eq!(receipt.not_taken.len(), usize::from(refused));
    // Lose the reply. Both writers save again before the spoke retries.
    pair.spoke
        .save_work(&task, &[PlanField::Title(Some("Newer".into()))], None)?;
    if refused {
        // Only the selected channel can edit its own Work.
        bind(&pair.hub, &pair.repo, &pair.source)?;
    }
    pair.hub.save_work(
        &task,
        &[PlanField::Description(Some("Hub edit".into()))],
        None,
    )?;
    let pair = pair.repair(None)?;
    assert_eq!(pair.stage()?, frozen);
    assert_eq!(apply_here(&pair.hub, &frozen)?, receipt);

    let retry = pair.round();
    if refused {
        assert_eq!(
            retry.unwrap_err().downcast_ref::<NotTaken>(),
            NotTaken::of(&receipt.not_taken).as_ref()
        );
    } else {
        retry?;
    }
    assert_eq!(pair.unsent()?, 1);
    assert_eq!(pair.spoke.work_by_id(&task)?.unwrap().title, "Newer");
    assert_eq!(pair.round()?.0, 1);
    pair.assert_idle()?;
    pair.assert_converged()?;
    for store in [&pair.hub, &pair.spoke] {
        let work = store.work_by_id(&task)?.unwrap();
        assert_eq!(work.title, "Newer");
        assert_eq!(work.description.as_deref(), Some("Hub edit"));
    }
    Ok(())
}

#[test]
fn spoke_queues_moved_work_behind_a_frozen_canonical_page() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pair = Pair::new(dir.path(), Diverged::Spoke)?;
    pair.spoke.save_work(
        &pair.canonical,
        &[PlanField::Title(Some("Pending".into()))],
        None,
    )?;
    let frozen = pair.stage()?;
    let pair = pair.repair(None)?;
    assert_eq!(pair.stage()?, frozen);
    assert_eq!(pair.round()?.0, 1);
    assert!(pair.round()?.0 > 0);
    pair.assert_idle()?;
    pair.assert_converged()?;
    assert_eq!(
        pair.hub.work_by_id(&pair.canonical)?.unwrap().title,
        "Pending"
    );
    Ok(())
}

#[test]
fn canonical_child_keeps_its_wave_and_end_behind_a_frozen_upload() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pair = Pair::new(dir.path(), Diverged::Hub)?;
    let hub = pair.hub.path().unwrap();
    let spoke = pair.spoke.path().unwrap();
    let child = pair.canonical.as_str();
    let wave = pair.wave.clone();
    // Before unification the Project named the right Wave. The hub could
    // only file this child under the root because the Wave had another ID.
    Connection::open(&hub)?.execute_batch(&format!(
        "INSERT INTO projects(id,wave_id,created_at) VALUES('proj_019a4f2c110070008000000000000005','{wave}',1);
         UPDATE tasks SET project_id='proj_019a4f2c110070008000000000000005' WHERE id='{child}';"
    ))?;
    Connection::open(&spoke)?.execute(
        "UPDATE tasks SET parent_task_id=?1,abandoned_at=42,abandon_reason='done' WHERE id=?2",
        [wave.as_str(), child],
    )?;
    pair.spoke.save_work(
        &pair.canonical,
        &[PlanField::Title(Some("In flight".into()))],
        None,
    )?;
    let frozen = pair.stage()?;
    pair.spoke.save_work(
        &pair.canonical,
        &[PlanField::Title(Some("Later".into()))],
        None,
    )?;
    let pair = pair.repair(Some(FieldReport {
        parents: 1,
        ends: 1,
        reasons: 1,
        cancellations: 0,
        link_urls: 0,
    }))?;
    assert_eq!(pair.stage()?, frozen);
    assert_eq!(pair.round()?.0, 1);
    assert_eq!(pair.round()?.0, 1);
    pair.assert_idle()?;
    pair.assert_converged()?;
    drop((pair.hub, pair.spoke));
    for path in [&hub, &spoke] {
        assert!(Connection::open(path)?
            .prepare(
                "SELECT 1 FROM tasks WHERE id=?1 AND parent_task_id=?2 AND issue_title='Later'
             AND abandoned_at=42 AND abandon_reason='done'"
            )?
            .exists([pair.canonical.as_str(), wave.as_str()])?);
    }
    let offer = || reoffer(&hub, &spoke, &pair.source, &pair.target);
    assert_eq!(offer()?, FieldReport::default());
    // A later clear on the hub must never be undone by old evidence.
    Connection::open(&hub)?.execute(
        "UPDATE tasks SET parent_task_id=?1,abandoned_at=NULL,abandon_reason=NULL WHERE id=?2",
        [pair.target.as_str(), pair.canonical.as_str()],
    )?;
    assert!(offer().is_err());
    assert!(!Connection::open(&spoke)?
        .prepare("SELECT 1 FROM plan_unsent")?
        .exists([])?);
    Ok(())
}

#[test]
fn retained_alias_keeps_ends_on_moved_work_and_the_frozen_upload() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pair = Pair::new(dir.path(), Diverged::Hub)?;
    bind(&pair.hub, &pair.repo, &pair.target)?;
    let hub = pair.hub.path().unwrap();
    let spoke = pair.spoke.path().unwrap();
    // The Wave changes roots. Its child keeps the same parent. The frozen
    // title edit also brings back a complete copy of the canonical row.
    Connection::open(&spoke)?.execute(
        "UPDATE tasks SET abandoned_at=51,abandon_reason='retained' WHERE id IN (?1,?2,?3)",
        [
            pair.wave.as_str(),
            pair.shared.as_str(),
            pair.canonical.as_str(),
        ],
    )?;
    pair.spoke.save_work(
        &pair.canonical,
        &[PlanField::Title(Some("Frozen".into()))],
        None,
    )?;
    let frozen = pair.stage()?;
    let receipt = apply_here(&pair.hub, &frozen)?;
    let pair = pair.repair(Some(FieldReport {
        parents: 0,
        ends: 3,
        reasons: 3,
        cancellations: 0,
        link_urls: 0,
    }))?;
    assert_eq!(pair.stage()?, frozen);
    assert_eq!(apply_here(&pair.hub, &frozen)?, receipt);
    assert_eq!(pair.round()?.0, 1);
    assert_eq!(pair.round()?.0, 3);
    pair.assert_idle()?;
    pair.assert_converged()?;
    drop((pair.hub, pair.spoke));
    for path in [&hub, &spoke] {
        let db = Connection::open(path)?;
        for id in [&pair.wave, &pair.shared, &pair.canonical] {
            assert!(db.prepare(
                "SELECT 1 FROM tasks WHERE id=?1 AND abandoned_at=51 AND abandon_reason='retained'"
            )?.exists([id.as_str()])?);
        }
    }
    let offer = || reoffer(&hub, &spoke, &pair.source, &pair.target);
    assert_eq!(offer()?, FieldReport::default());
    Connection::open(&hub)?.execute(
        "UPDATE tasks SET abandoned_at=NULL,abandon_reason=NULL WHERE id=?1",
        [pair.wave.as_str()],
    )?;
    assert!(offer().is_err());
    assert!(!Connection::open(&spoke)?
        .prepare("SELECT 1 FROM plan_unsent")?
        .exists([])?);
    Ok(())
}

#[test]
fn idle_sibling_keeps_its_history_and_link_after_an_unrelated_hub_edit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pair = Pair::new(dir.path(), Diverged::Hub)?;
    bind(&pair.hub, &pair.repo, &pair.target)?;
    let id = &pair.canonical;
    for store in [&pair.hub, &pair.spoke] {
        Connection::open(store.path().unwrap())?.execute(
            "INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,created_at,updated_at)
             VALUES('link_'||?1,?2,?1,'docs','notion','page','doc',1,2)",
            [id.as_str(),pair.target.as_str()],
        )?;
    }
    let spoke = Connection::open(pair.spoke.path().unwrap())?;
    spoke.execute(
        "UPDATE tasks SET abandoned_at=51,abandon_reason='retained' WHERE id=?1",
        [id],
    )?;
    spoke.execute(
        "UPDATE work_links SET external_url='https://example.test/doc' WHERE work_id=?1",
        [id],
    )?;
    spoke.execute(
        "UPDATE plan_carriers SET seen_seq=?1",
        [pair.hub.plan_change_sequence()?],
    )?;
    drop(spoke);
    assert_eq!(pair.unsent()?, 0);
    let pair = pair.repair(Some(FieldReport {
        ends: 1,
        reasons: 1,
        link_urls: 1,
        ..FieldReport::default()
    }))?;
    assert_eq!(pair.round()?.0, 2);
    for _ in 0..3 {
        pair.assert_idle()?;
    }
    pair.hub.save_work(
        &pair.canonical,
        &[PlanField::Title(Some("Later".into()))],
        None,
    )?;
    Connection::open(pair.hub.path().unwrap())?.execute(
        "INSERT OR REPLACE INTO plan_changes(repo,owner_table,owner_id) VALUES(?1,'work_links','link_'||?2)",
        [pair.repo.as_str(),pair.canonical.as_str()],
    )?;
    assert!(pair.round()?.1 >= 2);
    pair.assert_idle()?;
    for store in [&pair.hub, &pair.spoke] {
        assert!(Connection::open(store.path().unwrap())?
            .prepare(
                "SELECT 1 FROM tasks t JOIN work_links l ON l.work_id=t.id
             WHERE t.id=?1 AND issue_title='Later' AND abandoned_at=51
             AND abandon_reason='retained' AND external_url='https://example.test/doc'"
            )?
            .exists([&pair.canonical])?);
    }
    Ok(())
}
