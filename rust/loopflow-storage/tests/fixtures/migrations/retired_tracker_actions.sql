INSERT INTO repository_plans(id,repo,selected) VALUES('retirement-repo','/repo',1);
INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,created_at)
VALUES('retirement-task','retirement-repo','TEST-1','Current title',1);
INSERT INTO task_changes(id,task_id,value_json,conflict_json,attempted,acknowledged)
VALUES('released-loss','retirement-task','{"field":"task_title","value":"Earlier title"}',
       '{"value":{"field":"task_title","value":"Current title"}}',1,0);
INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,conflict_json,phase,tracker)
VALUES('unreleased-loss','retirement-task','task_description','field',
       '{"field":"task_description","value":"Earlier description"}',
       '{"value":{"field":"task_description","value":"Current description"}}','conflicted','linear');
INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,phase,tracker)
VALUES('still-sent','retirement-task','task_assignee','field',
       '{"field":"task_assignee","value":null}','sent','linear');
