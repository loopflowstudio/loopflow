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
    tracker_reading TEXT,
    tracker_read_at INTEGER,
    tracker_read_error TEXT,
    CHECK ((tracker_reading IS NULL) = (tracker_read_at IS NULL)),
    PRIMARY KEY(repo,carrier)
) WITHOUT ROWID;
INSERT INTO plan_carriers_with_bootstrap
    (repo,carrier,peer,sent_seq,seen_seq,error,failing_since,not_taken,not_taken_reason,scope,bootstrapped)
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
    NEW.bootstrapped IS NOT OLD.bootstrapped OR
    NEW.tracker_reading IS NOT OLD.tracker_reading OR
    (NEW.tracker_read_at IS NULL) IS NOT (OLD.tracker_read_at IS NULL) OR
    NEW.tracker_read_error IS NOT OLD.tracker_read_error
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

-- Keep the last publication even if newer work has no GitHub PR yet.
-- Execution history and provider observations stay in task_prs.
ALTER TABLE tasks ADD COLUMN planning_pull_request TEXT;
WITH last_publication AS (
    SELECT task_id,max(sequence) AS sequence FROM task_prs
    WHERE github_number IS NOT NULL AND github_url IS NOT NULL GROUP BY task_id
)
UPDATE tasks SET planning_pull_request=json_object(
    'number',pr.github_number,'url',pr.github_url,'phase',
    CASE WHEN pr.abandoned_at IS NOT NULL THEN 'abandoned'
         WHEN pr.merge_commit IS NOT NULL THEN 'merged' ELSE 'open' END)
FROM last_publication last JOIN task_prs pr ON pr.task_id=last.task_id AND pr.sequence=last.sequence
WHERE pr.task_id=tasks.id;

DROP TRIGGER store_revision_tasks_update;
CREATE TRIGGER store_revision_tasks_update AFTER UPDATE ON tasks
WHEN NEW.id IS NOT OLD.id OR NEW.repository_id IS NOT OLD.repository_id OR
    NEW.project_id IS NOT OLD.project_id OR
    NEW.parent_task_id IS NOT OLD.parent_task_id OR
    NEW.external_issue_id IS NOT OLD.external_issue_id OR
    NEW.issue_identifier IS NOT OLD.issue_identifier OR
    NEW.created_at IS NOT OLD.created_at OR
    NEW.issue_title IS NOT OLD.issue_title OR
    NEW.issue_description IS NOT OLD.issue_description OR
    NEW.worktree IS NOT OLD.worktree OR
    NEW.workspace_slug IS NOT OLD.workspace_slug OR
    NEW.abandon_reason IS NOT OLD.abandon_reason OR
    NEW.updated_at IS NOT OLD.updated_at OR
    NEW.abandoned_at IS NOT OLD.abandoned_at OR
    NEW.primary_session_id IS NOT OLD.primary_session_id OR
    NEW.planning_revision IS NOT OLD.planning_revision OR
    NEW.planning_rank IS NOT OLD.planning_rank OR
    NEW.planning_assignee IS NOT OLD.planning_assignee OR
    NEW.planning_state IS NOT OLD.planning_state OR
    NEW.planning_completed_at IS NOT OLD.planning_completed_at OR
    NEW.planning_provider_revision IS NOT OLD.planning_provider_revision OR
    NEW.planning_url IS NOT OLD.planning_url OR
    NEW.planning_pull_request IS NOT OLD.planning_pull_request OR
    NEW.planning_branch_name IS NOT OLD.planning_branch_name OR
    NEW.planning_team_id IS NOT OLD.planning_team_id OR
    NEW.planning_completed IS NOT OLD.planning_completed OR
    NEW.planning_deleted_at IS NOT OLD.planning_deleted_at OR
    NEW.branch IS NOT OLD.branch OR NEW.base_commit IS NOT OLD.base_commit OR
    NEW.parent_pr_id IS NOT OLD.parent_pr_id OR
    NEW.completion_request IS NOT OLD.completion_request OR
    NEW.completion_error IS NOT OLD.completion_error OR
    NEW.planning_due_date IS NOT OLD.planning_due_date OR
    NEW.checkout_machine_id IS NOT OLD.checkout_machine_id OR
    NEW.paused IS NOT OLD.paused OR NEW.shipped_at IS NOT OLD.shipped_at OR
    NEW.ship_lf_process_id IS NOT OLD.ship_lf_process_id OR
    NEW.ship_restarts IS NOT OLD.ship_restarts OR
    NEW.ship_approved_lf_process_id IS NOT OLD.ship_approved_lf_process_id OR
    NEW.ship_stopped_at IS NOT OLD.ship_stopped_at OR
    NEW.ship_stopped_lf_process_id IS NOT OLD.ship_stopped_lf_process_id OR
    NEW.regressed_in IS NOT OLD.regressed_in OR
    NEW.ship_stopped_person IS NOT OLD.ship_stopped_person OR
    (NEW.pm_snapshot_synced_at IS NULL) IS NOT (OLD.pm_snapshot_synced_at IS NULL)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='planning';
END;

-- leaving: plan_refs LOO-1187
-- leaving: plan_stamps LOO-1187
-- The carrier='git' rows leave with plan_refs at contract.
-- leaving: plan_carriers.sent_seq LOO-1187
-- leaving: plan_carriers.scope LOO-1187

DROP INDEX plan_changes_scope;


-- Retire unanswered tracker edits and keep their saved payloads in history.
ALTER TABLE tracker_actions ADD COLUMN retired_at INTEGER;
-- Released builds kept open losses in task_changes and project_changes.
-- The queue migration carried only pending sends and left those receipts behind.
INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,base_json,phase,tracker,error,retired_at)
SELECT id,task_id,CASE WHEN field<>'deleted' THEN field END,
    CASE WHEN field='deleted' THEN 'delete' ELSE 'field' END,
    value_json,base_json,'retired','linear','the tracker kept a different value',unixepoch()
FROM task_changes WHERE acknowledged=0 AND conflict_json IS NOT NULL;
INSERT INTO tracker_actions(id,project_id,subject,kind,value_json,base_json,phase,tracker,error,retired_at)
SELECT id,project_id,CASE WHEN field<>'task_order' THEN field END,
    CASE WHEN field='task_order' THEN 'order' ELSE 'field' END,
    value_json,base_json,'retired','linear','the tracker kept a different value',unixepoch()
FROM project_changes WHERE acknowledged=0 AND conflict_json IS NOT NULL;
UPDATE task_changes SET acknowledged=1 WHERE acknowledged=0 AND conflict_json IS NOT NULL;
UPDATE project_changes SET acknowledged=1 WHERE acknowledged=0 AND conflict_json IS NOT NULL;

UPDATE tracker_actions SET phase='retired', retired_at=unixepoch(),
    error='the tracker kept a different value'
WHERE phase='conflicted';
-- The comment thread can still show the original text beside a changed comment.
UPDATE tracker_actions SET error='the tracker kept a different comment'
WHERE kind='comment' AND phase='retired' AND conflict_json IS NOT NULL;
DROP INDEX tracker_actions_conflicted;
CREATE INDEX tracker_actions_recent_retirements ON tracker_actions(retired_at)
    WHERE phase='retired' AND retired_at IS NOT NULL;

DROP TRIGGER store_revision_tracker_actions_update;
CREATE TRIGGER store_revision_tracker_actions_update AFTER UPDATE ON tracker_actions
WHEN NEW.seq IS NOT OLD.seq OR NEW.id IS NOT OLD.id OR
    NEW.wave_id IS NOT OLD.wave_id OR NEW.project_id IS NOT OLD.project_id OR
    NEW.task_id IS NOT OLD.task_id OR NEW.subject IS NOT OLD.subject OR
    NEW.kind IS NOT OLD.kind OR NEW.value_json IS NOT OLD.value_json OR
    NEW.base_json IS NOT OLD.base_json OR NEW.retired_at IS NOT OLD.retired_at OR
    NEW.conflict_json IS NOT OLD.conflict_json OR
    NEW.phase IS NOT OLD.phase OR NEW.tracker IS NOT OLD.tracker OR
    NEW.remote_id IS NOT OLD.remote_id OR
    NEW.confirmed_revision IS NOT OLD.confirmed_revision OR
    NEW.error IS NOT OLD.error OR NEW.sent_at IS NOT OLD.sent_at OR
    (NEW.looked_at IS NULL) IS NOT (OLD.looked_at IS NULL)
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- leaving: tracker_actions.conflict_json LOO-1187
