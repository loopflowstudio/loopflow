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
