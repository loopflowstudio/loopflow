-- Released 0.13.11: owned Work plus partial and foreign Linear observations.
INSERT INTO waves(id,name,repo,created_at)
VALUES('{wave}','product-{case}','/repo-{case}',1);
INSERT INTO projects(id,wave_id,external_project_id,created_at,project_name,project_slug,project_prompt_context,planning_teams,updated_at)
VALUES('{project}','{wave}','project-{case}',1,'Saved Project','saved','Preserved prose','["team"]',7);
INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,created_at,issue_title,issue_description,worktree,workspace_slug,updated_at)
VALUES('{task}','{project}','issue-{case}','TEAM-{case}',1,'Saved Task','Saved brief','/retained/checkout-{case}','retained',7);

-- Content is deliberately incomplete: reading membership must not reconstruct it.
INSERT INTO pm_projects(repo,provider,id,observed_at,body)
VALUES('/repo-{case}','linear','project-{case}',31,'{"team_ids":["team"],"initiative_ids":["initiative"]}'),
      ('/repo-{case}','linear','unmapped-{case}',29,'{"team_ids":["foreign"]}');
INSERT INTO pm_items(repo,provider,id,identifier,project_id,observed_at,body)
VALUES('/repo-{case}','linear','issue-{case}','TEAM-{case}','project-{case}',42,'{"team_id":"team","project_id":"project-{case}"}'),
      ('/repo-{case}','linear','foreign-{case}','OTHER-{case}','unmapped-{case}',19,'{"team_id":"foreign"}');
