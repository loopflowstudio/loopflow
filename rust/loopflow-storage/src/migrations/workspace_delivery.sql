-- A repository ID can also be a planning alias for this path. Only the
-- selected ID places new work here; backfilled Work keeps its original ID.
CREATE VIEW repo_paths AS
SELECT id AS repo_id, repo AS path FROM repository_plans WHERE selected=1;

-- leaving: task_checkouts LOO-1273
CREATE TABLE workspaces (
    id TEXT PRIMARY KEY NOT NULL DEFAULT ('ws_' || lower(hex(randomblob(16)))),
    work_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    repo_id TEXT NOT NULL REFERENCES repository_plans(id),
    path TEXT NOT NULL CHECK(path!=''),
    branch TEXT NOT NULL DEFAULT '',
    base_commit TEXT NOT NULL DEFAULT '',
    slug TEXT NOT NULL DEFAULT '',
    stack_parent_work_id TEXT REFERENCES tasks(id),
    stack_parent_branch TEXT,
    parent_pr_id TEXT REFERENCES pull_requests(id),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    ended_at INTEGER
);
CREATE UNIQUE INDEX workspaces_live_path ON workspaces(path) WHERE ended_at IS NULL;
CREATE INDEX workspaces_live_root ON workspaces(rtrim(path,'/'))
    WHERE ended_at IS NULL AND work_id IS NOT NULL;
CREATE INDEX workspaces_repo_branch ON workspaces(repo_id,branch);
CREATE INDEX workspaces_work ON workspaces(work_id) WHERE work_id IS NOT NULL;
CREATE INDEX workspaces_stack_parent ON workspaces(stack_parent_work_id) WHERE stack_parent_work_id IS NOT NULL;
CREATE INDEX workspaces_parent_pr ON workspaces(parent_pr_id) WHERE parent_pr_id IS NOT NULL;
CREATE INDEX workspaces_live_branch ON workspaces(branch) WHERE ended_at IS NULL AND work_id IS NOT NULL;
CREATE UNIQUE INDEX workspaces_live_work_repo ON workspaces(work_id,repo_id)
    WHERE ended_at IS NULL AND work_id IS NOT NULL;

-- leaving: task_prs LOO-1273
-- Keep the Work association for projections and for history without an exact
-- checkout. A branch mismatch is not evidence that two placements were one.
CREATE TABLE pull_requests (
    id TEXT PRIMARY KEY,
    workspace_id TEXT REFERENCES workspaces(id),
    task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL CHECK (sequence >= 1),
    slug TEXT NOT NULL,
    branch TEXT NOT NULL,
    base_commit TEXT NOT NULL,
    publication_requested_at INTEGER,
    github_number INTEGER CHECK (github_number > 0),
    github_url TEXT,
    merge_commit TEXT,
    abandoned_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    github_head_sha TEXT,
    ci_observation TEXT,
    parent_pr_id TEXT REFERENCES pull_requests(id),
    github_observation TEXT,
    linear_attachment_id TEXT,
    linear_comment_id TEXT,
    linear_link_error TEXT,
    merge_mode TEXT CHECK (merge_mode IN ('user', 'auto')),
    merge_requested_at INTEGER,
    merge_head_sha TEXT CHECK (merge_head_sha IS NULL OR length(trim(merge_head_sha)) > 0),
    merged_at INTEGER,
    merge_tracking_complete INTEGER NOT NULL DEFAULT 1 CHECK(merge_tracking_complete IN (0,1)),
    pr_title TEXT, pr_body TEXT, pr_copy_head_sha TEXT,
    historical INTEGER NOT NULL DEFAULT 0 CHECK(historical IN (0,1)),
    UNIQUE (task_id, sequence),
    CHECK (workspace_id IS NOT NULL OR task_id IS NOT NULL),
    CHECK ((github_number IS NULL) = (github_url IS NULL)),
    CHECK (github_number IS NULL OR publication_requested_at IS NOT NULL),
    CHECK (merge_commit IS NULL OR github_number IS NOT NULL),
    CHECK (merge_commit IS NULL OR abandoned_at IS NULL),
    CHECK ((merge_mode IS NULL) = (merge_requested_at IS NULL)),
    CHECK ((merge_mode IS NULL) = (merge_head_sha IS NULL)),
    CHECK (merge_mode IS NULL OR github_number IS NOT NULL),
    CHECK (merge_mode IS NULL OR merge_head_sha = github_head_sha)
);

-- The old checkout record had no timestamps. The Task creation is the
-- earliest it could have been placed, and this migration records already
-- retired checkouts as ended now. due_at was a deadline, not an end receipt.
INSERT INTO workspaces(id,work_id,repo_id,path,branch,base_commit,slug,
                       stack_parent_work_id,stack_parent_branch,parent_pr_id,created_at,ended_at)
SELECT c.workspace_id,c.task_id,t.repository_id,c.worktree,c.branch,c.base_commit,c.workspace_slug,
       p.task_id,p.branch,c.parent_pr_id,t.created_at,CASE WHEN r.task_id IS NOT NULL THEN unixepoch() END
FROM task_checkouts c
JOIN tasks t ON t.id=c.task_id
LEFT JOIN task_prs p ON p.id=c.parent_pr_id
LEFT JOIN task_retirements r ON r.task_id=c.task_id AND r.phase='retired'
    AND r.checkout=c.worktree AND r.branch=c.branch;

INSERT INTO pull_requests(workspace_id,id,task_id,sequence,slug,branch,base_commit,publication_requested_at,github_number,
    github_url,merge_commit,abandoned_at,created_at,updated_at,github_head_sha,ci_observation,
    parent_pr_id,github_observation,linear_attachment_id,linear_comment_id,linear_link_error,
    merge_mode,merge_requested_at,merge_head_sha,merged_at,merge_tracking_complete,
    pr_title,pr_body,pr_copy_head_sha,historical)
SELECT (SELECT id FROM workspaces WHERE work_id=p.task_id AND branch=p.branch),id,task_id,sequence,slug,branch,base_commit,publication_requested_at,github_number,
    github_url,merge_commit,abandoned_at,created_at,updated_at,github_head_sha,ci_observation,
    parent_pr_id,github_observation,linear_attachment_id,linear_comment_id,linear_link_error,
    merge_mode,merge_requested_at,merge_head_sha,merged_at,merge_tracking_complete,
    pr_title,pr_body,pr_copy_head_sha,historical
FROM task_prs p;

CREATE UNIQUE INDEX pull_requests_current_workspace ON pull_requests(workspace_id)
    WHERE historical=0 AND workspace_id IS NOT NULL;
CREATE UNIQUE INDEX pull_requests_current_unplaced_work ON pull_requests(task_id)
    WHERE historical=0 AND workspace_id IS NULL;
CREATE INDEX pull_requests_workspace ON pull_requests(workspace_id) WHERE workspace_id IS NOT NULL;
CREATE INDEX pull_requests_branch ON pull_requests(branch);
CREATE INDEX pull_requests_parent ON pull_requests(parent_pr_id) WHERE parent_pr_id IS NOT NULL;

CREATE TRIGGER pull_request_history_immutable BEFORE UPDATE ON pull_requests WHEN OLD.historical=1
BEGIN SELECT RAISE(ABORT, 'historical Task PRs are read-only'); END;
CREATE TRIGGER pull_request_history_no_delete BEFORE DELETE ON pull_requests WHEN OLD.historical=1
BEGIN SELECT RAISE(ABORT, 'historical Task PRs are read-only'); END;
CREATE TRIGGER pull_request_history_no_insert BEFORE INSERT ON pull_requests WHEN NEW.historical=1
BEGIN SELECT RAISE(ABORT, 'only migration can create historical Task PRs'); END;
CREATE TRIGGER pull_request_history_no_mark BEFORE UPDATE OF historical ON pull_requests
WHEN NEW.historical<>OLD.historical AND NOT (
 OLD.historical=0 AND NEW.historical=1
 AND (NEW.merge_commit IS NOT NULL OR NEW.abandoned_at IS NOT NULL))
BEGIN SELECT RAISE(ABORT, 'only settled Task PRs can become history'); END;
CREATE TRIGGER pull_requests_preserve_merged_at BEFORE UPDATE OF merged_at ON pull_requests
WHEN OLD.merged_at IS NOT NULL AND NEW.merged_at IS NOT OLD.merged_at
BEGIN SELECT RAISE(ABORT, 'Task PR merge evidence is immutable'); END;

CREATE TRIGGER store_revision_pull_requests_insert AFTER INSERT ON pull_requests
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_pull_requests_update AFTER UPDATE ON pull_requests
WHEN NEW.id IS NOT OLD.id OR NEW.workspace_id IS NOT OLD.workspace_id OR NEW.task_id IS NOT OLD.task_id
    OR NEW.sequence IS NOT OLD.sequence OR NEW.slug IS NOT OLD.slug OR NEW.branch IS NOT OLD.branch
    OR NEW.base_commit IS NOT OLD.base_commit OR NEW.publication_requested_at IS NOT OLD.publication_requested_at
    OR NEW.github_number IS NOT OLD.github_number OR NEW.github_url IS NOT OLD.github_url
    OR NEW.merge_commit IS NOT OLD.merge_commit OR NEW.abandoned_at IS NOT OLD.abandoned_at
    OR NEW.created_at IS NOT OLD.created_at OR NEW.updated_at IS NOT OLD.updated_at
    OR NEW.github_head_sha IS NOT OLD.github_head_sha OR NEW.ci_observation IS NOT OLD.ci_observation
    OR NEW.parent_pr_id IS NOT OLD.parent_pr_id OR NEW.github_observation IS NOT OLD.github_observation
    OR NEW.linear_attachment_id IS NOT OLD.linear_attachment_id OR NEW.linear_comment_id IS NOT OLD.linear_comment_id
    OR NEW.linear_link_error IS NOT OLD.linear_link_error OR NEW.merge_mode IS NOT OLD.merge_mode
    OR NEW.merge_requested_at IS NOT OLD.merge_requested_at OR NEW.merge_head_sha IS NOT OLD.merge_head_sha
    OR NEW.merged_at IS NOT OLD.merged_at OR NEW.merge_tracking_complete IS NOT OLD.merge_tracking_complete
    OR NEW.pr_title IS NOT OLD.pr_title OR NEW.pr_body IS NOT OLD.pr_body OR NEW.pr_copy_head_sha IS NOT OLD.pr_copy_head_sha
    OR NEW.historical IS NOT OLD.historical
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_pull_requests_delete AFTER DELETE ON pull_requests
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER task_update_pull_requests_merge AFTER UPDATE OF merge_commit ON pull_requests
WHEN NEW.merge_commit IS NOT OLD.merge_commit
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates'; END;

-- leaving: ci_incidents.pr_id LOO-1273
ALTER TABLE ci_incidents ADD COLUMN pull_request_id TEXT REFERENCES pull_requests(id) ON DELETE SET NULL;
UPDATE ci_incidents SET pull_request_id=pr_id WHERE pr_id IS NOT NULL;
CREATE INDEX ci_incidents_pull_request ON ci_incidents(pull_request_id,created_at) WHERE pull_request_id IS NOT NULL;

CREATE TRIGGER store_revision_workspaces_insert AFTER INSERT ON workspaces
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates'); END;
CREATE TRIGGER store_revision_workspaces_update AFTER UPDATE ON workspaces
WHEN NEW.id IS NOT OLD.id OR NEW.work_id IS NOT OLD.work_id OR NEW.repo_id IS NOT OLD.repo_id
    OR NEW.path IS NOT OLD.path OR NEW.branch IS NOT OLD.branch OR NEW.base_commit IS NOT OLD.base_commit
    OR NEW.slug IS NOT OLD.slug OR NEW.stack_parent_work_id IS NOT OLD.stack_parent_work_id
    OR NEW.stack_parent_branch IS NOT OLD.stack_parent_branch OR NEW.parent_pr_id IS NOT OLD.parent_pr_id
    OR NEW.created_at IS NOT OLD.created_at
    OR NEW.ended_at IS NOT OLD.ended_at
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates'); END;
CREATE TRIGGER store_revision_workspaces_delete AFTER DELETE ON workspaces
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates'); END;

-- A current unsettled PR follows its own Workspace, not another checkout
-- for the same Work. Old receipts retain their original comparison fork.
CREATE TRIGGER workspace_to_pr_update AFTER UPDATE OF branch,base_commit,parent_pr_id ON workspaces
BEGIN
 UPDATE pull_requests SET branch=NEW.branch, base_commit=NEW.base_commit,
 parent_pr_id=NEW.parent_pr_id WHERE workspace_id=NEW.id AND historical=0
 AND merge_commit IS NULL AND abandoned_at IS NULL;
END;

CREATE TRIGGER pull_request_placement_insert BEFORE INSERT ON pull_requests
WHEN NEW.workspace_id IS NOT NULL AND NOT EXISTS(
    SELECT 1 FROM workspaces w WHERE w.id=NEW.workspace_id AND w.work_id IS NEW.task_id
    AND w.ended_at IS NULL AND w.branch=NEW.branch AND w.base_commit=NEW.base_commit
    AND w.parent_pr_id IS NEW.parent_pr_id
)
BEGIN SELECT RAISE(ABORT, 'PR placement differs from Workspace'); END;

-- A replaced or removed checkout revokes queued retirement, as reopening does
-- through `cancel_task_retirement`.
CREATE TRIGGER cancel_task_retirement_workspace_update
AFTER UPDATE OF path,branch ON workspaces
WHEN NEW.path IS NOT OLD.path OR NEW.branch IS NOT OLD.branch
BEGIN DELETE FROM task_retirements WHERE task_id=NEW.work_id; END;
CREATE TRIGGER cancel_task_retirement_workspace_delete AFTER DELETE ON workspaces
BEGIN DELETE FROM task_retirements WHERE task_id=OLD.work_id; END;

-- An owned path is released by the exact retirement receipt, never by absence
-- from Git's current worktree list.
CREATE TRIGGER retire_owned_workspace AFTER UPDATE OF phase ON task_retirements
WHEN NEW.phase='retired' AND OLD.phase!='retired'
BEGIN
    UPDATE workspaces SET ended_at=unixepoch()
    WHERE work_id=NEW.task_id AND ended_at IS NULL AND path=NEW.checkout AND branch=NEW.branch;
END;

-- Bind only receipts whose old checkout, branch, and owner all still match.
-- Older receipts with no matching Workspace keep their recorded location.
-- The path and branch still serve receipts with no Workspace, including the
-- primary checkout. Mark them leaving only once those reads are retired.
ALTER TABLE pr_landings ADD COLUMN workspace_id TEXT REFERENCES workspaces(id);
ALTER TABLE pr_landings ADD COLUMN superseded_at INTEGER;
UPDATE pr_landings
SET workspace_id=(
    SELECT w.id FROM workspaces w WHERE w.path=pr_landings.worktree
    AND w.branch=pr_landings.branch AND w.work_id=pr_landings.task_id
)
WHERE task_id IS NOT NULL;
CREATE INDEX pr_landings_workspace_pr ON pr_landings(workspace_id,pr_number,updated_at DESC,id DESC)
    WHERE workspace_id IS NOT NULL AND superseded_at IS NULL;
CREATE INDEX pr_landings_pr_head ON pr_landings(repo,pr_number,requested_head_sha,created_at DESC);
CREATE INDEX pr_landings_pr_latest ON pr_landings(repo,pr_number,created_at)
    WHERE superseded_at IS NULL;
DROP INDEX idx_pr_landings_active;
CREATE UNIQUE INDEX idx_pr_landings_active ON pr_landings(repo,pr_number)
    WHERE state IN ('watching','repairing') AND superseded_at IS NULL;

-- Retry identities follow the receipt, including when a new attempt returns
-- to a head from an older landing. Retain all existing retry history.
UPDATE ci_incidents
SET identity='landing:' || landing_id || ':' || identity
WHERE landing_id IS NOT NULL AND identity LIKE 'github:ci:%';

CREATE TRIGGER canonical_pull_requests_insert BEFORE INSERT ON pull_requests
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: pull_requests') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.linear_attachment_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.linear_comment_id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'pr_' AS domain,NEW.id AS original
UNION ALL
SELECT 'pr_' AS domain,NEW.parent_pr_id AS original
),decoded AS MATERIALIZED (
 SELECT domain,original,CASE
 WHEN domain IN ('uuid','label','session') THEN original
 WHEN domain='task_or_uuid' AND lower(substr(original,1,5))='task_' THEN substr(original,6)
 WHEN domain='project_or_uuid' AND lower(substr(original,1,5))='proj_' THEN substr(original,6)
 WHEN domain IN ('task_or_uuid','project_or_uuid') THEN original
 WHEN lower(substr(original,1,length(domain)))=domain THEN substr(original,length(domain)+1)
 END AS suffix FROM incoming
), uuids AS MATERIALIZED (
 SELECT *,CASE WHEN length(suffix)=38 AND substr(suffix,1,1)='{' AND substr(suffix,-1)='}' THEN substr(suffix,2,36)
 WHEN length(suffix)=45 AND lower(substr(suffix,1,9))='urn:uuid:' THEN substr(suffix,10) ELSE suffix END AS uuid FROM decoded
)
 SELECT original,CASE
 WHEN domain='session' THEN CASE WHEN (length(original)=32 AND original NOT GLOB '*[^0-9a-fA-F]*') OR
 (length(original)=40 AND lower(substr(original,1,8))='session_' AND substr(original,9) NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original) ELSE original END
 WHEN domain='label' THEN CASE WHEN lower(substr(original,1,3))='lf-' AND length(original)>3 AND substr(original,4) NOT GLOB '*[^0-9a-fA-F]*' THEN lower(original)
 WHEN instr(original,'-')>1 AND substr(original,1,instr(original,'-')-1) NOT GLOB '*[^a-zA-Z0-9]*' AND length(substr(original,instr(original,'-')+1))>0 AND substr(original,instr(original,'-')+1) NOT GLOB '*[^0-9]*' THEN upper(original) ELSE original END
 WHEN (length(suffix)=32 AND suffix NOT GLOB '*[^0-9a-fA-F]*') OR (length(uuid)=36 AND substr(uuid,9,1)='-' AND substr(uuid,14,1)='-' AND substr(uuid,19,1)='-' AND substr(uuid,24,1)='-' AND length(replace(uuid,'-',''))=32 AND replace(uuid,'-','') NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original)
 ELSE original END AS canonical FROM uuids WHERE domain IS NOT NULL
 ) WHERE original IS NOT canonical;
END;

CREATE TRIGGER canonical_pull_requests_update BEFORE UPDATE OF linear_attachment_id,linear_comment_id,task_id,id,parent_pr_id ON pull_requests
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: pull_requests') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.linear_attachment_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.linear_comment_id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'pr_' AS domain,NEW.id AS original
UNION ALL
SELECT 'pr_' AS domain,NEW.parent_pr_id AS original
),decoded AS MATERIALIZED (
 SELECT domain,original,CASE
 WHEN domain IN ('uuid','label','session') THEN original
 WHEN domain='task_or_uuid' AND lower(substr(original,1,5))='task_' THEN substr(original,6)
 WHEN domain='project_or_uuid' AND lower(substr(original,1,5))='proj_' THEN substr(original,6)
 WHEN domain IN ('task_or_uuid','project_or_uuid') THEN original
 WHEN lower(substr(original,1,length(domain)))=domain THEN substr(original,length(domain)+1)
 END AS suffix FROM incoming
), uuids AS MATERIALIZED (
 SELECT *,CASE WHEN length(suffix)=38 AND substr(suffix,1,1)='{' AND substr(suffix,-1)='}' THEN substr(suffix,2,36)
 WHEN length(suffix)=45 AND lower(substr(suffix,1,9))='urn:uuid:' THEN substr(suffix,10) ELSE suffix END AS uuid FROM decoded
)
 SELECT original,CASE
 WHEN domain='session' THEN CASE WHEN (length(original)=32 AND original NOT GLOB '*[^0-9a-fA-F]*') OR
 (length(original)=40 AND lower(substr(original,1,8))='session_' AND substr(original,9) NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original) ELSE original END
 WHEN domain='label' THEN CASE WHEN lower(substr(original,1,3))='lf-' AND length(original)>3 AND substr(original,4) NOT GLOB '*[^0-9a-fA-F]*' THEN lower(original)
 WHEN instr(original,'-')>1 AND substr(original,1,instr(original,'-')-1) NOT GLOB '*[^a-zA-Z0-9]*' AND length(substr(original,instr(original,'-')+1))>0 AND substr(original,instr(original,'-')+1) NOT GLOB '*[^0-9]*' THEN upper(original) ELSE original END
 WHEN (length(suffix)=32 AND suffix NOT GLOB '*[^0-9a-fA-F]*') OR (length(uuid)=36 AND substr(uuid,9,1)='-' AND substr(uuid,14,1)='-' AND substr(uuid,19,1)='-' AND substr(uuid,24,1)='-' AND length(replace(uuid,'-',''))=32 AND replace(uuid,'-','') NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original)
 ELSE original END AS canonical FROM uuids WHERE domain IS NOT NULL
 ) WHERE original IS NOT canonical;
END;
