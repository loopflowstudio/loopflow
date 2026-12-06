-- A repository ID can also be a planning alias for this path. Only the
-- selected ID places new work here; backfilled Work keeps its original ID.
CREATE VIEW repo_paths AS
SELECT id AS repo_id, repo AS path FROM repository_plans WHERE selected=1;

CREATE TABLE workspaces (
    id TEXT PRIMARY KEY NOT NULL,
    work_id TEXT REFERENCES tasks(id),
    repo_id TEXT NOT NULL REFERENCES repository_plans(id),
    path TEXT NOT NULL CHECK(path!=''),
    branch TEXT NOT NULL,
    base_commit TEXT NOT NULL,
    slug TEXT NOT NULL,
    stack_parent_work_id TEXT REFERENCES tasks(id),
    stack_parent_branch TEXT,
    created_at INTEGER NOT NULL,
    ended_at INTEGER
);
CREATE UNIQUE INDEX workspaces_live_path ON workspaces(path) WHERE ended_at IS NULL;
CREATE UNIQUE INDEX workspaces_live_work_repo ON workspaces(work_id,repo_id)
    WHERE ended_at IS NULL AND work_id IS NOT NULL;

-- The old checkout record had no timestamps. The Task creation is the
-- earliest it could have been placed, and this migration records already
-- retired checkouts as ended now. due_at was a deadline, not an end receipt.
INSERT INTO workspaces(id,work_id,repo_id,path,branch,base_commit,slug,
                       stack_parent_work_id,stack_parent_branch,created_at,ended_at)
SELECT c.workspace_id,c.task_id,t.repository_id,c.worktree,c.branch,c.base_commit,c.workspace_slug,
       p.task_id,p.branch,t.created_at,CASE WHEN r.task_id IS NOT NULL THEN unixepoch() END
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
    OR NEW.stack_parent_branch IS NOT OLD.stack_parent_branch OR NEW.created_at IS NOT OLD.created_at
    OR NEW.ended_at IS NOT OLD.ended_at
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates'); END;
CREATE TRIGGER store_revision_workspaces_delete AFTER DELETE ON workspaces
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates'); END;
