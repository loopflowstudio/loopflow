-- Unassign and finish can happen in the same second. Reopening must
-- never restore a cursor that belonged to a released claim.
ALTER TABLE runs ADD COLUMN released_on_unassign INTEGER NOT NULL DEFAULT 0
    CHECK (released_on_unassign IN (0,1));

DROP TRIGGER store_revision_runs_update;
CREATE TRIGGER store_revision_runs_update AFTER UPDATE ON runs
WHEN NEW.run_id IS NOT OLD.run_id OR NEW.task_id IS NOT OLD.task_id
    OR NEW.workspace_id IS NOT OLD.workspace_id OR NEW.is_primary IS NOT OLD.is_primary
    OR NEW.graph IS NOT OLD.graph OR NEW.step IS NOT OLD.step OR NEW.run_start IS NOT OLD.run_start
    OR NEW.lf_process_id IS NOT OLD.lf_process_id OR NEW.updated_at IS NOT OLD.updated_at
    OR NEW.run_pid IS NOT OLD.run_pid OR NEW.run_os_started_at IS NOT OLD.run_os_started_at
    OR NEW.run_died_at IS NOT OLD.run_died_at OR NEW.restarts IS NOT OLD.restarts
    OR NEW.restarted_at IS NOT OLD.restarted_at OR NEW.continuing_from IS NOT OLD.continuing_from
    OR NEW.replaced_at IS NOT OLD.replaced_at
    OR NEW.released_on_unassign IS NOT OLD.released_on_unassign
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='runs';
    UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates') AND NEW.is_primary=1;
END;

DROP TRIGGER pull_request_history_no_mark;
CREATE TRIGGER pull_request_history_no_mark BEFORE UPDATE OF historical ON pull_requests
WHEN NEW.historical<>OLD.historical AND NOT (
 OLD.historical=0 AND NEW.historical=1
 AND (NEW.merge_commit IS NOT NULL OR NEW.abandoned_at IS NOT NULL
      OR EXISTS(SELECT 1 FROM workspaces WHERE id=OLD.workspace_id
                AND work_id=OLD.task_id AND ended_at IS NOT NULL)))
BEGIN SELECT RAISE(ABORT, 'only settled Task PRs can become history'); END;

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
      AND released_on_unassign=0 AND replaced_at IS NOT NULL
      AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=NEW.id AND is_primary=1 AND replaced_at IS NULL);
    -- Only restore a stop on the Run just restored. A new id fences late replies.
    INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
    SELECT r.run_id,unixepoch(),s.stop_kind,
           (SELECT coalesce(max(stop_generation),0)+1 FROM work_stops
            WHERE task_id=NEW.id AND stop_kind=s.stop_kind),s.stop_payload
    FROM runs r JOIN run_steps s ON s.seq=(SELECT MAX(seq) FROM run_steps WHERE run_id=r.run_id)
    WHERE changes()=1 AND r.task_id=NEW.id AND r.is_primary=1 AND r.replaced_at IS NULL
      AND r.ended_at IS NULL AND r.lf_process_id IS NULL
      AND s.closed_by_work_finish=1 AND s.answered_at IS NULL;
END;
