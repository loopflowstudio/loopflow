//! Idle facts for this Machine's currently hosted terminals, never a scan of
//! conversation history. Active and starting Sessions count toward the cap.
use loopflow_model::id::{AgentProcessId, LfSessionId, TerminalId};

use super::SqliteStore;
use crate::StoreResult;

#[derive(Debug, PartialEq, Eq)]
pub struct ResidentSession {
    pub session: LfSessionId,
    pub terminal: TerminalId,
    pub agent: AgentProcessId,
    pub attached_pid: Option<u32>,
    pub observed_at: Option<i64>,
    pub viewer_absent_at: i64,
}

const RESIDENT: &str = "
SELECT s.id,h.id,s.agent_process_id,s.attached_pid,
    CASE WHEN a.yielded=1 AND a.open_tools=0 AND a.pending_input=0 AND a.observed_at>0
          AND NOT EXISTS (SELECT 1 FROM session_moves m WHERE m.session_id=s.id)
          AND NOT EXISTS (SELECT 1 FROM json_each(a.program_status,'$.records') st
                          WHERE json_extract(st.value,'$.state')='working')
         THEN a.observed_at END,
    CASE WHEN h.viewer_hold='absent' THEN COALESCE(h.viewer_hold_at,0) ELSE 0 END
FROM json_each(?1) host
CROSS JOIN held_terminals h ON h.id=host.value
CROSS JOIN agent_sessions s ON s.held_terminal_id=h.id
LEFT JOIN session_activity a ON a.session_id=s.id AND a.agent_process_id=s.agent_process_id
WHERE h.ended_at IS NULL AND s.interactive=1 AND s.completed_at IS NULL
  AND s.agent_ended_at IS NULL AND s.agent_process_id IS NOT NULL
  AND s.moved_to_machine_id IS NULL AND s.attached_lf_process_id IS NOT NULL";

impl SqliteStore {
    pub fn resident_sessions(&self, hosted: &[TerminalId]) -> StoreResult<Vec<ResidentSession>> {
        let hosted = serde_json::to_string(hosted)?;
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(RESIDENT)?;
        let rows = query.query_map([hosted], |row| {
            Ok(ResidentSession {
                session: row.get(0)?,
                terminal: row.get(1)?,
                agent: row.get(2)?,
                attached_pid: row.get(3)?,
                observed_at: row.get(4)?,
                viewer_absent_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query_plans::{growing_scans, statements};

    #[test]
    fn only_the_current_yielded_agent_without_work_is_idle() {
        let (_home, store, adapter, terminal) = crate::test_fixture::native_steer();
        let execute = |sql: &str| {
            store.conn.lock().unwrap().execute(sql, []).unwrap();
        };
        let observed = || {
            store
                .resident_sessions(std::slice::from_ref(&terminal))
                .unwrap()
                .remove(0)
                .observed_at
        };
        assert_eq!(observed(), None);
        assert!(store.record_first_boundary(&adapter).unwrap());
        execute(
            "UPDATE session_activity SET observed_at=123,yielded=1,open_tools=0,pending_input=0",
        );
        assert_eq!(observed(), Some(123));
        for (set, clear) in [
            ("yielded=0", "yielded=1"),
            ("open_tools=1", "open_tools=0"),
            ("pending_input=1", "pending_input=0"),
            (
                r#"program_status='{"records":[{"state":"working"}]}'"#,
                "program_status=NULL",
            ),
        ] {
            execute(&format!("UPDATE session_activity SET {set}"));
            assert_eq!(observed(), None, "{set}");
            execute(&format!("UPDATE session_activity SET {clear}"));
            assert_eq!(observed(), Some(123));
        }
        store
            .record_session_move(&adapter.session, "claude")
            .unwrap();
        assert_eq!(observed(), None);
        execute("DELETE FROM session_moves");
        execute("UPDATE session_activity SET agent_process_id=NULL");
        assert_eq!(observed(), None);
    }

    #[test]
    fn resident_scan_is_bounded_by_hosted_terminal_ids() {
        let (_home, store, _) = crate::test_fixture::store_with_task();
        let reads = statements(&store, || {
            store.resident_sessions(&[TerminalId::new()]).unwrap();
        });
        let scans = growing_scans(&store, &reads);
        assert!(scans.is_empty(), "{scans:?}");
    }
}
