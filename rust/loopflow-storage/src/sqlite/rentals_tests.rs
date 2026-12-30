use super::SqliteStore;
use crate::rental::{
    Hardware, ModalSizing, OnDemand, OwnershipUpdate, Pool, PoolRefusal, Provider, Usd,
};
use loopflow_model::durable::{Machine, MachineId};
use loopflow_model::id::WorkId;

fn store() -> (tempfile::TempDir, SqliteStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
    (dir, store)
}

fn usd(text: &str) -> Usd {
    Usd::parse(text).unwrap()
}

#[test]
fn modal_admission_prices_peak_in_both_modes() {
    let (_dir, store) = store();
    let legacy = r#"{"vcpus":8,"memory_gb":16,"disk_gb":10,"gpu":null,"spot":false}"#;
    let mut declaration = OnDemand {
        name: "modal".into(),
        provider: Provider::Modal,
        hardware: serde_json::from_str(legacy).unwrap(),
        max_machines: 3,
        max_usd_per_hour: usd("1"),
        hours: 4.0,
        logins: Vec::new(),
    };
    for (setting, mode) in [
        (None, ModalSizing::Burst),
        (Some(ModalSizing::Reserved), ModalSizing::Reserved),
    ] {
        declaration.hardware.modal_sizing = setting;
        let rental = store
            .admit_rental_prepared(&declaration, None, Some(usd("0.95184")), false)
            .unwrap();
        assert_eq!(rental.hardware.modal_sizing, Some(mode));
        assert_eq!(rental.usd_per_hour, usd("0.95184"));
        assert_eq!(
            rental.deadline - rental.created_at,
            time::Duration::hours(1)
        );
        let cost = rental.cost_until(rental.deadline + time::Duration::minutes(30));
        let saved = store.set_rental_cost(&rental.id, cost).unwrap();
        assert_eq!(saved.cost.to_string(), "ceiling estimate $0.95184");
        assert_eq!(
            serde_json::to_value(&saved).unwrap()["ceiling_estimate_usd"],
            "0.95184"
        );
    }
    declaration.max_usd_per_hour = usd("0.95");
    assert!(store
        .admit_rental_prepared(&declaration, None, None, false)
        .unwrap_err()
        .to_string()
        .contains("above its $0.95/h limit"));
}

#[test]
fn modal_pre_limit_rentals_keep_their_recorded_terms() {
    let (_dir, store) = store();
    let id = crate::rental::RentalId::new();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO rentals(id,ondemand,provider,provider_name,by_hand,hardware,
            usd_per_hour,cap_usd,deadline,state,created_at,ended_at,cost_usd)
         VALUES(?1,'modal','modal','old',1,?2,'0.95184','3.80736',14401,'ended',1,3601,'0.95184')",
            (
                id.as_str(),
                r#"{"vcpus":8,"memory_gb":16,"disk_gb":10,"gpu":null,"spot":false}"#,
            ),
        )
        .unwrap();
    let old = store.rental(&id).unwrap();
    assert_eq!(old.hardware.modal_sizing, None);
    assert_eq!(old.cap_usd, usd("3.80736"));
    assert_eq!(old.deadline.unix_timestamp(), 14401);
    let json = serde_json::to_value(old).unwrap();
    assert_eq!(json["cost_usd"], "0.95184");
    assert!(json.get("ceiling_estimate_usd").is_none());
}

#[test]
fn hand_back_writes_nothing_when_a_claim_lacks_planning_facts() {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
    let repo = crate::test_fixture::repository(&store, "/repo");
    let machine = MachineId::new();
    let first = WorkId::new();
    let second = WorkId::new();
    store.register_machine(&machine).unwrap();
    let mut conn = store.conn.lock().unwrap();
    let claim = |task: &WorkId| {
        conn.execute(
            "INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES(?1,?2,?1,1)",
            rusqlite::params![task.as_str(), repo.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_ownership(id,task_id,kind,machine_id,writer_machine_id,at,written_here)
             VALUES(?1,?2,'claim',?3,?3,1,0)",
            rusqlite::params![
                loopflow_model::durable::OwnershipEntryId::new().as_str(),
                task.as_str(),
                machine.as_str(),
            ],
        )
        .unwrap();
    };
    claim(&first);
    let scope = super::super::task_ownership::held_planning_scope_in(&conn, &machine).unwrap();
    let planning = std::collections::HashMap::from([(first.clone(), false)]);
    claim(&second);
    let current_scope =
        super::super::task_ownership::held_planning_scope_in(&conn, &machine).unwrap();
    for scope in [&scope, &current_scope] {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            super::super::task_ownership::hand_back_in(&tx, &machine, scope, &planning).unwrap(),
            None
        );
        tx.commit().unwrap();
    }
    for task in [&first, &second] {
        let log = super::super::task_ownership::log_in(&conn, task).unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].machine_id, Some(machine.clone()));
    }
}

#[test]
fn hardware_rented_before_spot_existed_reads_as_on_demand() {
    use crate::migration_runner::{apply_before_migration, migration_section_sql};

    let conn = rusqlite::Connection::open_in_memory().unwrap();
    apply_before_migration(
        &crate::test_fixture::observers(),
        &crate::test_fixture::build(),
        &conn,
        "rental_spot",
    );
    conn.execute_batch(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/migrations/rental_spot_released.sql"
    )))
    .unwrap();
    conn.execute_batch(&migration_section_sql("rental_spot"))
        .unwrap();
    for sql in [
        "SELECT template FROM ondemands",
        "SELECT hardware FROM rentals",
    ] {
        let json: String = conn.query_row(sql, [], |row| row.get(0)).unwrap();
        let hardware: Hardware = serde_json::from_str(&json).unwrap();
        assert!(!hardware.spot, "{sql}");
    }
}

#[test]
fn runpod_rows_from_0_14_16_go_and_current_ones_stay() {
    use crate::migration_runner::{apply_before_migration, migration_section_sql};

    let conn = rusqlite::Connection::open_in_memory().unwrap();
    apply_before_migration(
        &crate::test_fixture::observers(),
        &crate::test_fixture::build(),
        &conn,
        "scope_tasks_capacity",
    );
    conn.execute_batch(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/migrations/scope_tasks_capacity_released.sql"
    )))
    .unwrap();
    conn.execute_batch(&migration_section_sql("scope_tasks_capacity"))
        .unwrap();
    let names: Vec<String> = conn
        .prepare("SELECT name FROM ondemands ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(names, ["gpu"]);
    let rentals: i64 = conn
        .query_row("SELECT count(*) FROM rentals", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rentals, 0);
}

#[test]
fn fly_rows_from_0_14_17_go_and_the_rest_still_read() {
    use crate::migration_runner::{apply_before_migration, migration_section_sql};

    let conn = rusqlite::Connection::open_in_memory().unwrap();
    apply_before_migration(
        &crate::test_fixture::observers(),
        &crate::test_fixture::build(),
        &conn,
        "forget_fly_rentals",
    );
    conn.execute_batch(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/migrations/forget_fly_rentals_released.sql"
    )))
    .unwrap();
    conn.execute_batch(&migration_section_sql("forget_fly_rentals"))
        .unwrap();
    let providers: Vec<String> = conn
        .prepare("SELECT provider FROM ondemands UNION ALL SELECT provider FROM rentals")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(providers, ["daytona"]);
    assert!(Provider::parse(&providers[0]).is_some());
    let capacity: Option<String> = conn
        .query_row("SELECT tasks_capacity FROM scope_defaults", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(capacity, None);
}

#[test]
fn an_owned_machines_pool_cost_and_expiry_move_to_pool_machines() {
    use crate::migration_runner::{apply_before_migration, migration_section_sql};

    let conn = rusqlite::Connection::open_in_memory().unwrap();
    apply_before_migration(
        &crate::test_fixture::observers(),
        &crate::test_fixture::build(),
        &conn,
        "task_machine_local",
    );
    conn.execute_batch(
        "INSERT INTO pools(name,created_at) VALUES('lab',1);
         INSERT INTO machines(id,is_local,created_at,observed_at,pool,cost_usd,expires_at)
         VALUES('mch_owned',0,1,1,'lab','12.50',99);
         INSERT INTO machines(id,is_local,created_at,observed_at) VALUES('mch_rented',0,1,1);",
    )
    .unwrap();
    conn.execute_batch(&migration_section_sql("task_machine_local"))
        .unwrap();
    type Row = (String, Option<String>, Option<String>, Option<i64>);
    let rows: Vec<Row> = conn
        .prepare("SELECT machine_id,pool,cost_usd,expires_at FROM pool_machines")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        [(
            "mch_owned".to_string(),
            Some("lab".to_string()),
            Some("12.50".to_string()),
            Some(99)
        )]
    );
}

#[test]
fn existing_pool_members_get_one_slot_without_changing_their_commitments() {
    use crate::migration_runner::{apply_before_migration, migration_section_sql};

    let conn = rusqlite::Connection::open_in_memory().unwrap();
    apply_before_migration(
        &crate::test_fixture::observers(),
        &crate::test_fixture::build(),
        &conn,
        "pool_machine_slots",
    );
    conn.execute_batch(
        "INSERT INTO machines(id,is_local,created_at,observed_at) VALUES('mch_owned',0,1,1);
         INSERT INTO pool_machines(machine_id,pool,cost_usd,expires_at)
         VALUES('mch_owned','lab','12.50',99);",
    )
    .unwrap();
    conn.execute_batch(&migration_section_sql("pool_machine_slots"))
        .unwrap();
    let row: (String, String, i64, u32) = conn
        .query_row(
            "SELECT pool,cost_usd,expires_at,slots FROM pool_machines WHERE machine_id='mch_owned'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(row, ("lab".into(), "12.50".into(), 99, 1));
    assert!(conn
        .execute("UPDATE pool_machines SET slots=0", [])
        .is_err());

    let plan: String = conn.query_row(
        "EXPLAIN QUERY PLAN SELECT DISTINCT o.task_id FROM task_ownership o JOIN tasks t ON t.id=o.task_id
         WHERE o.machine_id=?1 AND t.planning_state IS NOT 'completed' AND t.abandoned_at IS NULL
         ORDER BY o.task_id", ["mch_owned"], |row| row.get(3),
    ).unwrap();
    assert!(
        plan.contains("USING COVERING INDEX task_ownership_machine_task (machine_id=?)"),
        "{plan}"
    );
}

#[test]
fn resizing_or_removing_a_pool_preserves_other_machine_commitments() {
    let (dir, store) = store();
    let machine = MachineId::new();
    store.register_machine(&machine).unwrap();
    let ownership = OwnershipUpdate {
        pool: Some("lab".into()),
        cost_usd: Some(usd("599")),
        expires_at: Some(time::OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap()),
        slots: Some(2),
    };
    store
        .set_machine_ownership_prepared(&machine, &ownership)
        .unwrap();
    for (id, slots) in [(&MachineId::new(), 4), (&machine, 0)] {
        let resize = OwnershipUpdate {
            slots: Some(slots),
            ..Default::default()
        };
        assert!(store.set_machine_ownership_prepared(id, &resize).is_err());
    }
    let resize = OwnershipUpdate {
        slots: Some(3),
        ..Default::default()
    };
    store
        .set_machine_ownership_prepared(&machine, &resize)
        .unwrap();
    drop(store);
    let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
    store.clear_pool_machines("lab").unwrap();
    let conn = store.conn.lock().unwrap();
    let row: (Option<String>, String, i64, u32) = conn
        .query_row(
            "SELECT pool,cost_usd,expires_at,slots FROM pool_machines WHERE machine_id=?1",
            [machine.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(row, (None, "599.00".into(), 1_900_000_000, 3));
}

#[test]
fn simultaneous_pool_placements_claim_each_slot_only_once() {
    let (dir, store) = store();
    let machine = MachineId::new();
    store.register_machine(&machine).unwrap();
    store
        .set_machine_ownership_prepared(
            &machine,
            &OwnershipUpdate {
                pool: Some("lab".into()),
                slots: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
    let repository_id = crate::test_fixture::repository(&store, "/repo");
    let pool = Pool {
        name: "lab".into(),
        off: false,
    };
    let barrier = std::sync::Barrier::new(3);
    let present = |saved: super::SavedMachine| {
        Ok(Machine {
            id: saved.id,
            label: Some("mini".into()),
            route: "jack@mini".into(),
            created_at: super::at(saved.created_at)?,
            observed_at: super::at(saved.observed_at)?,
        })
    };
    let contenders: Vec<_> = (0..3)
        .map(|_| {
            let task = store
                .create_task(&crate::work::task::NewTask {
                    parent_task_id: None,
                    repository_id: repository_id.clone(),
                    id: WorkId::new(),
                    project_id: None,
                    title: "Use a pool slot".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap()
                .id;
            let peer = crate::test_fixture::open(&dir.path().join("db")).unwrap();
            let facts = crate::test_fixture::ownership(&peer, peer.task_scope(&task).unwrap());
            (peer, task, facts)
        })
        .collect();
    let admissions = std::thread::scope(|scope| {
        let runs: Vec<_> = contenders
            .into_iter()
            .map(|(peer, task, facts)| {
                let (pool, barrier) = (&pool, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    (
                        task.clone(),
                        peer.place_in_pool_prepared(&task, pool, &facts, present),
                    )
                })
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().unwrap())
            .collect::<Vec<_>>()
    });
    let mut claimed = Vec::new();
    let mut refused = Vec::new();
    for (task, result) in admissions {
        match result {
            Ok(Some((selected, sent))) => {
                assert_eq!(selected.id, machine);
                assert_eq!(sent.machine_id.as_ref(), Some(&machine));
                assert_eq!(sent.task_id, task);
                claimed.push(task);
            }
            Err(crate::StoreError::Pool(PoolRefusal::Busy { .. })) => refused.push(task),
            other => panic!("unexpected placement: {other:?}"),
        }
    }
    assert_eq!(refused.len(), 1);
    claimed.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    assert_eq!(
        store.pool_machines_prepared("lab", present).unwrap()[0].tasks,
        claimed
    );
    assert_eq!(claimed.len(), 2);
}
