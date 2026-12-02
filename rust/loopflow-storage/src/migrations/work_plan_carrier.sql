-- Preserve all notes while widening their ownership to include a Project.
CREATE TABLE work_memories_by_work (
    id TEXT PRIMARY KEY,
    repo TEXT NOT NULL,
    owner_kind TEXT NOT NULL CHECK(owner_kind IN ('repository','wave','project','task')),
    owner_id TEXT,
    body TEXT NOT NULL CHECK(length(trim(body))>0),
    source TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    retired_at INTEGER,
    CHECK ((owner_kind='repository')=(owner_id IS NULL))
);
INSERT INTO work_memories_by_work
SELECT id,repo,owner_kind,owner_id,body,source,created_at,updated_at,retired_at FROM work_memories;
DROP TABLE work_memories;
ALTER TABLE work_memories_by_work RENAME TO work_memories;
CREATE INDEX work_memories_owner ON work_memories(repo,owner_kind,owner_id,retired_at);
CREATE INDEX work_memories_repo_id ON work_memories(repo,id);

CREATE TRIGGER store_revision_work_memories_insert AFTER INSERT ON work_memories
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_memories_update AFTER UPDATE ON work_memories
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_memories_delete AFTER DELETE ON work_memories
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- Legacy hub cursors used a different protocol. Reconcile their local plan
-- against the hub once before sending again.
UPDATE plan_carriers SET seen_seq=NULL,not_taken=NULL,not_taken_reason=NULL
WHERE carrier='hub';
ALTER TABLE plan_carriers ADD COLUMN bootstrapped INTEGER NOT NULL DEFAULT 0;
DROP TRIGGER store_revision_plan_carriers_update;
CREATE TRIGGER store_revision_plan_carriers_update AFTER UPDATE ON plan_carriers
WHEN NEW.repo IS NOT OLD.repo OR NEW.carrier IS NOT OLD.carrier OR
    NEW.peer IS NOT OLD.peer OR NEW.sent_seq IS NOT OLD.sent_seq OR
    NEW.seen_seq IS NOT OLD.seen_seq OR NEW.error IS NOT OLD.error OR
    NEW.failing_since IS NOT OLD.failing_since OR NEW.not_taken IS NOT OLD.not_taken OR
    NEW.not_taken_reason IS NOT OLD.not_taken_reason OR NEW.scope IS NOT OLD.scope OR
    NEW.bootstrapped IS NOT OLD.bootstrapped
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- Empty field marks an entire record that may need to be created on the hub.
-- Edits arriving while that record is in flight still keep their own rows.
CREATE TABLE plan_unsent (
    repo TEXT NOT NULL,
    owner_table TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    field TEXT NOT NULL,
    PRIMARY KEY(repo,owner_table,owner_id,field)
) WITHOUT ROWID;

CREATE TRIGGER store_revision_plan_unsent_insert AFTER INSERT ON plan_unsent
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_plan_unsent_update AFTER UPDATE ON plan_unsent
WHEN NEW.repo IS NOT OLD.repo OR NEW.owner_table IS NOT OLD.owner_table OR
     NEW.owner_id IS NOT OLD.owner_id OR NEW.field IS NOT OLD.field
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_plan_unsent_delete AFTER DELETE ON plan_unsent
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- leaving: plan_refs LOO-1187
-- leaving: plan_stamps LOO-1187
