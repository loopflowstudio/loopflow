-- leaving: work_pins LOO-1274
-- leaving: task_pauses LOO-1274
-- leaving: task_completion_requests LOO-1274

CREATE TABLE work_local (
    work_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    open_at INTEGER,
    paused_at INTEGER,
    paused_by TEXT CHECK (json_valid(paused_by)),
    stopping_sessions TEXT CHECK (json_valid(stopping_sessions)),
    completion_request INTEGER,
    completion_error TEXT,
    CHECK ((paused_at IS NULL) = (paused_by IS NULL)),
    CHECK (paused_at IS NOT NULL OR stopping_sessions IS NULL),
    CHECK (completion_request IS NOT NULL OR completion_error IS NULL)
) STRICT, WITHOUT ROWID;

INSERT INTO work_local(work_id,open_at,paused_at,paused_by,stopping_sessions,completion_request,completion_error)
SELECT ids.work_id,p.pinned_at,h.paused_at,h.paused_by,h.stopping_sessions,c.request,c.error
FROM (
    SELECT work_id FROM work_pins
    UNION SELECT task_id FROM task_pauses
    UNION SELECT task_id FROM task_completion_requests
) ids
LEFT JOIN work_pins p ON p.work_id=ids.work_id
LEFT JOIN task_pauses h ON h.task_id=ids.work_id
LEFT JOIN task_completion_requests c ON c.task_id=ids.work_id;

CREATE TRIGGER store_revision_work_local_insert AFTER INSERT ON work_local
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_local_update AFTER UPDATE ON work_local
WHEN NEW.work_id IS NOT OLD.work_id OR NEW.open_at IS NOT OLD.open_at
    OR NEW.paused_at IS NOT OLD.paused_at OR NEW.paused_by IS NOT OLD.paused_by
    OR NEW.stopping_sessions IS NOT OLD.stopping_sessions
    OR NEW.completion_request IS NOT OLD.completion_request OR NEW.completion_error IS NOT OLD.completion_error
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_local_delete AFTER DELETE ON work_local
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
