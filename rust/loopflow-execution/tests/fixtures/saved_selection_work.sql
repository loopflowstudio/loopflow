-- Current Work for selection readers; the released frontier remains in migrations/saved_selection_work.sql.
INSERT INTO repository_plans(id,repo,selected) VALUES('repo_11111111111111111111111111111111','/repo',1);
INSERT INTO waves(id,name,repo,created_at) VALUES('11111111-1111-1111-1111-111111111111','Product','/repo',1),('22222222-2222-2222-2222-222222222222','Empty','/repo',2);
INSERT INTO tasks(repository_id,id,parent_task_id,short_name,issue_identifier,issue_title,created_at,updated_at,planning_state)
SELECT r.id,w.id,r.id,w.name,w.id,w.name,w.created_at,w.created_at,'planned'
FROM waves w JOIN repository_plans r ON r.repo=w.repo;
INSERT INTO projects(id,wave_id,created_at,project_name,status) VALUES('proj_11111111111111111111111111111111','11111111-1111-1111-1111-111111111111',1,'Project','started');
INSERT INTO tasks(repository_id,id,project_id,issue_identifier,issue_title,created_at,updated_at,planning_state,planning_rank)
VALUES
('repo_11111111111111111111111111111111','task_11111111111111111111111111111111','proj_11111111111111111111111111111111','FIX-1','Started, no checkout',1,1,NULL,1),
('repo_11111111111111111111111111111111','task_22222222222222222222222222222222','proj_11111111111111111111111111111111','FIX-2','Idle',1,1,NULL,2),
('repo_11111111111111111111111111111111','task_33333333333333333333333333333333','proj_11111111111111111111111111111111','FIX-3','Backlog',1,1,NULL,3),
('repo_11111111111111111111111111111111','task_44444444444444444444444444444444','proj_11111111111111111111111111111111','FIX-4','Done',1,1,'completed',4);
INSERT INTO workspaces(work_id,repo_id,path)
SELECT id,repository_id,'/repo/fix-2' FROM tasks WHERE issue_identifier='FIX-2';

INSERT INTO task_events(task_id,kind_json,created_at)
SELECT id,'{"kind":"started"}',1 FROM tasks WHERE issue_identifier IN ('FIX-1','FIX-2','FIX-4');
INSERT INTO task_ownership(id,task_id,kind,person,machine_id,at,ordered_at,writer_machine_id,written_here)
SELECT 'own_'||substr(id,6),id,'recorded',NULL,NULL,1,1000,(SELECT id FROM machines WHERE is_local=1),1 FROM tasks WHERE issue_identifier IN ('FIX-1','FIX-2','FIX-4');
UPDATE tasks SET issue_description='',workspace_slug='';
