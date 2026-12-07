-- The same finished-Work predicate as durable::task_open_sql, plus deletion.
-- A Workspace still needs a retirement receipt, and carrier/step history is
-- independent of whether a primary Run still stands.
CREATE VIEW finished_task_execution AS
SELECT id, COALESCE(abandoned_at, planning_deleted_at, unixepoch(planning_completed_at), updated_at) AS finished_at
FROM tasks
WHERE abandoned_at IS NOT NULL OR planning_deleted_at IS NOT NULL
   OR (planning_state IS 'completed'
       AND (short_name IS NULL OR external_issue_id IS NOT NULL OR planning_completed_at IS NOT NULL));

UPDATE runs SET replaced_at = COALESCE(finished.finished_at, unixepoch())
FROM finished_task_execution AS finished
WHERE runs.task_id=finished.id AND runs.is_primary=1 AND runs.ended_at IS NULL;

UPDATE work_local SET open_at=NULL
WHERE open_at IS NOT NULL AND work_id IN (SELECT id FROM finished_task_execution);

CREATE TRIGGER end_finished_work_execution
AFTER UPDATE OF planning_state, abandoned_at, planning_deleted_at, planning_completed_at, short_name, external_issue_id ON tasks
WHEN EXISTS(SELECT 1 FROM finished_task_execution WHERE id=NEW.id)
BEGIN
    UPDATE runs SET replaced_at=COALESCE(
        (SELECT finished_at FROM finished_task_execution WHERE id=NEW.id), unixepoch())
    WHERE task_id=NEW.id AND is_primary=1 AND replaced_at IS NULL AND ended_at IS NULL;
    UPDATE work_local SET open_at=NULL WHERE work_id=NEW.id AND open_at IS NOT NULL;
END;

-- Checkout placement changes revoke through the Workspace triggers. Task
-- changes revoke when the completion that authorized cleanup no longer holds.
DROP TRIGGER cancel_task_retirement;
CREATE TRIGGER cancel_task_retirement
AFTER UPDATE OF planning_state, abandoned_at, planning_deleted_at, planning_completed_at, short_name, external_issue_id ON tasks
WHEN NEW.abandoned_at IS NOT OLD.abandoned_at
  OR NEW.planning_deleted_at IS NOT OLD.planning_deleted_at
  OR NEW.planning_completed_at IS NOT OLD.planning_completed_at
  OR NOT EXISTS(SELECT 1 FROM finished_task_execution WHERE id=NEW.id)
BEGIN
    DELETE FROM task_retirements WHERE task_id=NEW.id;
END;

CREATE TRIGGER restore_reopened_work_execution
AFTER UPDATE OF planning_state, abandoned_at, planning_deleted_at, planning_completed_at, short_name, external_issue_id ON tasks
WHEN (OLD.abandoned_at IS NOT NULL OR OLD.planning_deleted_at IS NOT NULL
      OR (OLD.planning_state IS 'completed'
          AND (OLD.short_name IS NULL OR OLD.external_issue_id IS NOT NULL OR OLD.planning_completed_at IS NOT NULL)))
     AND NOT EXISTS(SELECT 1 FROM finished_task_execution WHERE id=NEW.id)
BEGIN
    -- Row order is admission order, even when Runs were last written in the
    -- same second. A later primary (including one at end) takes precedence.
    -- The old checkout may have retired while the Run was not standing.
    UPDATE runs SET replaced_at=NULL, workspace_id=(
        SELECT id FROM workspaces WHERE work_id=NEW.id AND repo_id=NEW.repository_id AND ended_at IS NULL
    )
    WHERE rowid=(SELECT rowid FROM runs WHERE task_id=NEW.id AND is_primary=1 ORDER BY rowid DESC LIMIT 1)
      AND replaced_at IS NOT NULL
      AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=NEW.id AND is_primary=1 AND replaced_at IS NULL);
END;
