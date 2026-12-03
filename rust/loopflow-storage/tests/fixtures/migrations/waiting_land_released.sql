INSERT INTO repository_plans(id,repo,selected) VALUES('repo_landing','/repo',1);
INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
VALUES('task_landing','repo_landing','LAND-1',1);
INSERT INTO task_graphs(task_id,graph,step,updated_at)
VALUES('task_landing','{"name":"deliver","steps":[{"Command":{"item":{"command":"land","args":["--wait-and-fix"]},"sources":["deliver"]}}]}','land --wait-and-fix',2);
INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
VALUES('task_landing_args','repo_landing','LAND-2',1);
INSERT INTO task_graphs(task_id,graph,step,updated_at)
VALUES('task_landing_args','{"name":"ship","steps":[
    {"Command":{"item":{"command":"steer","args":["LAND-1","--","--wait-and-fix"]},"sources":["ship"]}},
    {"Command":{"item":{"command":"land","args":["--wait-and-fix","--title","Ship","--body","Body"]},"sources":["ship"]}},
    {"Xor":{"router":{"name":"route"},"paths":{"ship.direct":{"description":"Land now","steps":[
        {"Command":{"item":{"command":"land","args":["-a","claude","--wait-and-fix"]},"sources":["ship"]}}
    ]}},"sources":["ship"]}}
]}','land --wait-and-fix --title Ship --body Body',2);
INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
VALUES('task_landing_prose','repo_landing','LAND-3',1);
INSERT INTO task_graphs(task_id,graph,step,updated_at)
VALUES('task_landing_prose','{"prose":["Run `lf land`", "--wait-and-fix", "pr-publish"]}','start',2);
INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
VALUES('task_publish','repo_landing','LAND-4',1);
INSERT INTO task_graphs(task_id,graph,step,updated_at)
VALUES('task_publish','{"name":"build","steps":[
    {"Skill":{"skill":{"name":"pr-publish","content":"Keep the captured prompt."},"interactive":false,"sources":["build"]}},
    {"Xor":{"router":{"name":"route"},"paths":{"review.pr":{"description":"Review first","steps":[
        {"Skill":{"skill":{"name":"pr-publish"},"interactive":true,"id":"publication-review","sources":["build"]}}
    ]}},"sources":["build"]}}
]}','pr-publish',2);
