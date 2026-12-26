-- breaks: Older readers require non-null tasks.issue_identifier and tracker_items.identifier.

PRAGMA legacy_alter_table = ON;

CREATE TABLE tasks_nullable_identifier (
    id TEXT PRIMARY KEY,
    repository_id TEXT REFERENCES repository_plans(id),
    project_id TEXT REFERENCES projects(id) ON DELETE RESTRICT,
    external_issue_id TEXT UNIQUE,
    issue_identifier TEXT,
    created_at INTEGER NOT NULL,
    issue_title TEXT,
    issue_description TEXT,
    pm_snapshot_synced_at INTEGER,
    worktree TEXT,
    workspace_slug TEXT,
    abandon_reason TEXT,
    updated_at INTEGER,
    abandoned_at INTEGER,
    primary_session_id TEXT REFERENCES agent_sessions(id) ON DELETE SET NULL,
    planning_revision INTEGER NOT NULL DEFAULT 0 CHECK (planning_revision >= 0),
    planning_rank INTEGER NOT NULL DEFAULT 0 CHECK (planning_rank >= 0),
    planning_assignee TEXT,
    planning_state TEXT,
    planning_completed_at TEXT,
    planning_provider_revision TEXT,
    planning_url TEXT,
    planning_branch_name TEXT,
    planning_team_id TEXT,
    planning_completed INTEGER NOT NULL DEFAULT 0 CHECK (planning_completed IN (0,1)),
    planning_deleted_at INTEGER,
    branch TEXT NOT NULL DEFAULT '',
    base_commit TEXT NOT NULL DEFAULT '',
    parent_pr_id TEXT REFERENCES task_prs(id),
    completion_request INTEGER,
    completion_error TEXT,
    planning_due_date TEXT,
    checkout_machine_id TEXT REFERENCES machines(id),
    paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0,1)),
    shipped_at INTEGER,
    ship_lf_process_id TEXT,
    ship_restarts INTEGER NOT NULL DEFAULT 0,
    ship_approved_lf_process_id TEXT,
    ship_stopped_at INTEGER,
    ship_stopped_lf_process_id TEXT,
    regressed_in TEXT,
    ship_stopped_person TEXT,
    parent_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    planning_pull_request TEXT,
    short_name TEXT,
    superseded_by_id TEXT REFERENCES tasks(id),
    remote_url TEXT,
    sync_channel TEXT REFERENCES repository_plans(id)
);

INSERT INTO tasks_nullable_identifier(rowid,id,repository_id,project_id,external_issue_id,issue_identifier,created_at,issue_title,issue_description,pm_snapshot_synced_at,worktree,workspace_slug,abandon_reason,updated_at,abandoned_at,primary_session_id,planning_revision,planning_rank,planning_assignee,planning_state,planning_completed_at,planning_provider_revision,planning_url,planning_branch_name,planning_team_id,planning_completed,planning_deleted_at,branch,base_commit,parent_pr_id,completion_request,completion_error,planning_due_date,checkout_machine_id,paused,shipped_at,ship_lf_process_id,ship_restarts,ship_approved_lf_process_id,ship_stopped_at,ship_stopped_lf_process_id,regressed_in,ship_stopped_person,parent_task_id,planning_pull_request,short_name,superseded_by_id,remote_url,sync_channel)
SELECT rowid,
    id,
    repository_id,
    project_id,
    external_issue_id,
    CASE WHEN external_issue_id IS NULL OR id IN (
    SELECT work_id FROM work_links
    WHERE domain='tracker' AND provider='asana' AND external_kind='task' AND unlinked_at IS NULL
) THEN NULL ELSE issue_identifier END,
    created_at,
    issue_title,
    issue_description,
    pm_snapshot_synced_at,
    worktree,
    workspace_slug,
    abandon_reason,
    updated_at,
    abandoned_at,
    primary_session_id,
    planning_revision,
    planning_rank,
    planning_assignee,
    planning_state,
    planning_completed_at,
    planning_provider_revision,
    planning_url,
    planning_branch_name,
    planning_team_id,
    planning_completed,
    planning_deleted_at,
    branch,
    base_commit,
    parent_pr_id,
    completion_request,
    completion_error,
    planning_due_date,
    checkout_machine_id,
    paused,
    shipped_at,
    ship_lf_process_id,
    ship_restarts,
    ship_approved_lf_process_id,
    ship_stopped_at,
    ship_stopped_lf_process_id,
    regressed_in,
    ship_stopped_person,
    parent_task_id,
    planning_pull_request,
    short_name,
    superseded_by_id,
    remote_url,
    sync_channel
FROM tasks;
DROP TABLE tasks;
ALTER TABLE tasks_nullable_identifier RENAME TO tasks;

CREATE INDEX idx_tasks_issue_identifier ON tasks(issue_identifier);

CREATE INDEX idx_tasks_project ON tasks(project_id, created_at);

CREATE INDEX idx_tasks_repository ON tasks(repository_id, project_id, planning_rank);

CREATE INDEX idx_tasks_updated ON tasks(updated_at DESC);

CREATE UNIQUE INDEX idx_tasks_worktree ON tasks(worktree);

CREATE INDEX tasks_abandoned ON tasks(id) WHERE abandoned_at IS NOT NULL;

CREATE INDEX tasks_abandoned_checkout ON tasks(checkout_machine_id)
    WHERE abandoned_at IS NOT NULL AND worktree IS NOT NULL;

CREATE INDEX tasks_branch ON tasks(branch);

CREATE INDEX tasks_checkout_machine ON tasks(checkout_machine_id);

CREATE INDEX tasks_checkout_root ON tasks(checkout_machine_id, rtrim(worktree,'/'))
    WHERE worktree!='';

CREATE INDEX tasks_parent ON tasks(parent_task_id);

CREATE INDEX tasks_parent_pr ON tasks(parent_pr_id)
    WHERE parent_pr_id IS NOT NULL;

CREATE INDEX tasks_primary_session ON tasks(primary_session_id)
    WHERE primary_session_id IS NOT NULL;

CREATE INDEX tasks_repository_work_name ON tasks(repository_id,lower(short_name))
    WHERE short_name IS NOT NULL;

CREATE INDEX tasks_retired_names_by_parent ON tasks(parent_task_id)
    WHERE short_name IS NOT NULL AND abandoned_at IS NOT NULL;

CREATE INDEX tasks_ship_process ON tasks(ship_lf_process_id)
    WHERE ship_lf_process_id IS NOT NULL;

CREATE UNIQUE INDEX tasks_sibling_work_name ON tasks(parent_task_id,lower(short_name))
    WHERE short_name IS NOT NULL AND (abandoned_at IS NULL AND planning_completed_at IS NULL);

CREATE INDEX tasks_superseded_by ON tasks(superseded_by_id);

CREATE INDEX idx_tasks_sync_channel ON tasks(sync_channel);

CREATE TRIGGER canonical_tasks_insert BEFORE INSERT ON tasks
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: tasks') FROM (
 WITH incoming AS (
SELECT 'repo_' AS domain,NEW.repository_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.external_issue_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.planning_assignee AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.planning_team_id AS original
UNION ALL
SELECT 'work' AS domain,NEW.id AS original
UNION ALL
SELECT 'proj_' AS domain,NEW.project_id AS original
UNION ALL
SELECT 'home_' AS domain,NEW.checkout_machine_id AS original
UNION ALL
SELECT 'pr_' AS domain,NEW.parent_pr_id AS original
UNION ALL
SELECT 'session' AS domain,NEW.primary_session_id AS original
UNION ALL
SELECT 'label' AS domain,NEW.issue_identifier AS original
),decoded AS MATERIALIZED (
 SELECT domain,original,CASE
 WHEN domain IN ('uuid','label','session') THEN original
 WHEN domain='work' AND lower(substr(original,1,5)) IN ('task_','repo_') THEN substr(original,6)
 WHEN domain='work' THEN original
 WHEN domain='task_or_uuid' AND lower(substr(original,1,5))='task_' THEN substr(original,6)
 WHEN domain='project_or_uuid' AND lower(substr(original,1,5))='proj_' THEN substr(original,6)
 WHEN domain IN ('task_or_uuid','project_or_uuid') THEN original
 WHEN lower(substr(original,1,length(domain)))=domain THEN substr(original,length(domain)+1)
 END AS suffix FROM incoming
), uuids AS MATERIALIZED (
 SELECT *,CASE WHEN length(suffix)=38 AND substr(suffix,1,1)='{' AND substr(suffix,-1)='}' THEN substr(suffix,2,36)
 WHEN length(suffix)=45 AND lower(substr(suffix,1,9))='urn:uuid:' THEN substr(suffix,10) ELSE suffix END AS uuid FROM decoded
)
 SELECT original,CASE
 WHEN domain='session' THEN CASE WHEN (length(original)=32 AND original NOT GLOB '*[^0-9a-fA-F]*') OR
 (length(original)=40 AND lower(substr(original,1,8))='session_' AND substr(original,9) NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original) ELSE original END
 WHEN domain='label' THEN CASE WHEN lower(substr(original,1,3))='lf-' AND length(original)>3 AND substr(original,4) NOT GLOB '*[^0-9a-fA-F]*' THEN lower(original)
 WHEN instr(original,'-')>1 AND substr(original,1,instr(original,'-')-1) NOT GLOB '*[^a-zA-Z0-9]*' AND length(substr(original,instr(original,'-')+1))>0 AND substr(original,instr(original,'-')+1) NOT GLOB '*[^0-9]*' THEN upper(original) ELSE original END
 WHEN (length(suffix)=32 AND suffix NOT GLOB '*[^0-9a-fA-F]*') OR (length(uuid)=36 AND substr(uuid,9,1)='-' AND substr(uuid,14,1)='-' AND substr(uuid,19,1)='-' AND substr(uuid,24,1)='-' AND length(replace(uuid,'-',''))=32 AND replace(uuid,'-','') NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original)
 ELSE original END AS canonical FROM uuids WHERE domain IS NOT NULL
 ) WHERE original IS NOT canonical;
END;

CREATE TRIGGER canonical_tasks_update BEFORE UPDATE OF external_issue_id,planning_assignee,planning_team_id,id,project_id,checkout_machine_id,parent_pr_id,primary_session_id,issue_identifier,repository_id ON tasks
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: tasks') FROM (
 WITH incoming AS (
SELECT 'repo_' AS domain,NEW.repository_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.external_issue_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.planning_assignee AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.planning_team_id AS original
UNION ALL
SELECT 'work' AS domain,NEW.id AS original
UNION ALL
SELECT 'proj_' AS domain,NEW.project_id AS original
UNION ALL
SELECT 'home_' AS domain,NEW.checkout_machine_id AS original
UNION ALL
SELECT 'pr_' AS domain,NEW.parent_pr_id AS original
UNION ALL
SELECT 'session' AS domain,NEW.primary_session_id AS original
UNION ALL
SELECT 'label' AS domain,NEW.issue_identifier AS original
),decoded AS MATERIALIZED (
 SELECT domain,original,CASE
 WHEN domain IN ('uuid','label','session') THEN original
 WHEN domain='work' AND lower(substr(original,1,5)) IN ('task_','repo_') THEN substr(original,6)
 WHEN domain='work' THEN original
 WHEN domain='task_or_uuid' AND lower(substr(original,1,5))='task_' THEN substr(original,6)
 WHEN domain='project_or_uuid' AND lower(substr(original,1,5))='proj_' THEN substr(original,6)
 WHEN domain IN ('task_or_uuid','project_or_uuid') THEN original
 WHEN lower(substr(original,1,length(domain)))=domain THEN substr(original,length(domain)+1)
 END AS suffix FROM incoming
), uuids AS MATERIALIZED (
 SELECT *,CASE WHEN length(suffix)=38 AND substr(suffix,1,1)='{' AND substr(suffix,-1)='}' THEN substr(suffix,2,36)
 WHEN length(suffix)=45 AND lower(substr(suffix,1,9))='urn:uuid:' THEN substr(suffix,10) ELSE suffix END AS uuid FROM decoded
)
 SELECT original,CASE
 WHEN domain='session' THEN CASE WHEN (length(original)=32 AND original NOT GLOB '*[^0-9a-fA-F]*') OR
 (length(original)=40 AND lower(substr(original,1,8))='session_' AND substr(original,9) NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original) ELSE original END
 WHEN domain='label' THEN CASE WHEN lower(substr(original,1,3))='lf-' AND length(original)>3 AND substr(original,4) NOT GLOB '*[^0-9a-fA-F]*' THEN lower(original)
 WHEN instr(original,'-')>1 AND substr(original,1,instr(original,'-')-1) NOT GLOB '*[^a-zA-Z0-9]*' AND length(substr(original,instr(original,'-')+1))>0 AND substr(original,instr(original,'-')+1) NOT GLOB '*[^0-9]*' THEN upper(original) ELSE original END
 WHEN (length(suffix)=32 AND suffix NOT GLOB '*[^0-9a-fA-F]*') OR (length(uuid)=36 AND substr(uuid,9,1)='-' AND substr(uuid,14,1)='-' AND substr(uuid,19,1)='-' AND substr(uuid,24,1)='-' AND length(replace(uuid,'-',''))=32 AND replace(uuid,'-','') NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original)
 ELSE original END AS canonical FROM uuids WHERE domain IS NOT NULL
 ) WHERE original IS NOT canonical;
END;

CREATE TRIGGER store_revision_tasks_delete AFTER DELETE ON tasks
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;

CREATE TRIGGER store_revision_tasks_insert AFTER INSERT ON tasks
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;

CREATE TRIGGER task_insert_work_parent AFTER INSERT ON tasks
WHEN NEW.repository_id IS NOT NULL
 AND ((NEW.parent_task_id IS NULL AND NEW.id<>NEW.repository_id) OR NEW.short_name IS NOT NULL)
BEGIN
    UPDATE tasks SET parent_task_id=COALESCE(NEW.parent_task_id,
        (SELECT COALESCE(w.superseded_by_id,w.id) FROM projects p JOIN tasks w ON w.id=p.wave_id
         WHERE p.id=NEW.project_id AND w.repository_id=NEW.repository_id),
        NEW.repository_id),
        workspace_slug=CASE WHEN NEW.short_name IS NOT NULL THEN '' ELSE NEW.workspace_slug END
    WHERE id=NEW.id;
END;

CREATE TRIGGER task_placement_to_pr AFTER UPDATE OF branch,base_commit,parent_pr_id ON tasks
BEGIN
 UPDATE task_prs SET branch=NEW.branch, base_commit=NEW.base_commit,
 parent_pr_id=NEW.parent_pr_id WHERE task_id=NEW.id AND historical=0
 AND merge_commit IS NULL AND abandoned_at IS NULL;
END;

CREATE TRIGGER task_repository_is_fixed BEFORE UPDATE OF repository_id ON tasks
WHEN NEW.repository_id IS NOT OLD.repository_id
BEGIN SELECT RAISE(ABORT, 'Task repository identity cannot change'); END;

CREATE TRIGGER task_session_membership AFTER UPDATE OF parent_task_id,short_name,project_id ON tasks
WHEN NEW.parent_task_id IS NOT OLD.parent_task_id OR NEW.project_id IS NOT OLD.project_id
    OR (NEW.short_name IS NULL) IS NOT (OLD.short_name IS NULL)
BEGIN
    UPDATE agent_sessions SET wave_id=COALESCE(m.wave_id,m.legacy_wave_id)
    FROM work_released_waves m
    WHERE agent_sessions.task_id=m.work_id AND primary_scope IS NULL
      AND agent_sessions.wave_id IS NOT COALESCE(m.wave_id,m.legacy_wave_id)
      AND m.work_id IN (
        WITH RECURSIVE subtree(id) AS (
            SELECT NEW.id
            UNION ALL
            SELECT t.id FROM subtree s CROSS JOIN tasks t ON t.parent_task_id=s.id
            WHERE t.repository_id=NEW.repository_id
              AND (NEW.parent_task_id IS NOT OLD.parent_task_id
                   OR (NEW.short_name IS NULL) IS NOT (OLD.short_name IS NULL))
        ) SELECT id FROM subtree
      );
END;

CREATE TRIGGER task_update_legacy_completion AFTER UPDATE OF completion_request,completion_error ON tasks
WHEN NEW.completion_request IS NOT OLD.completion_request OR NEW.completion_error IS NOT OLD.completion_error
BEGIN
    DELETE FROM task_completion_requests
    WHERE task_id=NEW.id AND request=OLD.completion_request AND NEW.completion_request IS NULL;
    INSERT INTO task_completion_requests(task_id,request,error)
    SELECT NEW.id,NEW.completion_request,NEW.completion_error
    WHERE NEW.completion_request IS NOT NULL
      AND (NEW.completion_request IS NOT OLD.completion_request
           OR EXISTS(SELECT 1 FROM task_completion_requests
                     WHERE task_id=NEW.id AND request=NEW.completion_request))
    ON CONFLICT(task_id) DO UPDATE SET request=excluded.request,error=excluded.error
    WHERE excluded.request>=task_completion_requests.request;
END;

CREATE TRIGGER task_update_tasks_delete AFTER DELETE ON tasks
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

CREATE TRIGGER task_update_tasks_insert AFTER INSERT ON tasks
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

CREATE TRIGGER task_update_tasks_standing
AFTER UPDATE OF planning_completed,abandoned_at,parent_task_id ON tasks
WHEN NEW.planning_completed IS NOT OLD.planning_completed OR NEW.abandoned_at IS NOT OLD.abandoned_at
    OR NEW.parent_task_id IS NOT OLD.parent_task_id
BEGIN
    UPDATE tasks SET parent_task_id=COALESCE(
        (SELECT COALESCE(w.superseded_by_id,w.id) FROM projects p JOIN tasks w ON w.id=p.wave_id
         WHERE p.id=NEW.project_id AND w.repository_id=NEW.repository_id),
         NEW.repository_id)
    WHERE id=NEW.id AND NEW.repository_id IS NOT NULL
      AND NEW.parent_task_id IS NULL AND NEW.id<>NEW.repository_id;
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

CREATE TRIGGER task_update_tasks_update AFTER UPDATE OF issue_identifier,worktree,checkout_machine_id ON tasks
WHEN NEW.issue_identifier IS NOT OLD.issue_identifier OR NEW.worktree IS NOT OLD.worktree OR NEW.checkout_machine_id IS NOT OLD.checkout_machine_id
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

CREATE TRIGGER tasks_completed_follows_state_insert AFTER INSERT ON tasks
WHEN NEW.planning_completed IS NOT (NEW.planning_state IS 'completed')
BEGIN UPDATE tasks SET planning_completed=(NEW.planning_state IS 'completed') WHERE id=NEW.id; END;

CREATE TRIGGER tasks_completed_follows_state_update AFTER UPDATE OF planning_state,planning_completed ON tasks
WHEN NEW.planning_completed IS NOT (NEW.planning_state IS 'completed')
BEGIN UPDATE tasks SET planning_completed=(NEW.planning_state IS 'completed') WHERE id=NEW.id; END;

CREATE TRIGGER validate_task_repository_insert BEFORE INSERT ON tasks
WHEN NEW.project_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM projects p JOIN waves w ON w.id=p.wave_id
    JOIN repository_plans r ON r.repo=w.repo WHERE p.id=NEW.project_id AND r.id=NEW.repository_id
)
BEGIN SELECT RAISE(ABORT, 'Task Project must belong to its repository'); END;

CREATE TRIGGER validate_task_repository_update BEFORE UPDATE OF project_id,repository_id ON tasks
WHEN NEW.project_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM projects p JOIN waves w ON w.id=p.wave_id
    JOIN repository_plans r ON r.repo=w.repo WHERE p.id=NEW.project_id AND r.id=NEW.repository_id
)
BEGIN SELECT RAISE(ABORT, 'Task Project must belong to its repository'); END;

CREATE TRIGGER cancel_task_retirement
AFTER UPDATE OF planning_state, abandoned_at, planning_deleted_at, planning_completed_at, short_name, external_issue_id ON tasks
WHEN NEW.abandoned_at IS NOT OLD.abandoned_at
  OR NEW.planning_deleted_at IS NOT OLD.planning_deleted_at
  OR NEW.planning_completed_at IS NOT OLD.planning_completed_at
  OR NOT EXISTS(SELECT 1 FROM finished_tasks WHERE id=NEW.id)
BEGIN
    DELETE FROM task_retirements WHERE task_id=NEW.id;
END;

CREATE TRIGGER task_sync_channel_insert AFTER INSERT ON tasks
WHEN NEW.sync_channel IS NULL AND NEW.repository_id IS NOT NULL
BEGIN
    UPDATE tasks SET sync_channel=NEW.repository_id WHERE id=NEW.id;
END;

CREATE TRIGGER task_sync_channel_insert_matches BEFORE INSERT ON tasks
WHEN NEW.sync_channel IS NOT NULL AND NEW.sync_channel IS NOT NEW.repository_id
BEGIN SELECT RAISE(ABORT, 'Work sync channel must match the repository channel'); END;

CREATE TRIGGER task_sync_channel_is_fixed BEFORE UPDATE OF sync_channel ON tasks
WHEN NEW.sync_channel IS NOT OLD.sync_channel
 AND (OLD.sync_channel IS NOT NULL OR NEW.sync_channel IS NOT NEW.repository_id)
BEGIN SELECT RAISE(ABORT, 'Work sync channel cannot change'); END;

CREATE TRIGGER store_revision_tasks_update AFTER UPDATE ON tasks
WHEN NEW.id IS NOT OLD.id OR NEW.repository_id IS NOT OLD.repository_id OR
    NEW.sync_channel IS NOT OLD.sync_channel OR
    NEW.remote_url IS NOT OLD.remote_url OR
    NEW.project_id IS NOT OLD.project_id OR
    NEW.parent_task_id IS NOT OLD.parent_task_id OR
    NEW.short_name IS NOT OLD.short_name COLLATE BINARY OR
    NEW.superseded_by_id IS NOT OLD.superseded_by_id OR
    NEW.external_issue_id IS NOT OLD.external_issue_id OR
    NEW.issue_identifier IS NOT OLD.issue_identifier OR
    NEW.created_at IS NOT OLD.created_at OR
    NEW.issue_title IS NOT OLD.issue_title OR
    NEW.issue_description IS NOT OLD.issue_description OR
    NEW.worktree IS NOT OLD.worktree OR
    NEW.workspace_slug IS NOT OLD.workspace_slug OR
    NEW.abandon_reason IS NOT OLD.abandon_reason OR
    NEW.updated_at IS NOT OLD.updated_at OR
    NEW.abandoned_at IS NOT OLD.abandoned_at OR
    NEW.primary_session_id IS NOT OLD.primary_session_id OR
    NEW.planning_revision IS NOT OLD.planning_revision OR
    NEW.planning_rank IS NOT OLD.planning_rank OR
    NEW.planning_assignee IS NOT OLD.planning_assignee OR
    NEW.planning_state IS NOT OLD.planning_state OR
    NEW.planning_completed_at IS NOT OLD.planning_completed_at OR
    NEW.planning_provider_revision IS NOT OLD.planning_provider_revision OR
    NEW.planning_url IS NOT OLD.planning_url OR
    NEW.planning_pull_request IS NOT OLD.planning_pull_request OR
    NEW.planning_branch_name IS NOT OLD.planning_branch_name OR
    NEW.planning_team_id IS NOT OLD.planning_team_id OR
    NEW.planning_completed IS NOT OLD.planning_completed OR
    NEW.planning_deleted_at IS NOT OLD.planning_deleted_at OR
    NEW.branch IS NOT OLD.branch OR NEW.base_commit IS NOT OLD.base_commit OR
    NEW.parent_pr_id IS NOT OLD.parent_pr_id OR
    NEW.completion_request IS NOT OLD.completion_request OR
    NEW.completion_error IS NOT OLD.completion_error OR
    NEW.planning_due_date IS NOT OLD.planning_due_date OR
    NEW.checkout_machine_id IS NOT OLD.checkout_machine_id OR
    NEW.paused IS NOT OLD.paused OR NEW.shipped_at IS NOT OLD.shipped_at OR
    NEW.ship_lf_process_id IS NOT OLD.ship_lf_process_id OR
    NEW.ship_restarts IS NOT OLD.ship_restarts OR
    NEW.ship_approved_lf_process_id IS NOT OLD.ship_approved_lf_process_id OR
    NEW.ship_stopped_at IS NOT OLD.ship_stopped_at OR
    NEW.ship_stopped_lf_process_id IS NOT OLD.ship_stopped_lf_process_id OR
    NEW.regressed_in IS NOT OLD.regressed_in OR
    NEW.ship_stopped_person IS NOT OLD.ship_stopped_person OR
    (NEW.pm_snapshot_synced_at IS NULL) IS NOT (OLD.pm_snapshot_synced_at IS NULL)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='planning';
END;

CREATE TRIGGER end_finished_work_execution
AFTER UPDATE OF planning_state, abandoned_at, planning_deleted_at, planning_completed_at, short_name, external_issue_id ON tasks
WHEN EXISTS(SELECT 1 FROM finished_tasks WHERE id=NEW.id)
BEGIN
    UPDATE run_steps SET ended_at=(SELECT finished_at FROM finished_tasks WHERE id=NEW.id),
                         closed_by_work_finish=1
    WHERE run_id=(SELECT run_id FROM runs WHERE task_id=NEW.id AND is_primary=1
                    AND replaced_at IS NULL AND ended_at IS NULL)
      AND stop_kind IS NOT NULL AND ended_at IS NULL;
    UPDATE runs SET replaced_at=(SELECT finished_at FROM finished_tasks WHERE id=NEW.id)
    WHERE task_id=NEW.id AND is_primary=1 AND replaced_at IS NULL AND ended_at IS NULL;
    UPDATE work_local SET open_at=NULL WHERE work_id=NEW.id AND open_at IS NOT NULL;
END;

CREATE TRIGGER restore_reopened_work_execution
AFTER UPDATE OF planning_state, abandoned_at, planning_deleted_at, planning_completed_at, short_name, external_issue_id ON tasks
WHEN (OLD.abandoned_at IS NOT NULL OR OLD.planning_deleted_at IS NOT NULL
      OR (OLD.planning_state IS 'completed'
          AND (OLD.short_name IS NULL OR OLD.external_issue_id IS NOT NULL OR OLD.planning_completed_at IS NOT NULL)))
     AND NOT EXISTS(SELECT 1 FROM finished_tasks WHERE id=NEW.id)
BEGIN
    -- Admission order breaks ties when Runs were written in the same second.
    UPDATE runs SET replaced_at=NULL, workspace_id=(
        SELECT id FROM workspaces WHERE work_id=NEW.id AND repo_id=NEW.repository_id AND ended_at IS NULL
    )
    WHERE rowid=(SELECT rowid FROM runs WHERE task_id=NEW.id AND is_primary=1 ORDER BY rowid DESC LIMIT 1)
      AND released_on_unassign=0 AND replaced_at IS NOT NULL
      AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=NEW.id AND is_primary=1 AND replaced_at IS NULL);
    -- Only restore a stop on the Run just restored. A new id fences late replies.
    INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
    SELECT r.run_id,unixepoch(),s.stop_kind,
           (SELECT coalesce(max(stop_generation),0)+1 FROM work_stops
            WHERE task_id=NEW.id AND stop_kind=s.stop_kind),s.stop_payload
    FROM runs r JOIN run_steps s ON s.seq=(SELECT MAX(seq) FROM run_steps WHERE run_id=r.run_id)
    WHERE changes()=1 AND r.task_id=NEW.id AND r.is_primary=1 AND r.replaced_at IS NULL
      AND r.ended_at IS NULL AND r.lf_process_id IS NULL
      AND s.closed_by_work_finish=1 AND s.answered_at IS NULL;
END;

CREATE TABLE tracker_items_nullable_identifier (
    repo TEXT NOT NULL,
    tracker TEXT NOT NULL,
    id TEXT NOT NULL,
    identifier TEXT COLLATE NOCASE,
    project_id TEXT,
    observed_at INTEGER NOT NULL,
    needs_refresh INTEGER NOT NULL DEFAULT 0 CHECK(needs_refresh IN (0,1)),
    revision TEXT,
    branch_name TEXT,
    url TEXT,
    name TEXT,
    description TEXT,
    rank INTEGER,
    completed INTEGER,
    completed_at TEXT,
    due_date TEXT,
    state TEXT,
    team_id TEXT,
    assignee TEXT,
    completed_at_observed INTEGER NOT NULL DEFAULT 0,
    due_date_observed INTEGER NOT NULL DEFAULT 0,
    assignee_observed INTEGER NOT NULL DEFAULT 0,
    claimed_project_id TEXT,
    project_id_observed INTEGER NOT NULL DEFAULT 0, parent_id TEXT, parent_id_observed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(repo, tracker, id)
);

INSERT INTO tracker_items_nullable_identifier(rowid,repo,tracker,id,identifier,project_id,observed_at,needs_refresh,revision,branch_name,url,name,description,rank,completed,completed_at,due_date,state,team_id,assignee,completed_at_observed,due_date_observed,assignee_observed,claimed_project_id,project_id_observed,parent_id,parent_id_observed)
SELECT rowid,
    repo,
    tracker,
    id,
    CASE WHEN tracker='asana' THEN NULL ELSE identifier END,
    project_id,
    observed_at,
    needs_refresh,
    revision,
    branch_name,
    url,
    name,
    description,
    rank,
    completed,
    completed_at,
    due_date,
    state,
    team_id,
    assignee,
    completed_at_observed,
    due_date_observed,
    assignee_observed,
    claimed_project_id,
    project_id_observed,
    parent_id,
    parent_id_observed
FROM tracker_items;
DROP TABLE tracker_items;
ALTER TABLE tracker_items_nullable_identifier RENAME TO tracker_items;

CREATE INDEX tracker_items_identifier ON tracker_items(repo, tracker, identifier);

CREATE INDEX tracker_items_project ON tracker_items(repo, tracker, project_id);

CREATE INDEX tracker_items_parent ON tracker_items(repo,tracker,parent_id);

CREATE TRIGGER canonical_tracker_items_insert BEFORE INSERT ON tracker_items
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: tracker_items') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.project_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.team_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.assignee AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.claimed_project_id AS original
UNION ALL
SELECT 'label' AS domain,NEW.identifier AS original
),decoded AS MATERIALIZED (
 SELECT domain,original,CASE
 WHEN domain IN ('uuid','label','session') THEN original
 WHEN domain='task_or_uuid' AND lower(substr(original,1,5))='task_' THEN substr(original,6)
 WHEN domain='project_or_uuid' AND lower(substr(original,1,5))='proj_' THEN substr(original,6)
 WHEN domain IN ('task_or_uuid','project_or_uuid') THEN original
 WHEN lower(substr(original,1,length(domain)))=domain THEN substr(original,length(domain)+1)
 END AS suffix FROM incoming
), uuids AS MATERIALIZED (
 SELECT *,CASE WHEN length(suffix)=38 AND substr(suffix,1,1)='{' AND substr(suffix,-1)='}' THEN substr(suffix,2,36)
 WHEN length(suffix)=45 AND lower(substr(suffix,1,9))='urn:uuid:' THEN substr(suffix,10) ELSE suffix END AS uuid FROM decoded
)
 SELECT original,CASE
 WHEN domain='session' THEN CASE WHEN (length(original)=32 AND original NOT GLOB '*[^0-9a-fA-F]*') OR
 (length(original)=40 AND lower(substr(original,1,8))='session_' AND substr(original,9) NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original) ELSE original END
 WHEN domain='label' THEN CASE WHEN lower(substr(original,1,3))='lf-' AND length(original)>3 AND substr(original,4) NOT GLOB '*[^0-9a-fA-F]*' THEN lower(original)
 WHEN instr(original,'-')>1 AND substr(original,1,instr(original,'-')-1) NOT GLOB '*[^a-zA-Z0-9]*' AND length(substr(original,instr(original,'-')+1))>0 AND substr(original,instr(original,'-')+1) NOT GLOB '*[^0-9]*' THEN upper(original) ELSE original END
 WHEN (length(suffix)=32 AND suffix NOT GLOB '*[^0-9a-fA-F]*') OR (length(uuid)=36 AND substr(uuid,9,1)='-' AND substr(uuid,14,1)='-' AND substr(uuid,19,1)='-' AND substr(uuid,24,1)='-' AND length(replace(uuid,'-',''))=32 AND replace(uuid,'-','') NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original)
 ELSE original END AS canonical FROM uuids WHERE domain IS NOT NULL
 ) WHERE original IS NOT canonical;
END;

CREATE TRIGGER canonical_tracker_items_update BEFORE UPDATE OF id,project_id,team_id,assignee,claimed_project_id,identifier ON tracker_items
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: tracker_items') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.project_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.team_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.assignee AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.claimed_project_id AS original
UNION ALL
SELECT 'label' AS domain,NEW.identifier AS original
),decoded AS MATERIALIZED (
 SELECT domain,original,CASE
 WHEN domain IN ('uuid','label','session') THEN original
 WHEN domain='task_or_uuid' AND lower(substr(original,1,5))='task_' THEN substr(original,6)
 WHEN domain='project_or_uuid' AND lower(substr(original,1,5))='proj_' THEN substr(original,6)
 WHEN domain IN ('task_or_uuid','project_or_uuid') THEN original
 WHEN lower(substr(original,1,length(domain)))=domain THEN substr(original,length(domain)+1)
 END AS suffix FROM incoming
), uuids AS MATERIALIZED (
 SELECT *,CASE WHEN length(suffix)=38 AND substr(suffix,1,1)='{' AND substr(suffix,-1)='}' THEN substr(suffix,2,36)
 WHEN length(suffix)=45 AND lower(substr(suffix,1,9))='urn:uuid:' THEN substr(suffix,10) ELSE suffix END AS uuid FROM decoded
)
 SELECT original,CASE
 WHEN domain='session' THEN CASE WHEN (length(original)=32 AND original NOT GLOB '*[^0-9a-fA-F]*') OR
 (length(original)=40 AND lower(substr(original,1,8))='session_' AND substr(original,9) NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original) ELSE original END
 WHEN domain='label' THEN CASE WHEN lower(substr(original,1,3))='lf-' AND length(original)>3 AND substr(original,4) NOT GLOB '*[^0-9a-fA-F]*' THEN lower(original)
 WHEN instr(original,'-')>1 AND substr(original,1,instr(original,'-')-1) NOT GLOB '*[^a-zA-Z0-9]*' AND length(substr(original,instr(original,'-')+1))>0 AND substr(original,instr(original,'-')+1) NOT GLOB '*[^0-9]*' THEN upper(original) ELSE original END
 WHEN (length(suffix)=32 AND suffix NOT GLOB '*[^0-9a-fA-F]*') OR (length(uuid)=36 AND substr(uuid,9,1)='-' AND substr(uuid,14,1)='-' AND substr(uuid,19,1)='-' AND substr(uuid,24,1)='-' AND length(replace(uuid,'-',''))=32 AND replace(uuid,'-','') NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original)
 ELSE original END AS canonical FROM uuids WHERE domain IS NOT NULL
 ) WHERE original IS NOT canonical;
END;

CREATE TRIGGER store_revision_tracker_items_delete AFTER DELETE ON tracker_items
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;

CREATE TRIGGER store_revision_tracker_items_insert AFTER INSERT ON tracker_items
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;

CREATE TRIGGER mirror_tracker_items_insert AFTER INSERT ON tracker_items
BEGIN
    INSERT INTO pm_items(repo, provider, id, identifier, project_id, observed_at, needs_refresh,
        revision, branch_name, url, name, description, rank, completed, completed_at, due_date,
        state, team_id, assignee, completed_at_observed, due_date_observed, assignee_observed,
        claimed_project_id, project_id_observed)
    VALUES(NEW.repo, NEW.tracker, NEW.id, NEW.identifier, NEW.project_id, NEW.observed_at,
        NEW.needs_refresh, NEW.revision, NEW.branch_name, NEW.url, NEW.name, NEW.description,
        NEW.rank, NEW.completed, NEW.completed_at, NEW.due_date, NEW.state, NEW.team_id,
        NEW.assignee, NEW.completed_at_observed, NEW.due_date_observed, NEW.assignee_observed,
        NEW.claimed_project_id, NEW.project_id_observed)
    ON CONFLICT(repo, provider, id) DO UPDATE
    SET identifier=excluded.identifier, project_id=excluded.project_id,
        observed_at=excluded.observed_at, needs_refresh=excluded.needs_refresh,
        revision=excluded.revision, branch_name=excluded.branch_name, url=excluded.url,
        name=excluded.name, description=excluded.description, rank=excluded.rank,
        completed=excluded.completed, completed_at=excluded.completed_at,
        due_date=excluded.due_date, state=excluded.state, team_id=excluded.team_id,
        assignee=excluded.assignee, completed_at_observed=excluded.completed_at_observed,
        due_date_observed=excluded.due_date_observed, assignee_observed=excluded.assignee_observed,
        claimed_project_id=excluded.claimed_project_id,
        project_id_observed=excluded.project_id_observed
    WHERE identifier IS NOT excluded.identifier COLLATE BINARY OR project_id IS NOT
        excluded.project_id OR observed_at IS NOT excluded.observed_at OR needs_refresh IS NOT
        excluded.needs_refresh OR revision IS NOT excluded.revision OR branch_name IS NOT
        excluded.branch_name OR url IS NOT excluded.url OR name IS NOT excluded.name OR description
        IS NOT excluded.description OR rank IS NOT excluded.rank OR completed IS NOT
        excluded.completed OR completed_at IS NOT excluded.completed_at OR due_date IS NOT
        excluded.due_date OR state IS NOT excluded.state OR team_id IS NOT excluded.team_id OR
        assignee IS NOT excluded.assignee OR completed_at_observed IS NOT
        excluded.completed_at_observed OR due_date_observed IS NOT excluded.due_date_observed OR
        assignee_observed IS NOT excluded.assignee_observed OR claimed_project_id IS NOT
        excluded.claimed_project_id OR project_id_observed IS NOT excluded.project_id_observed;
END;

CREATE TRIGGER mirror_tracker_items_update AFTER UPDATE ON tracker_items
BEGIN
    UPDATE pm_items
    SET repo=NEW.repo, provider=NEW.tracker, id=NEW.id, identifier=NEW.identifier,
        project_id=NEW.project_id, observed_at=NEW.observed_at, needs_refresh=NEW.needs_refresh,
        revision=NEW.revision, branch_name=NEW.branch_name, url=NEW.url, name=NEW.name,
        description=NEW.description, rank=NEW.rank, completed=NEW.completed,
        completed_at=NEW.completed_at, due_date=NEW.due_date, state=NEW.state, team_id=NEW.team_id,
        assignee=NEW.assignee, completed_at_observed=NEW.completed_at_observed,
        due_date_observed=NEW.due_date_observed, assignee_observed=NEW.assignee_observed,
        claimed_project_id=NEW.claimed_project_id, project_id_observed=NEW.project_id_observed
    WHERE repo=OLD.repo AND provider=OLD.tracker AND id=OLD.id AND (repo IS NOT NEW.repo OR provider
        IS NOT NEW.tracker OR id IS NOT NEW.id OR identifier IS NOT NEW.identifier COLLATE BINARY OR
        project_id IS NOT NEW.project_id OR observed_at IS NOT NEW.observed_at OR needs_refresh IS
        NOT NEW.needs_refresh OR revision IS NOT NEW.revision OR branch_name IS NOT NEW.branch_name
        OR url IS NOT NEW.url OR name IS NOT NEW.name OR description IS NOT NEW.description OR rank
        IS NOT NEW.rank OR completed IS NOT NEW.completed OR completed_at IS NOT NEW.completed_at OR
        due_date IS NOT NEW.due_date OR state IS NOT NEW.state OR team_id IS NOT NEW.team_id OR
        assignee IS NOT NEW.assignee OR completed_at_observed IS NOT NEW.completed_at_observed OR
        due_date_observed IS NOT NEW.due_date_observed OR assignee_observed IS NOT
        NEW.assignee_observed OR claimed_project_id IS NOT NEW.claimed_project_id OR
        project_id_observed IS NOT NEW.project_id_observed);
END;

CREATE TRIGGER mirror_tracker_items_delete AFTER DELETE ON tracker_items
BEGIN
    DELETE FROM pm_items
    WHERE repo=OLD.repo AND provider=OLD.tracker AND id=OLD.id;
END;

CREATE TRIGGER store_revision_tracker_items_update AFTER UPDATE ON tracker_items
WHEN NEW.repo IS NOT OLD.repo OR NEW.tracker IS NOT OLD.tracker OR
    NEW.id IS NOT OLD.id OR NEW.identifier IS NOT OLD.identifier COLLATE BINARY OR
    NEW.project_id IS NOT OLD.project_id OR
    NEW.needs_refresh IS NOT OLD.needs_refresh OR
    NEW.revision IS NOT OLD.revision OR NEW.branch_name IS NOT OLD.branch_name OR
    NEW.url IS NOT OLD.url OR NEW.name IS NOT OLD.name OR
    NEW.description IS NOT OLD.description OR NEW.rank IS NOT OLD.rank OR
    NEW.completed IS NOT OLD.completed OR
    NEW.completed_at IS NOT OLD.completed_at OR NEW.due_date IS NOT OLD.due_date OR
    NEW.state IS NOT OLD.state OR NEW.team_id IS NOT OLD.team_id OR
    NEW.assignee IS NOT OLD.assignee OR
    NEW.completed_at_observed IS NOT OLD.completed_at_observed OR
    NEW.due_date_observed IS NOT OLD.due_date_observed OR
    NEW.assignee_observed IS NOT OLD.assignee_observed OR
    NEW.claimed_project_id IS NOT OLD.claimed_project_id OR
    NEW.project_id_observed IS NOT OLD.project_id_observed OR
    NEW.parent_id IS NOT OLD.parent_id OR
    NEW.parent_id_observed IS NOT OLD.parent_id_observed OR
    (NEW.observed_at IS NULL) IS NOT (OLD.observed_at IS NULL)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='planning';
END;

CREATE TABLE pm_items_nullable_identifier (
    repo TEXT NOT NULL,
    provider TEXT NOT NULL,
    id TEXT NOT NULL,
    identifier TEXT COLLATE NOCASE,
    project_id TEXT,
    observed_at INTEGER NOT NULL,
    needs_refresh INTEGER NOT NULL DEFAULT 0 CHECK(needs_refresh IN (0,1)),
    revision TEXT, branch_name TEXT, url TEXT, name TEXT, description TEXT, rank INTEGER, completed INTEGER, completed_at TEXT, due_date TEXT, state TEXT, team_id TEXT, assignee TEXT, completed_at_observed INTEGER NOT NULL DEFAULT 0, due_date_observed INTEGER NOT NULL DEFAULT 0, assignee_observed INTEGER NOT NULL DEFAULT 0, claimed_project_id TEXT, project_id_observed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(repo, provider, id)
);

INSERT INTO pm_items_nullable_identifier(rowid,repo,provider,id,identifier,project_id,observed_at,needs_refresh,revision,branch_name,url,name,description,rank,completed,completed_at,due_date,state,team_id,assignee,completed_at_observed,due_date_observed,assignee_observed,claimed_project_id,project_id_observed)
SELECT rowid,
    repo,
    provider,
    id,
    CASE WHEN provider='asana' THEN NULL ELSE identifier END,
    project_id,
    observed_at,
    needs_refresh,
    revision,
    branch_name,
    url,
    name,
    description,
    rank,
    completed,
    completed_at,
    due_date,
    state,
    team_id,
    assignee,
    completed_at_observed,
    due_date_observed,
    assignee_observed,
    claimed_project_id,
    project_id_observed
FROM pm_items;
DROP TABLE pm_items;
ALTER TABLE pm_items_nullable_identifier RENAME TO pm_items;

CREATE INDEX pm_items_identifier ON pm_items(repo, provider, identifier);

CREATE INDEX pm_items_project ON pm_items(repo, provider, project_id);

CREATE TRIGGER mirror_pm_items_insert AFTER INSERT ON pm_items
BEGIN
    INSERT INTO tracker_items(repo, tracker, id, identifier, project_id, observed_at, needs_refresh,
        revision, branch_name, url, name, description, rank, completed, completed_at, due_date,
        state, team_id, assignee, completed_at_observed, due_date_observed, assignee_observed,
        claimed_project_id, project_id_observed)
    VALUES(NEW.repo, NEW.provider, NEW.id, NEW.identifier, NEW.project_id, NEW.observed_at,
        NEW.needs_refresh, NEW.revision, NEW.branch_name, NEW.url, NEW.name, NEW.description,
        NEW.rank, NEW.completed, NEW.completed_at, NEW.due_date, NEW.state, NEW.team_id,
        NEW.assignee, NEW.completed_at_observed, NEW.due_date_observed, NEW.assignee_observed,
        NEW.claimed_project_id, NEW.project_id_observed)
    ON CONFLICT(repo, tracker, id) DO UPDATE
    SET identifier=excluded.identifier, project_id=excluded.project_id,
        observed_at=excluded.observed_at, needs_refresh=excluded.needs_refresh,
        revision=excluded.revision, branch_name=excluded.branch_name, url=excluded.url,
        name=excluded.name, description=excluded.description, rank=excluded.rank,
        completed=excluded.completed, completed_at=excluded.completed_at,
        due_date=excluded.due_date, state=excluded.state, team_id=excluded.team_id,
        assignee=excluded.assignee, completed_at_observed=excluded.completed_at_observed,
        due_date_observed=excluded.due_date_observed, assignee_observed=excluded.assignee_observed,
        claimed_project_id=excluded.claimed_project_id,
        project_id_observed=excluded.project_id_observed
    WHERE identifier IS NOT excluded.identifier COLLATE BINARY OR project_id IS NOT
        excluded.project_id OR observed_at IS NOT excluded.observed_at OR needs_refresh IS NOT
        excluded.needs_refresh OR revision IS NOT excluded.revision OR branch_name IS NOT
        excluded.branch_name OR url IS NOT excluded.url OR name IS NOT excluded.name OR description
        IS NOT excluded.description OR rank IS NOT excluded.rank OR completed IS NOT
        excluded.completed OR completed_at IS NOT excluded.completed_at OR due_date IS NOT
        excluded.due_date OR state IS NOT excluded.state OR team_id IS NOT excluded.team_id OR
        assignee IS NOT excluded.assignee OR completed_at_observed IS NOT
        excluded.completed_at_observed OR due_date_observed IS NOT excluded.due_date_observed OR
        assignee_observed IS NOT excluded.assignee_observed OR claimed_project_id IS NOT
        excluded.claimed_project_id OR project_id_observed IS NOT excluded.project_id_observed;
END;

CREATE TRIGGER mirror_pm_items_update AFTER UPDATE ON pm_items
BEGIN
    UPDATE tracker_items
    SET repo=NEW.repo, tracker=NEW.provider, id=NEW.id, identifier=NEW.identifier,
        project_id=NEW.project_id, observed_at=NEW.observed_at, needs_refresh=NEW.needs_refresh,
        revision=NEW.revision, branch_name=NEW.branch_name, url=NEW.url, name=NEW.name,
        description=NEW.description, rank=NEW.rank, completed=NEW.completed,
        completed_at=NEW.completed_at, due_date=NEW.due_date, state=NEW.state, team_id=NEW.team_id,
        assignee=NEW.assignee, completed_at_observed=NEW.completed_at_observed,
        due_date_observed=NEW.due_date_observed, assignee_observed=NEW.assignee_observed,
        claimed_project_id=NEW.claimed_project_id, project_id_observed=NEW.project_id_observed
    WHERE repo=OLD.repo AND tracker=OLD.provider AND id=OLD.id AND (repo IS NOT NEW.repo OR tracker
        IS NOT NEW.provider OR id IS NOT NEW.id OR identifier IS NOT NEW.identifier COLLATE BINARY
        OR project_id IS NOT NEW.project_id OR observed_at IS NOT NEW.observed_at OR needs_refresh
        IS NOT NEW.needs_refresh OR revision IS NOT NEW.revision OR branch_name IS NOT
        NEW.branch_name OR url IS NOT NEW.url OR name IS NOT NEW.name OR description IS NOT
        NEW.description OR rank IS NOT NEW.rank OR completed IS NOT NEW.completed OR completed_at IS
        NOT NEW.completed_at OR due_date IS NOT NEW.due_date OR state IS NOT NEW.state OR team_id IS
        NOT NEW.team_id OR assignee IS NOT NEW.assignee OR completed_at_observed IS NOT
        NEW.completed_at_observed OR due_date_observed IS NOT NEW.due_date_observed OR
        assignee_observed IS NOT NEW.assignee_observed OR claimed_project_id IS NOT
        NEW.claimed_project_id OR project_id_observed IS NOT NEW.project_id_observed);
END;

CREATE TRIGGER mirror_pm_items_delete AFTER DELETE ON pm_items
BEGIN
    DELETE FROM tracker_items
    WHERE repo=OLD.repo AND tracker=OLD.provider AND id=OLD.id;
END;

DROP TRIGGER store_revision_repository_plans_insert;
CREATE TRIGGER store_revision_repository_plans_insert AFTER INSERT ON repository_plans
BEGIN
    INSERT INTO tasks(id,repository_id,issue_title,issue_description,
                      parent_task_id,
                      workspace_slug,planning_state,created_at,updated_at)
    WITH RECURSIVE name(part) AS (
        VALUES(rtrim(NEW.repo,'/'))
        UNION ALL SELECT substr(part,instr(part,'/')+1) FROM name WHERE instr(part,'/')>0
    )
    SELECT NEW.id,NEW.id,COALESCE(NULLIF(part,''),NEW.repo),'','6a270ff8-8482-5c54-9ba6-23d2786d9769','','planned',unixepoch(),unixepoch()
    FROM name WHERE instr(part,'/')=0;
    UPDATE store_revisions SET revision=revision+1 WHERE domain='planning';
END;

UPDATE work_links SET external_identifier=NULL
WHERE domain='tracker' AND provider='asana' AND external_kind='task';
UPDATE store_revisions SET revision=revision+1 WHERE domain='planning';

PRAGMA legacy_alter_table = OFF;
