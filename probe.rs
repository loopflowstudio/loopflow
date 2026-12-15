
#[cfg(test)]
mod gap {
    use super::*;
    use crate::lf::commands::write::Write;
    use loopflow_execution::engine::steer::SteerDeliveryContext;
    use loopflow_execution::journal::TestLedgerGuard;
    use loopflow_execution::store::{default_db_path, opening::open_ephemeral};
    use loopflow_model::contract::SteerTarget;

    #[test]
    fn steer_retry_after_answer_loss() {
        let _ledger = TestLedgerGuard::new();
        let store = open_ephemeral(&default_db_path()).unwrap();
        let session = "session_00000000000040008000000000000000";
        store.test_session(session, &loopflow_storage::session_record::new_artifact_key());
        store.conn.lock().unwrap().execute("UPDATE agent_sessions SET interactive=0,skill='implement'", []).unwrap();
        let change = Write::SteerSend {
            target: SteerTarget::Session { session_id: session.into() },
            body: "one instruction".into(),
            delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
            work_id: None, machine: None
        };
        let remembered = || Some(Remembered::new("gap".into(), &change));
        let send = || serde_json::to_value(change.run_with(
            SteerDeliveryContext::Offline, Some("gap"), |_, _, _| panic!("local only"),
        ).unwrap()).unwrap();
        let count = || store.conn.lock().unwrap().query_row(
            "SELECT count(*) FROM steers WHERE session_id=?1", [session], |row| row.get::<_,i64>(0)).unwrap();
        let mut original = None;
        let lost = write(remembered(), |_| {
            original = Some(send());
            Err(Error::new(ErrorCode::OutcomeUnknown, "interrupted after commit"))
        });
        assert_eq!(lost.result.unwrap_err().code, ErrorCode::OutcomeUnknown);
        assert!(store.command_answer("gap").unwrap().is_none());
        assert_eq!(count(),1);
        let again = write(remembered(), |_| Ok(send())).result.unwrap();
        eprintln!("first commit 1 steer, no answer. after retry {} steers, same receipt = {}", count(),original.as_ref()==Some(&again));
        assert_eq!(count(),1);
        assert_eq!(original.unwrap(),again);
    }
}
