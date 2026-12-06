-- Extends unify_work_tree_seed.sql with the observed v1 shadow shape.
INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,created_at,updated_at,
                  planning_state,planning_revision,parent_task_id)
VALUES
    ('repo_11111111111111111111111111111111','repo_11111111111111111111111111111111',
     'repo_11111111111111111111111111111111','Imported repository',10,10,'planned',1,NULL),
    ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','repo_11111111111111111111111111111111',
     'work:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','Imported Wave',10,10,'started',1,
     'repo_11111111111111111111111111111111');

WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<12)
INSERT INTO tasks(id,repository_id,issue_identifier,created_at,parent_task_id)
SELECT printf('task_%032x',1000+n),'repo_11111111111111111111111111111111',
       printf('lf-%x',1000+n),11,
       CASE WHEN n<=10 THEN 'repo_11111111111111111111111111111111'
            ELSE 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa' END
FROM ids;

INSERT INTO repository_plans(id,repo,selected)
VALUES ('repo_33333333333333333333333333333333','/other',1);
INSERT INTO plan_carriers(repo,carrier,peer,seen_seq,bootstrapped) VALUES
    ('/repo','hub','home_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',25642,1),
    ('/repo','git','origin',42,0),
    ('/other','hub','home_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',31,1);

INSERT INTO plan_changes(seq,repo,owner_table,owner_id) VALUES
    (10,'/repo','tasks','repo_11111111111111111111111111111111'),
    (11,'/repo','tasks','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'),
    (12,'/repo','waves','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'),
    (13,'/repo','tasks','task_11111111111111111111111111111111');
INSERT INTO plan_unsent(repo,owner_table,owner_id,field) VALUES
    ('/repo','waves','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','wave_name'),
    ('/repo','tasks','task_11111111111111111111111111111111','task_title');
INSERT INTO work_memories(id,repo,owner_kind,owner_id,body,source,created_at,updated_at)
VALUES ('mem_44444444444444444444444444444444','/repo','wave','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',
        'A note on the legacy Wave','fixture',7,7);
