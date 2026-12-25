-- The Hub partition is a repository channel, or NULL for Personal planning.
-- Released Task writers still supply repository_id through the cutover.
-- leaving: tasks.repository_id LOO-1279
ALTER TABLE tasks ADD COLUMN sync_channel TEXT REFERENCES repository_plans(id);
UPDATE tasks SET sync_channel=repository_id WHERE repository_id IS NOT NULL;
CREATE INDEX idx_tasks_sync_channel ON tasks(sync_channel);

CREATE TRIGGER task_sync_channel_insert AFTER INSERT ON tasks
WHEN NEW.sync_channel IS NULL AND NEW.repository_id IS NOT NULL
BEGIN
    UPDATE tasks SET sync_channel=NEW.repository_id WHERE id=NEW.id;
END;

CREATE TRIGGER task_sync_channel_insert_matches BEFORE INSERT ON tasks
WHEN NEW.sync_channel IS NOT NULL AND NEW.sync_channel IS NOT NEW.repository_id
BEGIN SELECT RAISE(ABORT, 'Work sync channel must match the repository channel'); END;

CREATE TRIGGER task_sync_channel_is_fixed BEFORE UPDATE OF sync_channel ON tasks
WHEN NEW.sync_channel IS NOT OLD.sync_channel
 AND (OLD.sync_channel IS NOT NULL OR NEW.sync_channel IS NOT NEW.repository_id)
BEGIN SELECT RAISE(ABORT, 'Work sync channel cannot change'); END;

DROP TRIGGER store_revision_tasks_update;
CREATE TRIGGER store_revision_tasks_update AFTER UPDATE ON tasks
WHEN NEW.id IS NOT OLD.id OR NEW.repository_id IS NOT OLD.repository_id OR
    NEW.sync_channel IS NOT OLD.sync_channel OR
    NEW.remote_url IS NOT OLD.remote_url OR
    NEW.project_id IS NOT OLD.project_id OR
    NEW.parent_task_id IS NOT OLD.parent_task_id OR
    NEW.short_name IS NOT OLD.short_name COLLATE BINARY OR
    NEW.superseded_by_id IS NOT OLD.superseded_by_id OR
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

-- Older writers can still produce more than one link per modality. Keep this
-- lookup non-unique until those writers have retired.
CREATE INDEX idx_work_links_active_modality ON work_links(work_id,domain)
    WHERE unlinked_at IS NULL;

CREATE INDEX work_local_paused ON work_local(paused_at) WHERE paused_at IS NOT NULL;
CREATE INDEX agent_limit_recoveries_waiting ON agent_limit_recoveries(retry_at)
    WHERE retry_at IS NOT NULL;
