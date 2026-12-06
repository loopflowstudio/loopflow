INSERT INTO waves(id,name,repo,created_at,parent_wave_id) VALUES
    ('99999999-9999-4999-8999-999999999999','Platform','/repo',2,NULL),
    ('11111111-1111-4111-8111-111111111111','sync','/repo',3,'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'),
    ('22222222-2222-4222-8222-222222222222','Sync','/repo',4,'99999999-9999-4999-8999-999999999999');

INSERT INTO projects(id,wave_id,external_project_id,created_at,project_summary) VALUES
    ('proj_99999999999949998999999999999999','99999999-9999-4999-8999-999999999999','losing-project',2,'Other platform'),
    ('proj_22222222222242228222222222222222','22222222-2222-4222-8222-222222222222',NULL,4,'Another sync');

INSERT INTO tasks(id,repository_id,project_id,issue_identifier,issue_title,created_at,planning_branch_name) VALUES
    ('task_44444444444444444444444444444444','repo_11111111111111111111111111111111',
      'proj_22222222222242228222222222222222','PROOF-4','Keep running',5,'saved-branch');
INSERT INTO task_checkouts(task_id,worktree,branch) VALUES
    ('task_44444444444444444444444444444444','/repo.running','checkout-branch');
INSERT INTO graph_processes(lf_process_id,graph,compiled,task_id,started_at) VALUES
    ('running-graph','code','{}','task_44444444444444444444444444444444',6);

INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at) VALUES
    ('mem_44444444444444444444444444444444','/repo','wave','22222222-2222-4222-8222-222222222222',
     'Keep the discarded name’s note','fixture',7,7);
INSERT INTO tracker_actions(id,project_id,subject,kind,value_json,phase,tracker) VALUES
    ('99999999-9999-4999-8999-999999999999','proj_99999999999949998999999999999999',
     'project_summary','field','{"field":"project_summary","value":"Another title"}','sent','linear');
