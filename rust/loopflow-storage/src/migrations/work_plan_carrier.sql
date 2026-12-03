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
-- Keep the legacy column until contract. Give it a default so new hub
-- rows no longer need a sent cursor.
CREATE TABLE plan_carriers_with_bootstrap (
    repo TEXT NOT NULL,
    carrier TEXT NOT NULL CHECK(carrier IN ('git','hub')),
    peer TEXT NOT NULL,
    sent_seq INTEGER NOT NULL DEFAULT 0,
    seen_seq INTEGER,
    error TEXT,
    failing_since INTEGER,
    not_taken INTEGER,
    not_taken_reason TEXT,
    scope TEXT NOT NULL DEFAULT 'full' CHECK(scope IN ('full','loopflow_only')),
    bootstrapped INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(repo,carrier)
) WITHOUT ROWID;
INSERT INTO plan_carriers_with_bootstrap
SELECT repo,carrier,peer,sent_seq,seen_seq,error,failing_since,not_taken,not_taken_reason,scope,0
FROM plan_carriers;
DROP TABLE plan_carriers;
ALTER TABLE plan_carriers_with_bootstrap RENAME TO plan_carriers;

CREATE TRIGGER store_revision_plan_carriers_insert AFTER INSERT ON plan_carriers
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_plan_carriers_delete AFTER DELETE ON plan_carriers
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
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

-- Keep a spoke's sequence across hub changes and one immutable page across
-- retries. Clearing the page after an answer keeps its sequence reserved.
CREATE TABLE plan_outgoing (
    repository_id TEXT PRIMARY KEY,
    hub_id TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq>0),
    page TEXT
) WITHOUT ROWID;

-- The hub remembers just the latest receipt per sender and repository. Its
-- refusals let a spoke acknowledge exactly the same fields after a lost reply.
CREATE TABLE plan_received (
    repository_id TEXT NOT NULL,
    sender_machine TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq>0),
    not_taken TEXT NOT NULL,
    PRIMARY KEY(repository_id,sender_machine)
) WITHOUT ROWID;

-- The hub remembers which repository plans to exchange before a rental ends.
CREATE TABLE rental_repositories (
    rental_id TEXT NOT NULL REFERENCES rentals(id),
    repository_id TEXT NOT NULL,
    PRIMARY KEY(rental_id,repository_id)
) WITHOUT ROWID;

-- leaving: plan_refs LOO-1187
-- leaving: plan_stamps LOO-1187
-- The carrier='git' rows leave with plan_refs at contract.
-- leaving: plan_carriers.sent_seq LOO-1187
