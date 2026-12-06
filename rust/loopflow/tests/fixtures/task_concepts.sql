-- Complete planning and delivery facts for the cross-client Task scenario.
UPDATE projects SET project_slug='project',project_summary='',description='',updated_at=1;
UPDATE tasks SET planning_state='unstarted' WHERE issue_identifier='FIX-2';
UPDATE tasks SET planning_state='canceled' WHERE issue_identifier='FIX-3';
UPDATE workspaces SET branch='fix-2',base_commit='base' WHERE work_id='task_22222222222222222222222222222222';
INSERT INTO pull_requests(id,task_id,workspace_id,sequence,slug,branch,base_commit,created_at,updated_at)
SELECT 'pr_22222222222222222222222222222222',work_id,id,1,'fix-2',branch,base_commit,1,1
FROM workspaces WHERE work_id='task_22222222222222222222222222222222';
