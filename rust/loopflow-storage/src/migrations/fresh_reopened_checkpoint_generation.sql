-- A Work address survives taking up another Flow. Include replaced primary
-- Runs in its history, leaving old duplicate generations and receipts intact.
CREATE VIEW work_stops AS
SELECT r.task_id, s.run_id, s.id, s.stop_kind, s.stop_generation, s.ended_at
FROM runs r JOIN run_steps s USING(run_id)
WHERE r.is_primary=1 AND s.stop_kind IS NOT NULL;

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
    SELECT r.run_id,unixepoch(),s.stop_kind,
           (SELECT coalesce(max(stop_generation),0)+1 FROM work_stops
            WHERE task_id=NEW.id AND stop_kind=s.stop_kind),s.stop_payload
    FROM runs r JOIN run_steps s ON s.seq=(SELECT MAX(seq) FROM run_steps WHERE run_id=r.run_id)
    WHERE changes()=1 AND r.task_id=NEW.id AND r.is_primary=1 AND r.replaced_at IS NULL
      AND r.ended_at IS NULL AND r.lf_process_id IS NULL
      AND s.closed_by_work_finish=1 AND s.answered_at IS NULL;
END;
