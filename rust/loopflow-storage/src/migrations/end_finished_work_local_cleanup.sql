DELETE FROM work_local WHERE work_id IN (SELECT id FROM finished_tasks);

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
    DELETE FROM work_local WHERE work_id=NEW.id;
END;
