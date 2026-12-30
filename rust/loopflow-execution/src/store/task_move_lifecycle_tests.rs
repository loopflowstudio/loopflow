use loopflow_model::durable::{MachineId, MoveId};
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::work_moves::{ArrivalReceipt, MoveStage};
use loopflow_storage::work::task::NewTask;

#[test]
fn a_sent_move_stays_until_its_receipt_arrives_and_then_keeps_no_packet() {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::store::opening::open_ephemeral(&dir.path().join("db")).unwrap();
    let repo = dir.path().canonicalize().unwrap();
    let task = store
        .create_task(&NewTask {
            parent_task_id: None,
            id: WorkId::new(),
            repository_id: crate::repository::location::ensure_repository(
                &store,
                repo.to_str().unwrap(),
            )
            .unwrap(),
            project_id: None,
            title: "Moving".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap()
        .id;
    let (laptop, mini) = (
        crate::store::machines::local_machine(&store).unwrap().id,
        MachineId::new(),
    );
    assert_eq!(store.task_move_in_flight(&task).unwrap(), None);

    // Leaving, then sent: still one move, as old as when it began.
    crate::store::ownership::begin_task_move(&store, &task, &mini).unwrap();
    let began = 1_000;
    store
        .conn
        .lock()
        .unwrap()
        .execute("UPDATE work_moves SET at=?1", [began])
        .unwrap();
    store.record_move_sent(&task, "{\"first\":1}").unwrap();
    let sent = store.task_move_in_flight(&task).unwrap().unwrap();
    assert_eq!(sent.to_machine_id, mini);
    assert_eq!(sent.at, began);
    assert_eq!(
        sent.stage,
        MoveStage::Sent {
            packet: "{\"first\":1}".into()
        }
    );

    let receipt = ArrivalReceipt {
        move_id: sent.move_id,
        work_id: task.clone(),
        from_machine_id: laptop.clone(),
        to_machine_id: mini.clone(),
        at: 2_000,
    };
    assert!(store.record_move_arrived(&receipt).unwrap());
    assert_eq!(store.task_move_in_flight(&task).unwrap(), None);
    let conn = store.conn.lock().unwrap();
    let rows: Vec<(String, Option<String>)> = conn
        .prepare("SELECT state,packet_json FROM work_moves WHERE work_id=?1")
        .unwrap()
        .query_map([task.as_str()], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows, [("arrived".to_string(), None)]);
    drop(conn);
    assert_eq!(store.task_arrival_on(&task, &mini).unwrap(), Some(receipt));

    // Sent on to a third Machine, whose arrival this one never hears of,
    // then back here: nothing is in flight any more.
    let third = MachineId::new();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO work_moves(move_id,work_id,from_machine_id,to_machine_id,state,at,claim_id,packet_json)
             VALUES(?4,?1,?2,?3,'sent',1,'claim','{}')",
            [
                task.as_str(),
                laptop.as_str(),
                third.as_str(),
                MoveId::new().as_str(),
            ],
        )
        .unwrap();
    assert_eq!(store.task_arrival_on(&task, &third).unwrap(), None);
    let back = store
        .record_arrival_here(&task, &MoveId::new(), &third)
        .unwrap();
    assert_eq!(store.task_move_in_flight(&task).unwrap(), None);
    assert_eq!(store.task_arrival_on(&task, &laptop).unwrap(), Some(back));
}
