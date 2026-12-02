-- Work memory lives in the planning store and travels with its Work identity.
ALTER TABLE waves ADD COLUMN retired_into TEXT;
CREATE INDEX waves_retired_into ON waves(repo,retired_into,retired_at);

CREATE TABLE work_memories (
    id TEXT PRIMARY KEY,
    repo TEXT NOT NULL,
    owner_kind TEXT NOT NULL CHECK(owner_kind IN ('repository','wave','task')),
    owner_id TEXT,
    title TEXT,
    body TEXT NOT NULL CHECK(length(trim(body))>0),
    source TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    retired_at INTEGER,
    CHECK ((owner_kind='repository')=(owner_id IS NULL))
);
CREATE INDEX work_memories_owner ON work_memories(repo,owner_kind,owner_id,retired_at);
CREATE INDEX work_memories_repo_id ON work_memories(repo,id);
CREATE TABLE task_issue_links (
    id TEXT PRIMARY KEY,
    repo TEXT NOT NULL,
    tracker TEXT NOT NULL CHECK(tracker IN ('linear','asana')),
    issue_id TEXT NOT NULL
);
CREATE INDEX task_issue_links_issue ON task_issue_links(repo,tracker,issue_id);

-- Preserve the change sequence high-water mark as well as all retained rows.
CREATE TABLE plan_changes_memory (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    repo TEXT NOT NULL,
    owner_table TEXT NOT NULL CHECK(owner_table IN (
        'waves','projects','tasks','task_comments',
        'work_memories','task_issue_links')),
    owner_id TEXT NOT NULL,
    UNIQUE(owner_table,owner_id)
);
INSERT INTO plan_changes_memory SELECT * FROM plan_changes;
UPDATE sqlite_sequence SET seq=MAX(seq,COALESCE((SELECT seq FROM sqlite_sequence WHERE name='plan_changes'),0))
WHERE name='plan_changes_memory';
DROP TABLE plan_changes;
ALTER TABLE plan_changes_memory RENAME TO plan_changes;
CREATE INDEX plan_changes_repo ON plan_changes(repo,seq);
CREATE INDEX plan_changes_scope ON plan_changes(repo,owner_table,seq);
INSERT OR REPLACE INTO plan_changes(repo,owner_table,owner_id)
SELECT repo,'waves',id FROM waves;

ALTER TABLE plan_carriers ADD COLUMN scope TEXT NOT NULL DEFAULT 'full'
    CHECK(scope IN ('full','loopflow_only'));
ALTER TABLE plan_carriers ADD COLUMN inbound_checked_at INTEGER;
ALTER TABLE plan_carriers ADD COLUMN inbound_error TEXT;
ALTER TABLE plan_carriers ADD COLUMN inbound_attempted_at INTEGER;
ALTER TABLE plan_carriers ADD COLUMN inbound_failing_since INTEGER;
ALTER TABLE plan_carriers ADD COLUMN inbound_failures INTEGER NOT NULL DEFAULT 0;
ALTER TABLE plan_carriers ADD COLUMN publication_attempted_at INTEGER;
ALTER TABLE plan_carriers ADD COLUMN publication_failures INTEGER NOT NULL DEFAULT 0;
DELETE FROM plan_refs;
UPDATE plan_carriers SET seen_seq=NULL, sent_seq=0, error=NULL, failing_since=NULL;

CREATE TRIGGER store_revision_plan_changes_insert AFTER INSERT ON plan_changes
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_plan_changes_update AFTER UPDATE ON plan_changes
WHEN NEW.seq IS NOT OLD.seq OR NEW.repo IS NOT OLD.repo OR
    NEW.owner_table IS NOT OLD.owner_table OR NEW.owner_id IS NOT OLD.owner_id
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_plan_changes_delete AFTER DELETE ON plan_changes
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_memories_insert AFTER INSERT ON work_memories
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_memories_update AFTER UPDATE ON work_memories
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_memories_delete AFTER DELETE ON work_memories
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_issue_links_insert AFTER INSERT ON task_issue_links
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_issue_links_update AFTER UPDATE ON task_issue_links
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_issue_links_delete AFTER DELETE ON task_issue_links
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
DROP TRIGGER store_revision_plan_carriers_update;
CREATE TRIGGER store_revision_plan_carriers_update AFTER UPDATE ON plan_carriers
WHEN NEW.scope IS NOT OLD.scope OR NEW.repo IS NOT OLD.repo OR NEW.carrier IS NOT OLD.carrier OR
    NEW.peer IS NOT OLD.peer OR NEW.sent_seq IS NOT OLD.sent_seq OR
    NEW.seen_seq IS NOT OLD.seen_seq OR NEW.error IS NOT OLD.error OR
    NEW.failing_since IS NOT OLD.failing_since OR NEW.not_taken IS NOT OLD.not_taken OR
    NEW.not_taken_reason IS NOT OLD.not_taken_reason OR
    NEW.inbound_error IS NOT OLD.inbound_error OR
    NEW.inbound_failures IS NOT OLD.inbound_failures OR
    NEW.publication_failures IS NOT OLD.publication_failures OR
    (NEW.inbound_failing_since IS NULL) IS NOT (OLD.inbound_failing_since IS NULL) OR
    (NEW.inbound_checked_at IS NULL) IS NOT (OLD.inbound_checked_at IS NULL) OR
    (NEW.inbound_attempted_at IS NULL) IS NOT (OLD.inbound_attempted_at IS NULL) OR
    (NEW.publication_attempted_at IS NULL) IS NOT (OLD.publication_attempted_at IS NULL)
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
