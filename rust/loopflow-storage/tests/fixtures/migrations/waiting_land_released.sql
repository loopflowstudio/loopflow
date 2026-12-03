INSERT INTO repository_plans(id,repo,selected) VALUES('repo_landing','/repo',1);
INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
VALUES('task_landing','repo_landing','LAND-1',1);
INSERT INTO task_graphs(task_id,graph,step,updated_at)
VALUES('task_landing','{"name":"deliver","steps":[{"Command":{"item":{"command":"land","args":["--wait-and-fix"]},"sources":["deliver"]}}]}','land --wait-and-fix',2);
