-- A slug belongs to the checkout whose directory it names.
ALTER TABLE task_checkouts ADD COLUMN workspace_slug TEXT NOT NULL DEFAULT '';
UPDATE task_checkouts SET workspace_slug=COALESCE(
    (SELECT t.workspace_slug FROM tasks t WHERE t.id=task_checkouts.task_id), '');

-- Completion can wait for a merge on a Machine without a checkout.
CREATE TABLE task_completion_requests (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    request INTEGER NOT NULL,
    error TEXT
) WITHOUT ROWID;
INSERT INTO task_completion_requests(task_id,request,error)
SELECT id,completion_request,completion_error FROM tasks WHERE completion_request IS NOT NULL;

CREATE TRIGGER store_revision_task_completion_requests_insert AFTER INSERT ON task_completion_requests
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_completion_requests_update AFTER UPDATE ON task_completion_requests
WHEN NEW.task_id IS NOT OLD.task_id OR NEW.request IS NOT OLD.request OR NEW.error IS NOT OLD.error
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_completion_requests_delete AFTER DELETE ON task_completion_requests
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- leaving: tasks.workspace_slug LOO-1199
-- leaving: tasks.completion_request LOO-1199
-- leaving: tasks.completion_error LOO-1199
