use super::{acquire, claim_task, held_planning, task_execution_route, task_ownership};
use crate::store::placement::{set_machine_default, wave_owning_machine};
use loopflow_model::durable::{DefaultScope, MachineId, MachineSetting};
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::NewTask;
use loopflow_test_support::TestRepo;
use rusqlite::params;

fn store() -> (tempfile::TempDir, SqliteStore) {
    let home = tempfile::tempdir().unwrap();
    let store = crate::store::opening::open_ephemeral(&home.path().join("db")).unwrap();
    (home, store)
}

fn git(repo: &std::path::Path, args: &[&str]) {
    let result = std::process::Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn input(store: &SqliteStore, repo: &std::path::Path) -> NewTask {
    NewTask {
        parent_task_id: None,
        id: WorkId::new(),
        repository_id: crate::repository::location::ensure_repository(
            store,
            crate::repository::discover(repo)
                .unwrap()
                .as_path()
                .to_str()
                .unwrap(),
        )
        .unwrap(),
        project_id: None,
        title: "Scope race".into(),
        description: String::new(),
        due_date: None,
    }
}

#[test]
fn changed_repository_rejects_stale_claim_and_uses_its_git_identity() {
    let (_home, store) = store();
    let before = TestRepo::new();
    let after = TestRepo::new();
    git(
        before.path(),
        &["config", "user.email", "before@example.test"],
    );
    git(
        after.path(),
        &["config", "user.email", "after@example.test"],
    );
    let task = store.create_task(&input(&store, before.path())).unwrap();
    let stale = acquire(&store, store.task_scope(&task.id).unwrap()).unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE repository_plans SET repo=?2 WHERE id=?1",
            params![task.repository_id.as_str(), after.path().to_str().unwrap()],
        )
        .unwrap();
    assert_eq!(store.claim_task_prepared(&task.id, &stale).unwrap(), None);
    assert!(task_ownership(&store, &task.id).unwrap().log.is_empty());
    let claim = claim_task(&store, &task.id).unwrap().unwrap();
    assert_eq!(claim.person_key.as_deref(), Some("after@example.test"));
}

#[test]
fn new_task_reacquires_placement_after_wave_ancestry_changes() {
    let (_home, store) = store();
    let repo = TestRepo::new();
    let project =
        crate::test_support::seed_wave_project(&store, repo.path().to_str().unwrap(), "child")
            .unwrap();
    let old_parent =
        crate::work::wave::bootstrap::ensure_wave(&store, repo.path().to_str().unwrap(), "old")
            .unwrap();
    let new_parent =
        crate::work::wave::bootstrap::ensure_wave(&store, repo.path().to_str().unwrap(), "new")
            .unwrap();
    let local = store.saved_local_machine().unwrap().id;
    set_machine_default(
        &store,
        &DefaultScope::Wave(old_parent.clone()),
        MachineSetting::Tasks,
        &MachineId::new(),
    )
    .unwrap();
    set_machine_default(
        &store,
        &DefaultScope::Wave(new_parent.clone()),
        MachineSetting::Tasks,
        &local,
    )
    .unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE tasks SET parent_task_id=?2 WHERE id=?1",
            params![project.wave_id.as_str(), old_parent.as_str()],
        )
        .unwrap();
    let mut creation = input(&store, repo.path());
    creation.project_id = Some(project.id);
    let stale = acquire(
        &store,
        store
            .new_task_scope(&creation.repository_id, creation.project_id.as_ref())
            .unwrap(),
    )
    .unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE tasks SET parent_task_id=?2 WHERE id=?1",
            params![project.wave_id.as_str(), new_parent.as_str()],
        )
        .unwrap();
    assert!(store
        .promote_task_prepared(
            &creation.id,
            Some((&creation, None)),
            None,
            None,
            None,
            &stale,
            &loopflow_storage::sqlite::SessionCaller {
                agent: None,
                capture_key: None
            },
        )
        .unwrap()
        .is_none());
    assert!(store.task(&creation.id).unwrap().is_none());
    super::promote_task(
        &store,
        &creation.id,
        Some((&creation, None)),
        None,
        None,
        None,
    )
    .unwrap();
    let claim = claim_task(&store, &creation.id).unwrap().unwrap();
    assert_eq!(claim.machine_id, Some(local));
}

#[test]
fn existing_claim_rejects_a_changed_project_scope() {
    let (_home, store) = store();
    let repo = TestRepo::new();
    let old = crate::test_support::seed_wave_project(&store, repo.path().to_str().unwrap(), "old")
        .unwrap();
    let new = crate::test_support::seed_wave_project(&store, repo.path().to_str().unwrap(), "new")
        .unwrap();
    let mut creation = input(&store, repo.path());
    creation.project_id = Some(old.id);
    let task = store.create_task(&creation).unwrap();
    let stale = acquire(&store, store.task_scope(&task.id).unwrap()).unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE tasks SET project_id=?2 WHERE id=?1",
            params![task.id.as_str(), new.id.as_str()],
        )
        .unwrap();
    assert_eq!(store.claim_task_prepared(&task.id, &stale).unwrap(), None);
    assert!(claim_task(&store, &task.id).unwrap().is_some());
}

#[test]
fn hand_back_rejects_a_changed_repository_with_the_same_held_set() {
    let (_home, store) = store();
    let repo = TestRepo::new();
    let other = TestRepo::new();
    let task = store.create_task(&input(&store, repo.path())).unwrap();
    let remote = MachineId::new();
    crate::store::machines::add_machine(&store, &remote, "mini", "mini").unwrap();
    claim_task(&store, &task.id).unwrap();
    super::move_claim(&store, &task.id, &remote).unwrap();
    use loopflow_storage::rental::{Hardware, OnDemand, Provider, RentalState, Usd};
    crate::store::rentals::add_ondemand(
        &store,
        &OnDemand {
            name: "code".into(),
            provider: Provider::Daytona,
            hardware: Hardware {
                vcpus: 2,
                memory_gb: 4,
                disk_gb: 20,
                gpu: None,
                spot: false,
                modal_sizing: None,
            },
            max_machines: 1,
            max_usd_per_hour: Usd::parse("1.00").unwrap(),
            hours: 1.0,
            logins: Vec::new(),
        },
    )
    .unwrap();
    let rental = crate::store::rentals::admit_rental(&store, "code", None, None, false).unwrap();
    store
        .confirm_rental(&rental.id, "remote", Usd::ZERO)
        .unwrap();
    store.attach_rental(&rental.id, &remote).unwrap();
    let prepared = held_planning(&store, &remote).unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE repository_plans SET repo=?2 WHERE id=?1",
            params![task.repository_id.as_str(), other.path().to_str().unwrap()],
        )
        .unwrap();
    assert!(store
        .set_rental_state_prepared(&rental.id, RentalState::Ended, Some(&prepared))
        .unwrap()
        .is_none());
    assert_eq!(
        store.rental(&rental.id).unwrap().state,
        RentalState::Running
    );
    assert_eq!(
        task_ownership(&store, &task.id)
            .unwrap()
            .owner
            .unwrap()
            .machine
            .id,
        Some(remote)
    );
    let (_, returned) = super::set_rental_state(&store, &rental.id, RentalState::Ended).unwrap();
    assert_eq!(returned, vec![task.id.clone()]);
    assert_eq!(
        task_execution_route(&store, &task.id).unwrap().machine_id,
        store.saved_local_machine().unwrap().id
    );
}

#[test]
fn linked_checkout_resolves_the_same_private_placement_file() {
    let (home, store) = store();
    let repo = TestRepo::new();
    let checkout = home.path().join("linked");
    git(
        repo.path(),
        &[
            "worktree",
            "add",
            "-b",
            "linked",
            checkout.to_str().unwrap(),
        ],
    );
    let project =
        crate::test_support::seed_wave_project(&store, repo.path().to_str().unwrap(), "work")
            .unwrap();
    let target = MachineId::new();
    set_machine_default(
        &store,
        &DefaultScope::Wave(project.wave_id.clone()),
        MachineSetting::Tasks,
        &target,
    )
    .unwrap();
    let mut scope = store.placement_scope(Some(&project.wave_id), None).unwrap();
    for address in &mut scope.chain {
        address.repo = checkout.to_str().unwrap().to_string();
    }
    assert_eq!(
        crate::store::placement::owning_machine(
            &store.home_dir().unwrap(),
            &scope,
            MachineSetting::Tasks
        )
        .unwrap()
        .0,
        target
    );
    assert_eq!(
        wave_owning_machine(&store, &project.wave_id, MachineSetting::Tasks)
            .unwrap()
            .0,
        target
    );
    assert!(!checkout.join(crate::config::files::PRIVATE_FILE).exists());
}

#[test]
fn held_scope_batches_ten_thousand_tasks_and_keys_repository_joins() {
    let (_home, store) = store();
    let repo = TestRepo::new();
    let task = store.create_task(&input(&store, repo.path())).unwrap();
    claim_task(&store, &task.id).unwrap();
    let local = store.saved_local_machine().unwrap().id;
    let before = loopflow_storage::query_plans::statements(&store, || {
        assert_eq!(
            held_planning(&store, &local).unwrap().0.repositories.len(),
            1
        );
    });
    {
        let mut conn = store.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<10000)
             INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
             SELECT printf('task_%032x',i),?1,printf('BATCH-%d',i),1 FROM n",
            [task.repository_id.as_str()],
        )
        .unwrap();
        tx.execute(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<10000)
             INSERT INTO task_ownership(id,task_id,kind,machine_id,at,ordered_at,writer_machine_id,written_here)
             SELECT printf('own_%032x',i),printf('task_%032x',i),'claim',?1,1,1,?1,1 FROM n",
            [local.as_str()],
        )
        .unwrap();
        tx.commit().unwrap();
    }
    let after = loopflow_storage::query_plans::statements(&store, || {
        assert_eq!(
            held_planning(&store, &local).unwrap().0.repositories.len(),
            10001
        );
    });
    assert_eq!(before.len(), after.len());
    let repository_joins: Vec<_> = after
        .into_iter()
        .filter(|sql| sql.contains("SELECT t.id,t.repository_id,r.repo"))
        .collect();
    assert_eq!(repository_joins.len(), 1);
    assert!(loopflow_storage::query_plans::growing_scans(&store, &repository_joins).is_empty());
}

#[test]
fn promotion_refuses_a_replaced_caller_for_either_title_source() {
    use crate::process::AgentCaller;
    use crate::session::TitleSource;
    use crate::store::StoreError;
    use loopflow_storage::sqlite::SessionCaller;

    let (_home, store) = store();
    let repo = TestRepo::new();
    let absent = SessionCaller {
        agent: None,
        capture_key: None,
    };
    for source in [TitleSource::Generated, TitleSource::Human] {
        let id = format!("promotion-{source:?}");
        let session = store.test_session(&id, &crate::session_record::new_artifact_key());
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET title_source=?2 WHERE id=?1",
                params![
                    id,
                    if source == TitleSource::Generated {
                        "generated"
                    } else {
                        "human"
                    }
                ],
            )
            .unwrap();
        store
            .rename_session_prepared(&id, "Original", source, &absent)
            .unwrap();
        let process = store.test_lf_process();
        let first = store
            .attach_session(&id, None, &process, None, &absent)
            .unwrap();
        let caller = SessionCaller {
            agent: Some(AgentCaller {
                session_id: id.clone().into(),
                agent_process_id: Some(first.agent_process_id.clone()),
                origin_lf_process_id: process,
                trace_id: None,
            }),
            capture_key: session.artifact_key.clone(),
        };
        let creation = input(&store, repo.path());
        let facts = acquire(
            &store,
            store.new_task_scope(&creation.repository_id, None).unwrap(),
        )
        .unwrap();
        let replacement = store
            .attach_session(&id, Some(&first), &store.test_lf_process(), None, &absent)
            .unwrap();
        let before = store.session(&id).unwrap().unwrap();
        assert_eq!(before.title_source, source);
        let history = store.session_history(&id, 0, 0).unwrap();
        let result = store.promote_task_prepared(
            &creation.id,
            Some((&creation, None)),
            None,
            Some(&before),
            None,
            &facts,
            &caller,
        );
        assert!(
            matches!(result, Err(StoreError::InvalidAuthority(ref message)) if message == "Session provider was replaced"),
            "{result:?}"
        );
        assert!(store.task(&creation.id).unwrap().is_none());
        assert_eq!(store.session(&id).unwrap(), Some(before));
        assert_eq!(store.session_history(&id, 0, 0).unwrap(), history);
        assert_eq!(store.session_attachment(&id).unwrap(), Some(replacement));
    }
}

#[test]
fn a_task_filed_or_moved_into_a_wave_is_in_its_project() {
    let (_home, store) = store();
    let repo = TestRepo::new();
    let wave =
        crate::work::wave::bootstrap::ensure_wave(&store, repo.path().to_str().unwrap(), "product")
            .unwrap();
    let standalone = input(&store, repo.path());
    super::promote_task(
        &store,
        &standalone.id,
        Some((&standalone, None)),
        None,
        None,
        None,
    )
    .unwrap();
    let project = store.wave_project(&wave).unwrap();
    let fail = |sql: &str| store.conn.lock().unwrap().execute_batch(sql).unwrap();

    fail("CREATE TRIGGER reject BEFORE INSERT ON tasks BEGIN SELECT RAISE(ABORT,'injected'); END;");
    let creation = input(&store, repo.path());
    let filed = super::promote_task(
        &store,
        &creation.id,
        Some((&creation, Some(&wave))),
        None,
        None,
        None,
    );
    assert!(filed.is_err());
    assert_eq!(store.project_of_wave(&wave).unwrap().unwrap().id, project);
    fail("DROP TRIGGER reject;
          CREATE TRIGGER reject BEFORE UPDATE OF project_id ON tasks BEGIN SELECT RAISE(ABORT,'injected'); END;");
    assert!(store.move_task(&standalone.id, None, Some(&wave)).is_err());
    assert_eq!(store.task(&standalone.id).unwrap().unwrap().wave_id, None);
    fail("DROP TRIGGER reject;");

    let filed = super::promote_task(
        &store,
        &creation.id,
        Some((&creation, Some(&wave))),
        None,
        None,
        None,
    )
    .unwrap();
    store.move_task(&standalone.id, None, Some(&wave)).unwrap();
    for task in [filed, store.task(&standalone.id).unwrap().unwrap()] {
        assert_eq!(
            (task.wave_id.as_ref(), task.project_id.as_ref()),
            (Some(&wave), Some(&project))
        );
    }
    let listed = store.list_tasks(Some(&wave)).unwrap();
    assert_eq!(listed.len(), 2);
}

fn assert_work_routes(
    store: &SqliteStore,
    root: Option<&WorkId>,
) -> std::collections::BTreeMap<WorkId, MachineId> {
    let tree = store.planning_tree(root, None, false).unwrap();
    let routes = crate::observe::reading(|| super::work_routes(&store.home_dir().unwrap(), &tree));
    let local = store.saved_local_machine().unwrap().id;
    for work in &tree.works {
        let expected = if store.is_routable_task(&work.id).unwrap() {
            task_execution_route(store, &work.id)
                .ok()
                .map(|route| route.machine_id)
        } else {
            Some(local.clone())
        };
        assert_eq!(routes.get(&work.id), expected.as_ref(), "{}", work.title);
    }
    routes
}

#[test]
fn work_routes_follow_inherited_placements_even_above_the_list_root() {
    use loopflow_model::plan::PlanField;
    let (home, store) = store();
    let repo = TestRepo::new();
    let project =
        crate::test_support::seed_wave_project(&store, repo.path().to_str().unwrap(), "work")
            .unwrap();
    let mut creation = input(&store, repo.path());
    creation.project_id = Some(project.id);
    let task = store.create_task(&creation).unwrap();
    let personal = WorkId::new();
    store
        .save_work(
            &personal,
            &[
                PlanField::Parent(Some(WorkId::personal_root())),
                PlanField::ShortName(Some("personal".into())),
                PlanField::Title(Some("Personal".into())),
            ],
            None,
        )
        .unwrap();
    let local = store.saved_local_machine().unwrap().id;
    let global = MachineId::new();
    let repository = MachineId::new();
    let wave = MachineId::new();
    let work = MachineId::new();
    assert_eq!(assert_work_routes(&store, None)[&task.id], local);
    std::fs::write(
        home.path().join("config.yaml"),
        format!("machines: {{mini: {{id: {global}}}}}\nmachine: {{tasks: mini}}\n"),
    )
    .unwrap();
    let routes = assert_work_routes(&store, None);
    assert_eq!(routes[&task.id], global);
    assert_eq!(routes[&personal], local);
    assert_eq!(routes[&WorkId::personal_root()], local);
    set_machine_default(
        &store,
        &DefaultScope::Repository(task.repository_id),
        MachineSetting::Tasks,
        &repository,
    )
    .unwrap();
    assert_eq!(assert_work_routes(&store, None)[&task.id], repository);
    set_machine_default(
        &store,
        &DefaultScope::Wave(project.wave_id),
        MachineSetting::Tasks,
        &wave,
    )
    .unwrap();
    assert_eq!(assert_work_routes(&store, None)[&task.id], wave);
    store
        .edit_work_settings(&task.id, None, |settings| {
            settings.insert("machine".into(), serde_json::json!({"tasks": work}));
            Ok(())
        })
        .unwrap();
    let mut child = input(&store, repo.path());
    child.parent_task_id = Some(task.id.clone());
    let child = store.create_task(&child).unwrap();
    assert_eq!(assert_work_routes(&store, Some(&child.id))[&child.id], work);
    assert_eq!(assert_work_routes(&store, None)[&task.id], work);
}

#[test]
fn work_routes_distinguish_your_claims_from_teammates_and_hub_delegation() {
    let (home, store) = store();
    let repo = TestRepo::new();
    git(repo.path(), &["config", "user.email", "Me@example.test"]);
    let mini = MachineId::new();
    let delegated = MachineId::new();
    let hub = MachineId::new();
    let fallback = MachineId::new();
    std::fs::write(
        home.path().join("config.yaml"),
        format!("machines: {{mini: {{id: {mini}}}}}\nhub: {hub}\nmachine: {{tasks: {fallback}}}\n"),
    )
    .unwrap();
    let create = |key: &str, machine: &MachineId, writer: &MachineId| {
        let task = store.create_task(&input(&store, repo.path())).unwrap();
        store.conn.lock().unwrap().execute(
            "INSERT INTO task_ownership(id,task_id,kind,person_key,machine_id,at,ordered_at,writer_machine_id,written_here)
             VALUES(?1,?2,'claim',?3,?4,1,1,?5,0)",
            params![loopflow_model::durable::OwnershipEntryId::new().as_str(), task.id, key, machine.as_str(), writer.as_str()]
        ).unwrap();
        task.id
    };
    let mine = create("me@example.test", &mini, &mini);
    let teammate = create("someone@example.test", &mini, &mini);
    let from_hub = create("me@example.test", &delegated, &hub);
    let unknown = create("me@example.test", &delegated, &delegated);
    let routes = assert_work_routes(&store, None);
    assert_eq!(routes[&mine], mini);
    assert_eq!(routes[&teammate], fallback);
    assert_eq!(routes[&from_hub], delegated);
    assert_eq!(routes[&unknown], fallback);

    for missing in [false, true] {
        if missing {
            std::fs::rename(repo.path(), home.path().join("moved")).unwrap();
        }
        let cache = std::sync::Arc::new(crate::observe::Cache::default());
        let read = || {
            let tree = store.planning_tree(None, None, false).unwrap();
            super::work_routes(home.path(), &tree)
        };
        let before = crate::observe::thread_spawns();
        let (first, _held) = cache.capture(read);
        let cold = crate::observe::thread_spawns();
        assert_eq!(cold - before, 1);
        assert_eq!(cache.capture(read).0, first);
        assert_eq!(crate::observe::thread_spawns(), cold);
        assert_eq!(first, assert_work_routes(&store, None));
    }
}

#[test]
fn work_routes_keep_local_rows_when_preferences_cannot_be_read() {
    let (home, store) = store();
    let repo = TestRepo::new();
    let task = store.create_task(&input(&store, repo.path())).unwrap();
    std::fs::write(home.path().join("config.yaml"), [0xff]).unwrap();
    let routes = assert_work_routes(&store, None);
    assert!(!routes.contains_key(&task.id));
    assert_eq!(
        routes[&WorkId::personal_root()],
        store.saved_local_machine().unwrap().id
    );
}

#[test]
fn work_routes_batch_sql_and_skip_git_for_unowned_work_and_matching_person_ids() {
    use loopflow_storage::query_plans::{growing_scans, statements};
    let (home, store) = store();
    let repo = TestRepo::new();
    let creation = input(&store, repo.path());
    store.create_task(&creation).unwrap();
    let read = || {
        statements(&store, || {
            let _snapshot = store.read_snapshot().unwrap();
            let tree = store.planning_tree(None, None, false).unwrap();
            let before = crate::observe::thread_spawns();
            let routes = super::work_routes(home.path(), &tree);
            assert_eq!(routes.len(), tree.works.len());
            assert_eq!(crate::observe::thread_spawns(), before);
        })
    };
    let one = read();
    store.record_local_person("linear:claimant", None).unwrap();
    claim_task(&store, &creation.id).unwrap().unwrap();
    for _ in 0..20 {
        store
            .create_task(&NewTask {
                id: WorkId::new(),
                ..creation.clone()
            })
            .unwrap();
    }
    let many = read();
    assert_eq!(one.len(), many.len());
    let scans = growing_scans(&store, &many);
    assert!(scans.is_empty(), "{}", scans.join("\n"));
}
