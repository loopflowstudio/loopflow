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
    parent_pr_id TEXT REFERENCES task_prs(id),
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

-- The current PR follows the checkout's branch, base and parent.
CREATE TRIGGER workspace_to_pr_insert AFTER INSERT ON workspaces
BEGIN
 UPDATE task_prs SET branch=NEW.branch, base_commit=NEW.base_commit,
 parent_pr_id=NEW.parent_pr_id WHERE task_id=NEW.work_id AND historical=0
 AND merge_commit IS NULL AND abandoned_at IS NULL;
END;
CREATE TRIGGER workspace_to_pr_update AFTER UPDATE OF work_id,branch,base_commit,parent_pr_id ON workspaces
BEGIN
 UPDATE task_prs SET branch=NEW.branch, base_commit=NEW.base_commit,
 parent_pr_id=NEW.parent_pr_id WHERE task_id=NEW.work_id AND historical=0
 AND merge_commit IS NULL AND abandoned_at IS NULL;
END;

-- A current PR matches this Machine's checkout; with no checkout here it
-- carries no placement.
DROP TRIGGER IF EXISTS task_pr_placement_insert;
DROP TRIGGER IF EXISTS task_pr_placement_update;
CREATE TRIGGER task_pr_placement_insert BEFORE INSERT ON task_prs WHEN NEW.historical=0
AND NOT EXISTS(SELECT 1 FROM workspaces c WHERE c.work_id=NEW.task_id AND c.ended_at IS NULL AND c.branch=NEW.branch
    AND c.base_commit=NEW.base_commit AND c.parent_pr_id IS NEW.parent_pr_id)
AND (EXISTS(SELECT 1 FROM workspaces c WHERE c.work_id=NEW.task_id AND c.ended_at IS NULL)
    OR NEW.branch!='' OR NEW.base_commit!='' OR NEW.parent_pr_id IS NOT NULL)
BEGIN SELECT RAISE(ABORT, 'Task PR placement differs from Task'); END;
CREATE TRIGGER task_pr_placement_update BEFORE UPDATE OF branch,base_commit,parent_pr_id ON task_prs
WHEN NEW.historical=0
AND NOT EXISTS(SELECT 1 FROM workspaces c WHERE c.work_id=NEW.task_id AND c.ended_at IS NULL AND c.branch=NEW.branch
    AND c.base_commit=NEW.base_commit AND c.parent_pr_id IS NEW.parent_pr_id)
AND (EXISTS(SELECT 1 FROM workspaces c WHERE c.work_id=NEW.task_id AND c.ended_at IS NULL)
    OR NEW.branch!='' OR NEW.base_commit!='' OR NEW.parent_pr_id IS NOT NULL)
BEGIN SELECT RAISE(ABORT, 'Task PR placement differs from Task'); END;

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
UPDATE pr_landings
SET workspace_id=(
    SELECT w.id FROM workspaces w WHERE w.path=pr_landings.worktree
    AND w.branch=pr_landings.branch AND w.work_id=pr_landings.task_id
)
WHERE task_id IS NOT NULL;
CREATE INDEX pr_landings_workspace_pr ON pr_landings(workspace_id,pr_number,updated_at DESC,id DESC)
    WHERE workspace_id IS NOT NULL;
CREATE INDEX pr_landings_pr_head ON pr_landings(repo,pr_number,requested_head_sha,created_at DESC);
