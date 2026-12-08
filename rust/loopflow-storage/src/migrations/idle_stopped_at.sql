-- A deliberate idle stop leaves the Session open and is not a crash or quit.
ALTER TABLE agent_sessions ADD COLUMN idle_stopped_at INTEGER;
CREATE INDEX agent_sessions_dormant ON agent_sessions(id)
    WHERE idle_stopped_at IS NOT NULL AND completed_at IS NULL AND moved_to_machine_id IS NULL AND interactive=1;
