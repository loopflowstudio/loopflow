INSERT INTO repository_plans(id,repo,selected) VALUES
    ('repo_11111111111111111111111111111111','/repo',1),
    ('repo_22222222222222222222222222222222','/repo',0);
INSERT INTO waves(id,name,repo,created_at,retired_at,retirement_reason,work_state,work_terminal_at)
VALUES('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','platform','/repo',1,NULL,NULL,'ready',NULL),
    ('bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb','runtime','/repo',1,NULL,NULL,'ready',NULL),
    ('cccccccc-cccc-4ccc-8ccc-cccccccccccc','finished','/repo',1,23,'closed','abandoned',23);
INSERT INTO projects(id,wave_id,external_project_id,created_at,project_summary,description) VALUES
    ('proj_eeeeeeeeeeee4eee8eeeeeeeeeeeeeee','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',
        'extra-project',2,'Extra project','Separate tracker description'),
    ('proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',
        'held-project',3,'Held project','Shared brief'),
    ('proj_bbbbbbbbbbbb4bbb8bbbbbbbbbbbbbbb','bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
        NULL,3,'','Runtime brief');

INSERT INTO tasks(id,repository_id,project_id,parent_task_id,external_issue_id,issue_identifier,
                  issue_title,created_at,planning_state,planning_completed,planning_completed_at) VALUES
    ('task_11111111111111111111111111111111','repo_11111111111111111111111111111111',
        'proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa',NULL,'held-issue','PROOF-1','In the held Project',4,'unstarted',0,NULL),
    ('task_22222222222222222222222222222222','repo_22222222222222222222222222222222',
        'proj_eeeeeeeeeeee4eee8eeeeeeeeeeeeeee',NULL,'extra-issue','PROOF-2','In the extra Project',4,'unstarted',0,NULL),
    ('task_33333333333333333333333333333333','repo_11111111111111111111111111111111',
        'proj_bbbbbbbbbbbb4bbb8bbbbbbbbbbbbbbb','task_22222222222222222222222222222222',
        NULL,'lf-3333','Cross-Project child',5,'completed',1,'1970-01-01T00:00:42Z');

INSERT INTO tracker_items(repo,tracker,id,identifier,observed_at)
VALUES('/repo','asana','extra-issue','PROOF-2',6);

INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at) VALUES
    ('mem_11111111111111111111111111111111','/repo','project','proj_eeeeeeeeeeee4eee8eeeeeeeeeeeeeee',
        'Remember at the Wave','fixture',7,7),
    ('mem_22222222222222222222222222222222','/repo','task','task_22222222222222222222222222222222',
        'Remember at the parent Task','fixture',7,7),
    ('mem_33333333333333333333333333333333','/repo','repository',NULL,
        'Remember at the repository','fixture',7,7);
