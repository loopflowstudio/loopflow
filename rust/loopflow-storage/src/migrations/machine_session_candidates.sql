CREATE INDEX machine_session_candidates ON agent_sessions(COALESCE(task_id,wave_id))
    WHERE completed_at IS NULL AND agent_ended_at IS NULL;
