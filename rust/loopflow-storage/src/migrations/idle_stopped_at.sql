-- A deliberate idle stop leaves the Session open and is not a crash or quit.
ALTER TABLE agent_sessions ADD COLUMN idle_stopped_at INTEGER;
