-- Only the originating Machine stamps buckets with its local history generation.
ALTER TABLE usage_daily_rollups ADD COLUMN history_generation TEXT;

DROP TRIGGER store_revision_usage_daily_rollups_update;
CREATE TRIGGER store_revision_usage_daily_rollups_update AFTER UPDATE ON usage_daily_rollups
WHEN NEW.machine_id IS NOT OLD.machine_id
    OR NEW.day IS NOT OLD.day
    OR NEW.work_id IS NOT OLD.work_id
    OR NEW.skill IS NOT OLD.skill
    OR NEW.agent IS NOT OLD.agent
    OR NEW.turn_count IS NOT OLD.turn_count
    OR NEW.priced_turns IS NOT OLD.priced_turns
    OR NEW.metered_turns IS NOT OLD.metered_turns
    OR NEW.input_tokens IS NOT OLD.input_tokens
    OR NEW.cached_input_tokens IS NOT OLD.cached_input_tokens
    OR NEW.cache_write_tokens IS NOT OLD.cache_write_tokens
    OR NEW.output_tokens IS NOT OLD.output_tokens
    OR NEW.reasoning_tokens IS NOT OLD.reasoning_tokens
    OR NEW.cost_usd IS NOT OLD.cost_usd
    OR NEW.routed_turns IS NOT OLD.routed_turns
    OR NEW.fallback_turns IS NOT OLD.fallback_turns
    OR NEW.history_generation IS NOT OLD.history_generation
    OR NEW.updated_at IS NOT OLD.updated_at
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- leaving: standing_runs LOO-1274
CREATE VIEW primary_runs AS
SELECT run_id,task_id,workspace_id,is_primary,graph,step,run_start,lf_process_id,
       updated_at,run_pid,run_os_started_at,run_died_at,restarts,restarted_at,
       continuing_from,replaced_at,ended_at,
       (SELECT stop_payload FROM run_steps WHERE run_steps.run_id=runs.run_id
        AND stop_kind IS NOT NULL AND stop_kind='checkpoint' AND run_steps.ended_at IS NULL) AS checkpoint
FROM runs WHERE is_primary=1 AND replaced_at IS NULL;

DROP TRIGGER attach_standing_run_to_workspace;
CREATE TRIGGER attach_primary_run_to_workspace AFTER INSERT ON workspaces
WHEN NEW.ended_at IS NULL AND NEW.work_id IS NOT NULL
BEGIN
    UPDATE runs SET workspace_id=NEW.id
    WHERE task_id=NEW.work_id AND is_primary=1 AND replaced_at IS NULL AND ended_at IS NULL
      AND workspace_id IS NULL
      AND EXISTS(SELECT 1 FROM tasks WHERE id=NEW.work_id AND repository_id=NEW.repo_id);
END;

DROP TRIGGER detach_standing_run_from_workspace;
CREATE TRIGGER detach_primary_run_from_workspace AFTER UPDATE OF ended_at ON workspaces
WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL
BEGIN
    UPDATE runs SET workspace_id=NULL
    WHERE workspace_id=NEW.id AND is_primary=1 AND ended_at IS NULL;
END;

-- A jump can also leave the latest stop closed and unanswered. Only a stop
-- that Work completion closed can be restored on reopen.
ALTER TABLE run_steps ADD COLUMN closed_by_work_finish INTEGER NOT NULL DEFAULT 0
    CHECK (closed_by_work_finish=0 OR (closed_by_work_finish=1 AND stop_kind IS NOT NULL AND ended_at IS NOT NULL));

UPDATE run_steps
SET ended_at=(SELECT replaced_at FROM runs WHERE runs.run_id=run_steps.run_id),
    closed_by_work_finish=1
WHERE stop_kind IS NOT NULL AND ended_at IS NULL
  AND EXISTS(SELECT 1 FROM runs WHERE runs.run_id=run_steps.run_id AND replaced_at IS NOT NULL);

DROP TRIGGER end_finished_work_execution;
CREATE TRIGGER end_finished_work_execution
AFTER UPDATE OF planning_state, abandoned_at, planning_deleted_at, planning_completed_at, short_name, external_issue_id ON tasks
WHEN EXISTS(SELECT 1 FROM finished_tasks WHERE id=NEW.id)
BEGIN
    UPDATE run_steps SET ended_at=(SELECT finished_at FROM finished_tasks WHERE id=NEW.id),
                         closed_by_work_finish=1
    WHERE run_id=(SELECT run_id FROM runs WHERE task_id=NEW.id AND is_primary=1
                    AND replaced_at IS NULL AND ended_at IS NULL)
      AND stop_kind IS NOT NULL AND ended_at IS NULL;
    UPDATE runs SET replaced_at=(SELECT finished_at FROM finished_tasks WHERE id=NEW.id)
    WHERE task_id=NEW.id AND is_primary=1 AND replaced_at IS NULL AND ended_at IS NULL;
    UPDATE work_local SET open_at=NULL WHERE work_id=NEW.id AND open_at IS NOT NULL;
END;

DROP TRIGGER restore_reopened_work_execution;
CREATE TRIGGER restore_reopened_work_execution
AFTER UPDATE OF planning_state, abandoned_at, planning_deleted_at, planning_completed_at, short_name, external_issue_id ON tasks
WHEN (OLD.abandoned_at IS NOT NULL OR OLD.planning_deleted_at IS NOT NULL
      OR (OLD.planning_state IS 'completed'
          AND (OLD.short_name IS NULL OR OLD.external_issue_id IS NOT NULL OR OLD.planning_completed_at IS NOT NULL)))
     AND NOT EXISTS(SELECT 1 FROM finished_tasks WHERE id=NEW.id)
BEGIN
    -- Admission order breaks ties when Runs were written in the same second.
    UPDATE runs SET replaced_at=NULL, workspace_id=(
        SELECT id FROM workspaces WHERE work_id=NEW.id AND repo_id=NEW.repository_id AND ended_at IS NULL
    )
    WHERE rowid=(SELECT rowid FROM runs WHERE task_id=NEW.id AND is_primary=1 ORDER BY rowid DESC LIMIT 1)
      AND replaced_at IS NOT NULL
      AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=NEW.id AND is_primary=1 AND replaced_at IS NULL);
    -- Only restore a stop on the Run just restored. A new id fences late replies.
    INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
    SELECT r.run_id,unixepoch(),s.stop_kind,1,s.stop_payload
    FROM runs r JOIN run_steps s ON s.seq=(SELECT MAX(seq) FROM run_steps WHERE run_id=r.run_id)
    WHERE changes()=1 AND r.task_id=NEW.id AND r.is_primary=1 AND r.replaced_at IS NULL
      AND r.ended_at IS NULL AND r.lf_process_id IS NULL
      AND s.closed_by_work_finish=1 AND s.answered_at IS NULL;
END;

-- A captured input names the exact process that launched it. The newest
-- input for that process is also the Session shown on the Run step.
UPDATE run_steps AS step
SET session_id=(SELECT session_id FROM session_inputs
                WHERE lf_process_id=step.lf_process_id ORDER BY seq DESC LIMIT 1)
WHERE step.session_id IS NULL
  AND EXISTS(SELECT 1 FROM session_inputs WHERE lf_process_id=step.lf_process_id);

CREATE TRIGGER run_step_register_session AFTER INSERT ON session_inputs
WHEN NEW.lf_process_id IS NOT NULL
BEGIN
    UPDATE run_steps SET session_id=NEW.session_id
    WHERE lf_process_id=NEW.lf_process_id AND session_id IS NOT NEW.session_id;
END;

CREATE INDEX run_steps_session ON run_steps(session_id,seq) WHERE session_id IS NOT NULL;

-- Resolve only duplicate migrated claims. Preserve threads registered before a
-- Session moved on to a different conversation.
DROP TRIGGER session_threads_never_reassigned;
WITH ranked AS (
    SELECT COALESCE(provider,'') AS provider,provider_thread,id,COALESCE(opened_at,created_at) AS started_at,
           count(*) OVER (PARTITION BY COALESCE(provider,''),provider_thread) AS claims,
           row_number() OVER (
               PARTITION BY COALESCE(provider,''),provider_thread
               ORDER BY (completed_at IS NULL AND moved_to_machine_id IS NULL) DESC,
                        COALESCE(opened_at,created_at) DESC,id DESC
           ) AS rank
    FROM agent_sessions WHERE provider_thread IS NOT NULL
)
UPDATE session_threads AS thread SET session_id=ranked.id,started_at=ranked.started_at
FROM ranked
WHERE thread.provider=ranked.provider AND thread.provider_thread=ranked.provider_thread
  AND ranked.claims>1 AND ranked.rank=1 AND thread.session_id<>ranked.id;
CREATE TRIGGER session_threads_never_reassigned BEFORE UPDATE ON session_threads
BEGIN SELECT RAISE(ABORT,'session thread ownership is permanent'); END;

INSERT OR IGNORE INTO session_threads(provider,provider_thread,session_id,started_at)
SELECT COALESCE(
           CASE WHEN s.current_capture=i.seq THEN s.provider
                WHEN json_valid(i.payload) THEN json_extract(i.payload,'$.provider') END,
           s.provider,''),
       i.provider_thread,i.session_id,i.observed_at
FROM session_inputs i JOIN agent_sessions s ON s.id=i.session_id
WHERE i.provider_thread IS NOT NULL ORDER BY i.observed_at,i.seq;

CREATE TRIGGER session_input_register_thread_insert AFTER INSERT ON session_inputs
WHEN NEW.provider_thread IS NOT NULL
BEGIN
    INSERT INTO session_threads(provider,provider_thread,session_id,started_at)
    SELECT COALESCE(
               CASE WHEN current_capture=NEW.seq THEN provider
                    WHEN json_valid(NEW.payload) THEN json_extract(NEW.payload,'$.provider') END,
               provider,''),
           NEW.provider_thread,id,NEW.observed_at
    FROM agent_sessions WHERE id=NEW.session_id
    ON CONFLICT(provider,provider_thread) DO NOTHING;
END;

CREATE TRIGGER session_input_register_thread_update AFTER UPDATE OF provider_thread ON session_inputs
WHEN NEW.provider_thread IS NOT NULL AND NEW.provider_thread IS NOT OLD.provider_thread
BEGIN
    INSERT INTO session_threads(provider,provider_thread,session_id,started_at)
    SELECT COALESCE(
               CASE WHEN current_capture=NEW.seq THEN provider
                    WHEN json_valid(NEW.payload) THEN json_extract(NEW.payload,'$.provider') END,
               provider,''),
           NEW.provider_thread,id,NEW.observed_at
    FROM agent_sessions WHERE id=NEW.session_id
    ON CONFLICT(provider,provider_thread) DO NOTHING;
END;

CREATE INDEX session_threads_by_thread ON session_threads(provider_thread);
