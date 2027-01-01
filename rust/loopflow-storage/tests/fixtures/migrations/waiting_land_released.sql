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
    {"Skill":{"skill":{"name":"pr-publish","source":{"path":".lf/skills/pr-publish.md","dialect":"loopflow"},"content":"Keep the captured prompt."},"interactive":false,"sources":["build"]}},
    {"Xor":{"router":{"name":"route"},"paths":{"review.pr":{"description":"Review first","steps":[
        {"Skill":{"skill":{"name":"pr-publish"},"interactive":true,"id":"publication-review","sources":["build"]}}
    ]}},"sources":["build"]}}
]}','pr-publish',2);
INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
VALUES('task_delivery_prompts','repo_landing','LAND-5',1);
INSERT INTO task_graphs(task_id,graph,step,updated_at)
VALUES('task_delivery_prompts','{"name":"deliver","steps":[
    {"Skill":{"skill":{"name":"gate","content":"Run `lf pr publish --title \"Ready\"` and read `lf pr checks`.\nAvoid `lf pr submit` and `lf pr arm`.\nOpen the review page with `lf pr open` only when requested."},"interactive":false,"sources":["deliver"]}},
    {"Xor":{"router":{"name":"route","content":"Use `lf pr open`, then `lf land --wait-and-fix` to wait or `lf arm` to arm."},"paths":{},"sources":["deliver"]}},
    {"Command":{"item":{"command":"steer","args":["LAND-5","--","lf pr publish"]},"sources":["deliver"]}}
]}','gate',2);
INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
VALUES('task_builtins','repo_landing','LAND-6',1);
INSERT INTO task_graphs(task_id,graph,step,updated_at)
VALUES('task_builtins','{"name":"build","steps":[
    {"Skill":{"skill":{"name":"implement","content":"Stale instructions","action_style":"procedural","diff_files":false,
        "occurrence":{"graph":"build","source":"repository","values":{"diff_files":true}}},
        "interactive":false,"sources":["build"]}},
    {"Xor":{"router":{"name":"xor-route","content":"Stale routing"},"paths":{"review.pr":{"description":"Review first","steps":[
        {"Skill":{"skill":{"name":"wave/operate","content":"Stale procedure"},"interactive":false,"id":"operate","returns":1,"sources":["build"]}},
        {"Skill":{"skill":{"name":"retired","content":"Only copy"},"interactive":false,"sources":["build"]}}
    ]}},"sources":["build"]}}
]}','implement',2);
