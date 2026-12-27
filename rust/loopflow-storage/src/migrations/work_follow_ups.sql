CREATE TABLE work_follow_ups (
    work_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    follows_work_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('follow_up', 'revert')),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (work_id, follows_work_id)
);
CREATE INDEX idx_work_follow_ups_follows ON work_follow_ups(follows_work_id);

CREATE TRIGGER store_revision_work_follow_ups_insert AFTER INSERT ON work_follow_ups
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TRIGGER store_revision_work_follow_ups_update AFTER UPDATE ON work_follow_ups
WHEN NEW.work_id IS NOT OLD.work_id OR NEW.follows_work_id IS NOT OLD.follows_work_id
    OR NEW.kind IS NOT OLD.kind OR NEW.created_at IS NOT OLD.created_at
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TRIGGER store_revision_work_follow_ups_delete AFTER DELETE ON work_follow_ups
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
