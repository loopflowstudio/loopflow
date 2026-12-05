-- A slug belongs to the checkout whose directory it names.
ALTER TABLE task_checkouts ADD COLUMN workspace_slug TEXT NOT NULL DEFAULT '';
UPDATE task_checkouts SET workspace_slug=COALESCE(
    (SELECT t.workspace_slug FROM tasks t WHERE t.id=task_checkouts.task_id), '');

-- Completion can wait for a merge on a Machine without a checkout.
CREATE TABLE task_completion_requests (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    request INTEGER NOT NULL,
    error TEXT
) WITHOUT ROWID;
INSERT INTO task_completion_requests(task_id,request,error)
SELECT id,completion_request,completion_error FROM tasks WHERE completion_request IS NOT NULL;

CREATE TRIGGER store_revision_task_completion_requests_insert AFTER INSERT ON task_completion_requests
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_completion_requests_update AFTER UPDATE ON task_completion_requests
WHEN NEW.task_id IS NOT OLD.task_id OR NEW.request IS NOT OLD.request OR NEW.error IS NOT OLD.error
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_completion_requests_delete AFTER DELETE ON task_completion_requests
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- Work extends the existing rows. Writers in processes launched before the
-- upgrade keep their Task IDs, checkout, note owners, and execution history.
ALTER TABLE tasks ADD COLUMN short_name TEXT;
ALTER TABLE tasks ADD COLUMN superseded_by_id TEXT REFERENCES tasks(id);
CREATE INDEX tasks_superseded_by ON tasks(superseded_by_id);

DROP TRIGGER canonical_tasks_insert;
DROP TRIGGER canonical_tasks_update;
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
DROP TRIGGER store_revision_tasks_update;
CREATE TRIGGER store_revision_tasks_update AFTER UPDATE ON tasks
WHEN NEW.id IS NOT OLD.id OR NEW.repository_id IS NOT OLD.repository_id OR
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

CREATE TABLE work_pins (
    work_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id),
    pinned_at INTEGER NOT NULL
);
CREATE TABLE work_settings (
    work_id TEXT NOT NULL REFERENCES tasks(id),
    key TEXT NOT NULL,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(work_id,key)
) WITHOUT ROWID;
-- task_ee98b54cfeb64fe1bff4d6812a9bc41a removes these local import receipts.
CREATE TABLE legacy_wave_imports (
    repo_id TEXT NOT NULL REFERENCES repository_plans(id),
    path TEXT NOT NULL,
    work_id TEXT NOT NULL REFERENCES tasks(id),
    PRIMARY KEY(repo_id,path)
) WITHOUT ROWID;
CREATE INDEX idx_legacy_wave_imports_work ON legacy_wave_imports(work_id);
CREATE TABLE work_links (
    id TEXT PRIMARY KEY NOT NULL,
    repo_id TEXT NOT NULL,
    work_id TEXT NOT NULL REFERENCES tasks(id),
    domain TEXT NOT NULL,
    provider TEXT NOT NULL,
    external_kind TEXT NOT NULL,
    external_id TEXT NOT NULL,
    external_identifier TEXT,
    external_url TEXT,
    external_scope_id TEXT,
    config_json TEXT,
    synced_at INTEGER,
    unlinked_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_work_links_work ON work_links(work_id);
CREATE INDEX idx_work_links_identifier ON work_links(repo_id,external_identifier)
    WHERE unlinked_at IS NULL;

-- Each saved repository identity has its own root, including an identity that
-- no longer happens to be selected at its local checkout.
WITH RECURSIVE repository_names(id,repo,name) AS (
    SELECT id,repo,rtrim(repo,'/') FROM repository_plans
    UNION ALL
    SELECT id,repo,substr(name,instr(name,'/')+1)
    FROM repository_names WHERE instr(name,'/')>0
), first_work AS (
    SELECT repository_id,min(created_at) AS created_at FROM (
        SELECT r.id AS repository_id,w.created_at
        FROM waves w JOIN repository_plans r ON r.repo=w.repo AND r.selected=1
        UNION ALL
        SELECT repository_id,created_at FROM tasks
    ) GROUP BY repository_id
)
INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,issue_description,
                  workspace_slug,planning_state,created_at,updated_at)
SELECT r.id,r.id,r.id,COALESCE(NULLIF(r.name,''),r.repo),'','','planned',
       COALESCE(f.created_at,unixepoch()),COALESCE(f.created_at,unixepoch())
FROM repository_names r LEFT JOIN first_work f ON f.repository_id=r.id
WHERE instr(r.name,'/')=0;

-- Match held_wave_project_in. The held Project supplies the Wave's text
-- and link. Membership still resolves through every Project on that Wave.
CREATE TEMP TABLE held_projects(wave_id TEXT PRIMARY KEY,project_id TEXT NOT NULL) WITHOUT ROWID;
INSERT INTO held_projects(wave_id,project_id)
SELECT w.id,p.id FROM waves w JOIN projects p ON p.id=COALESCE(
    (SELECT id FROM projects WHERE wave_id=w.id AND id='proj_' || replace(w.id,'-','')),
    (SELECT id FROM projects WHERE wave_id=w.id ORDER BY created_at,id LIMIT 1)
);

INSERT INTO tasks(id,repository_id,parent_task_id,short_name,issue_identifier,issue_title,
                  issue_description,workspace_slug,planning_rank,planning_state,abandoned_at,abandon_reason,
                  planning_completed_at,created_at,updated_at,pm_snapshot_synced_at)
-- Named Work uses its name for addressing; this legacy label is only a
-- placeholder and must not interpret historical Wave IDs as issue identifiers.
SELECT w.id,r.id,COALESCE(w.parent_wave_id,r.id),w.name,'work:' || w.id,
       COALESCE(NULLIF(p.project_summary,''),w.name),COALESCE(p.description,''),'',COALESCE(p.planning_rank,0),
       CASE WHEN w.retired_at IS NOT NULL OR w.work_state='abandoned' THEN 'canceled'
            WHEN w.work_state='done' THEN 'completed' ELSE COALESCE(p.status,'planned') END,
       COALESCE(w.retired_at,CASE WHEN w.work_state='abandoned' THEN w.work_terminal_at END),
       w.retirement_reason,
       CASE WHEN w.work_state='done' THEN strftime('%Y-%m-%dT%H:%M:%SZ',w.work_terminal_at,'unixepoch') END,
       w.created_at,COALESCE(p.updated_at,w.created_at),p.pm_snapshot_synced_at
FROM waves w JOIN repository_plans r ON r.repo=w.repo AND r.selected=1
LEFT JOIN held_projects h ON h.wave_id=w.id LEFT JOIN projects p ON p.id=h.project_id;

UPDATE tasks AS t SET superseded_by_id=w.superseded_by_wave_id
FROM waves w WHERE w.id=t.id AND w.superseded_by_wave_id IN (SELECT id FROM tasks);

-- An explicit parent wins. A Wave at a different repository identity cannot
-- carry a Task across the repository boundary.
UPDATE tasks AS t SET parent_task_id=COALESCE(
    CASE WHEN t.parent_task_id IS NULL THEN (
        SELECT w.id FROM projects p JOIN tasks w ON w.id=p.wave_id
        WHERE p.id=t.project_id AND w.repository_id=t.repository_id
    ) ELSE (
        SELECT p.id FROM tasks p WHERE p.id=t.parent_task_id AND p.repository_id=t.repository_id
    ) END,
    t.repository_id)
WHERE t.short_name IS NULL AND t.id<>t.repository_id;

-- Equivalent named paths can contain twins at several depths. Length-prefix
-- the segments so that punctuation in a released Wave name is unambiguous.
CREATE TEMP TABLE wave_survivors (
    wave_id TEXT PRIMARY KEY,
    work_id TEXT NOT NULL
) WITHOUT ROWID;
INSERT INTO wave_survivors(wave_id,work_id)
WITH RECURSIVE paths(id,repository_id,address) AS (
    SELECT id,repository_id,'' FROM tasks WHERE id=repository_id
    UNION ALL
    SELECT w.id,p.repository_id,p.address ||
        CASE WHEN w.abandoned_at IS NOT NULL OR w.planning_completed_at IS NOT NULL
             THEN 'id' || length(w.id) || ':' || w.id
             ELSE length(w.short_name) || ':' || lower(w.short_name) END
    FROM paths p JOIN tasks w ON w.parent_task_id=p.id AND w.repository_id=p.repository_id
    WHERE w.short_name IS NOT NULL
)
SELECT w.id,first_value(w.id) OVER (
    PARTITION BY p.repository_id,p.address ORDER BY w.created_at,w.id
)
FROM paths p JOIN tasks w ON w.id=p.id WHERE w.short_name IS NOT NULL;

UPDATE tasks AS w SET
    abandoned_at=unixepoch(),abandon_reason='superseded',planning_state='canceled',
    superseded_by_id=s.work_id,updated_at=unixepoch()
FROM wave_survivors s WHERE w.id=s.wave_id AND s.wave_id<>s.work_id;
UPDATE tasks AS w SET parent_task_id=s.work_id
FROM wave_survivors s
WHERE w.parent_task_id=s.wave_id AND s.wave_id<>s.work_id AND w.abandoned_at IS NULL
    AND CASE WHEN w.short_name IS NOT NULL THEN w.planning_completed_at IS NULL
             ELSE w.planning_state IS NOT 'completed' END;

-- A tracker's Project status supplies a label. A named Work ends when the
-- writer records its ending, including the completion time of a done Wave.
CREATE UNIQUE INDEX tasks_sibling_work_name ON tasks(parent_task_id,lower(short_name))
    WHERE short_name IS NOT NULL AND (abandoned_at IS NULL AND planning_completed_at IS NULL);
CREATE INDEX tasks_repository_work_name ON tasks(repository_id,lower(short_name))
    WHERE short_name IS NOT NULL;
CREATE INDEX tasks_retired_names_by_parent ON tasks(parent_task_id)
    WHERE short_name IS NOT NULL AND abandoned_at IS NOT NULL;
CREATE INDEX work_memories_work_owner ON work_memories(repo,owner_id,retired_at);

INSERT INTO work_pins(work_id,pinned_at)
SELECT s.work_id,min(w.created_at)
FROM waves w JOIN wave_survivors s ON s.wave_id=w.id
WHERE w.retired_at IS NULL GROUP BY s.work_id;

-- Retain the old owner namespace so independent upgrades assign the same
-- link IDs even when a Project and a Task share a UUID suffix. A binding
-- that predates tracker observations was Linear.
-- The tracker Project name and slug are independent of the Work's title.
INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,external_identifier,
                       external_url,config_json,synced_at,created_at,updated_at)
SELECT 'link_' || p.id,w.repository_id,w.id,'tracker',COALESCE(o.tracker,'linear'),
       'project',p.external_project_id,p.project_slug,o.url,
       json_object('name',p.project_name),p.pm_snapshot_synced_at,w.created_at,COALESCE(w.updated_at,w.created_at)
FROM held_projects h JOIN projects p ON p.id=h.project_id JOIN tasks w ON w.id=h.wave_id
JOIN waves old ON old.id=w.id
LEFT JOIN tracker_projects o ON (o.repo,o.tracker,o.id)=(old.repo,(
    SELECT tracker FROM tracker_projects WHERE repo=old.repo AND id=p.external_project_id
        AND tracker IN ('linear','asana')
    ORDER BY observed_at DESC,tracker LIMIT 1
),p.external_project_id)
WHERE p.external_project_id IS NOT NULL;

INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,external_identifier,
                       external_url,external_scope_id,synced_at,created_at,updated_at)
SELECT 'link_' || t.id,t.repository_id,t.id,'tracker',COALESCE(o.tracker,'linear'),
       CASE o.tracker WHEN 'asana' THEN 'task' ELSE 'issue' END,
       t.external_issue_id,t.issue_identifier,t.planning_url,t.planning_team_id,
       t.pm_snapshot_synced_at,t.created_at,COALESCE(t.updated_at,t.created_at)
FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
LEFT JOIN tracker_items o ON (o.repo,o.tracker,o.id)=(r.repo,(
    SELECT tracker FROM tracker_items WHERE repo=r.repo AND id=t.external_issue_id
        AND tracker IN ('linear','asana')
    ORDER BY observed_at DESC,tracker LIMIT 1
),t.external_issue_id)
WHERE t.external_issue_id IS NOT NULL;

-- The surviving Wave's link wins when both twins have one of that kind.
-- Retain the other link as a tombstone under the surviving Work.
WITH ranked AS MATERIALIZED (
    SELECT l.id,s.work_id,row_number() OVER (
        PARTITION BY s.work_id,l.domain,l.provider,l.external_kind
        ORDER BY (l.work_id=s.work_id) DESC,l.created_at,l.id
    ) AS position
    FROM work_links l JOIN wave_survivors s ON s.wave_id=l.work_id
)
UPDATE work_links AS l SET work_id=r.work_id,
    unlinked_at=CASE WHEN r.position>1 THEN unixepoch() END
FROM ranked r WHERE r.id=l.id AND (l.work_id<>r.work_id OR r.position>1);

CREATE UNIQUE INDEX idx_work_links_tracker_kind ON work_links(work_id,domain,provider,external_kind)
    WHERE domain='tracker' AND unlinked_at IS NULL;

CREATE UNIQUE INDEX idx_work_links_external ON work_links(repo_id,external_id,domain,provider)
    WHERE unlinked_at IS NULL;

-- Old binaries still write the existing name and kind of each note owner.
-- A Project's notes belong to the named Work that absorbs it.
UPDATE work_memories AS m SET owner_kind='wave',owner_id=p.wave_id
FROM projects p WHERE m.owner_kind='project' AND p.id=m.owner_id
    AND p.wave_id IN (SELECT wave_id FROM wave_survivors);
UPDATE work_memories AS m SET owner_id=s.work_id
FROM wave_survivors s WHERE m.owner_kind='wave' AND m.owner_id=s.wave_id AND s.work_id<>s.wave_id;
UPDATE work_memories AS m SET owner_kind='repository',owner_id=NULL
WHERE m.owner_id IS NOT NULL
    AND NOT EXISTS(SELECT 1 FROM tasks t WHERE t.id=m.owner_id)
    AND EXISTS(SELECT 1 FROM repository_plans r WHERE r.repo=m.repo AND r.selected=1);

-- A released writer can promote a note to a Project while an older process
-- is still using this store. Translate at the write so readers see one owner.
CREATE TRIGGER work_memory_project_owner_update AFTER UPDATE OF owner_kind,owner_id ON work_memories
WHEN NEW.owner_kind='project'
BEGIN
    UPDATE work_memories SET (owner_kind,owner_id)=(
        SELECT CASE WHEN t.id IS NULL THEN 'repository' ELSE 'wave' END,
               COALESCE(t.superseded_by_id,t.id)
        FROM (SELECT NEW.owner_id AS id) former
        LEFT JOIN projects p ON p.id=former.id
        LEFT JOIN tasks t ON t.id=p.wave_id AND EXISTS(
            SELECT 1 FROM repository_plans r WHERE r.id=t.repository_id AND r.repo=NEW.repo
        )
    ) WHERE id=NEW.id;
END;

CREATE TRIGGER work_memory_project_owner_insert AFTER INSERT ON work_memories
WHEN NEW.owner_kind='project'
BEGIN
    UPDATE work_memories SET owner_id=owner_id WHERE id=NEW.id;
END;

-- A tracker action keeps its destination through the upgrade. Project actions
-- belong to the Work that absorbed the Project, even when the Work's tracker
-- link has changed. An unsent action for a discarded link cannot be delivered.
ALTER TABLE tracker_actions ADD COLUMN work_id TEXT REFERENCES tasks(id);
UPDATE tracker_actions AS a SET remote_id=p.external_project_id
FROM projects p WHERE p.id=a.project_id AND p.external_project_id IS NOT NULL
    AND a.remote_id IS NULL AND a.phase IN ('queued','sent');
WITH actions AS MATERIALIZED (
    SELECT a.seq,COALESCE(a.task_id,s.work_id) AS work_id,
        (a.phase IN ('queued','conflicted') OR (a.phase='sent' AND p.external_project_id IS NULL))
        AND a.project_id IS NOT NULL AND
        (h.project_id IS NULL OR (s.wave_id<>s.work_id AND (l.id IS NULL OR l.unlinked_at IS NOT NULL))) AS displaced
    FROM tracker_actions a LEFT JOIN projects p ON p.id=a.project_id
    LEFT JOIN held_projects h ON h.project_id=p.id
    LEFT JOIN wave_survivors s ON s.wave_id=COALESCE(a.wave_id,p.wave_id)
    LEFT JOIN work_links l ON l.id='link_' || p.id
)
UPDATE tracker_actions AS a SET
    work_id=c.work_id,
    phase=CASE WHEN c.displaced THEN 'retired' ELSE a.phase END,
    error=CASE WHEN c.displaced THEN 'the original Project link did not survive the Work upgrade' ELSE a.error END,
    retired_at=CASE WHEN c.displaced THEN unixepoch() ELSE a.retired_at END
FROM actions c WHERE a.seq=c.seq;
CREATE INDEX tracker_actions_work ON tracker_actions(work_id,subject,seq);

-- Released writers still address the tracker destination with its old ID.
CREATE TRIGGER tracker_action_legacy_owner AFTER INSERT ON tracker_actions
WHEN NEW.work_id IS NULL
BEGIN
    UPDATE tracker_actions SET work_id=(
        SELECT COALESCE(w.superseded_by_id,w.id) FROM tasks w
        WHERE w.id=COALESCE(NEW.task_id,NEW.wave_id,(SELECT p.wave_id FROM projects p WHERE p.id=NEW.project_id))
    ) WHERE seq=NEW.seq;
END;
DROP TRIGGER store_revision_tracker_actions_update;
CREATE TRIGGER store_revision_tracker_actions_update AFTER UPDATE ON tracker_actions
WHEN NEW.seq IS NOT OLD.seq OR NEW.id IS NOT OLD.id OR NEW.work_id IS NOT OLD.work_id OR
    NEW.wave_id IS NOT OLD.wave_id OR NEW.project_id IS NOT OLD.project_id OR
    NEW.task_id IS NOT OLD.task_id OR NEW.subject IS NOT OLD.subject OR
    NEW.kind IS NOT OLD.kind OR NEW.value_json IS NOT OLD.value_json OR
    NEW.base_json IS NOT OLD.base_json OR NEW.retired_at IS NOT OLD.retired_at OR
    NEW.conflict_json IS NOT OLD.conflict_json OR
    NEW.phase IS NOT OLD.phase OR NEW.tracker IS NOT OLD.tracker OR
    NEW.remote_id IS NOT OLD.remote_id OR NEW.confirmed_revision IS NOT OLD.confirmed_revision OR
    NEW.error IS NOT OLD.error OR NEW.sent_at IS NOT OLD.sent_at OR
    (NEW.looked_at IS NULL) IS NOT (OLD.looked_at IS NULL)
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;


-- Creating a repository plan creates its root, even from an older binary.
DROP TRIGGER store_revision_repository_plans_insert;
CREATE TRIGGER store_revision_repository_plans_insert AFTER INSERT ON repository_plans
BEGIN
    INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,issue_description,
                      workspace_slug,planning_state,created_at,updated_at)
    WITH RECURSIVE name(part) AS (
        VALUES(rtrim(NEW.repo,'/'))
        UNION ALL SELECT substr(part,instr(part,'/')+1) FROM name WHERE instr(part,'/')>0
    )
    SELECT NEW.id,NEW.id,NEW.id,COALESCE(NULLIF(part,''),NEW.repo),'','','planned',unixepoch(),unixepoch()
    FROM name WHERE instr(part,'/')=0;
    UPDATE store_revisions SET revision=revision+1 WHERE domain='planning';
END;

CREATE TRIGGER task_insert_work_parent AFTER INSERT ON tasks
WHEN (NEW.parent_task_id IS NULL AND NEW.id<>NEW.repository_id) OR NEW.short_name IS NOT NULL
BEGIN
    UPDATE tasks SET parent_task_id=COALESCE(NEW.parent_task_id,
        (SELECT COALESCE(w.superseded_by_id,w.id) FROM projects p JOIN tasks w ON w.id=p.wave_id
         WHERE p.id=NEW.project_id AND w.repository_id=NEW.repository_id),
        NEW.repository_id),
        workspace_slug=CASE WHEN NEW.short_name IS NOT NULL THEN '' ELSE NEW.workspace_slug END
    WHERE id=NEW.id;
END;

-- The released planning writer inserts the identity, then writes the optional
-- parent Task. Its NULL clears that field even during initial creation.
DROP TRIGGER task_update_tasks_standing;
CREATE TRIGGER task_update_tasks_standing
AFTER UPDATE OF planning_completed,abandoned_at,parent_task_id ON tasks
WHEN NEW.planning_completed IS NOT OLD.planning_completed OR NEW.abandoned_at IS NOT OLD.abandoned_at
    OR NEW.parent_task_id IS NOT OLD.parent_task_id
BEGIN
    UPDATE tasks SET parent_task_id=COALESCE(
        (SELECT COALESCE(w.superseded_by_id,w.id) FROM projects p JOIN tasks w ON w.id=p.wave_id
         WHERE p.id=NEW.project_id AND w.repository_id=NEW.repository_id),
         NEW.repository_id)
    WHERE id=NEW.id AND NEW.parent_task_id IS NULL AND NEW.id<>NEW.repository_id;
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

-- A Graph launched before install can still reach end on the old binary.
-- Apply only changes to the old request so an unrelated update cannot
-- resurrect a request that a newer binary already completed.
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

CREATE TRIGGER store_revision_work_links_insert AFTER INSERT ON work_links
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_links_update AFTER UPDATE ON work_links
WHEN NEW.id IS NOT OLD.id OR NEW.repo_id IS NOT OLD.repo_id OR NEW.work_id IS NOT OLD.work_id OR
    NEW.domain IS NOT OLD.domain OR NEW.provider IS NOT OLD.provider OR NEW.external_kind IS NOT OLD.external_kind OR
    NEW.external_id IS NOT OLD.external_id OR NEW.external_identifier IS NOT OLD.external_identifier OR
    NEW.external_url IS NOT OLD.external_url OR NEW.external_scope_id IS NOT OLD.external_scope_id OR
    NEW.config_json IS NOT OLD.config_json OR NEW.unlinked_at IS NOT OLD.unlinked_at OR
    NEW.created_at IS NOT OLD.created_at OR NEW.updated_at IS NOT OLD.updated_at OR
    (NEW.synced_at IS NULL) IS NOT (OLD.synced_at IS NULL)
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_links_delete AFTER DELETE ON work_links
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TRIGGER store_revision_work_pins_insert AFTER INSERT ON work_pins
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_pins_update AFTER UPDATE ON work_pins
WHEN NEW.work_id IS NOT OLD.work_id OR NEW.pinned_at IS NOT OLD.pinned_at
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_pins_delete AFTER DELETE ON work_pins
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TRIGGER store_revision_work_settings_insert AFTER INSERT ON work_settings
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_settings_update AFTER UPDATE ON work_settings
WHEN NEW.work_id IS NOT OLD.work_id OR NEW.key IS NOT OLD.key
    OR NEW.value_json IS NOT OLD.value_json OR NEW.updated_at IS NOT OLD.updated_at
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_settings_delete AFTER DELETE ON work_settings
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TRIGGER store_revision_legacy_wave_imports_insert AFTER INSERT ON legacy_wave_imports
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_legacy_wave_imports_update AFTER UPDATE ON legacy_wave_imports
WHEN NEW.repo_id IS NOT OLD.repo_id OR NEW.path IS NOT OLD.path OR NEW.work_id IS NOT OLD.work_id
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_legacy_wave_imports_delete AFTER DELETE ON legacy_wave_imports
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- leaving: tasks.workspace_slug LOO-1199
-- leaving: tasks.completion_request LOO-1199
-- leaving: tasks.completion_error LOO-1199

-- Keep the released owner spellings legal for processes already running.
-- Each v1 sequence gets two positions, for Work and its tracker link. A
-- saved read advances past both positions it already took in v1.
CREATE TEMP TABLE plan_work_owners (
    old_table TEXT NOT NULL,
    old_id TEXT NOT NULL,
    owner_table TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    PRIMARY KEY(old_table,old_id,owner_table)
) WITHOUT ROWID;
INSERT INTO plan_work_owners
SELECT 'waves',w.id,'tasks',w.id FROM waves w JOIN tasks t ON t.id=w.id
UNION ALL SELECT 'projects',p.project_id,'tasks',p.wave_id FROM held_projects p
UNION ALL SELECT 'tasks',id,'tasks',id FROM tasks
UNION ALL SELECT 'projects',p.project_id,'work_links',l.id
          FROM held_projects p JOIN work_links l ON l.id='link_' || p.project_id
UNION ALL SELECT 'tasks',t.id,'work_links',l.id FROM tasks t JOIN work_links l ON l.id='link_' || t.id;

CREATE TABLE plan_changes_by_work (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    repo TEXT NOT NULL,
    owner_table TEXT NOT NULL CHECK(owner_table IN
        ('waves','projects','tasks','task_comments','work_memories','work_links')),
    owner_id TEXT NOT NULL,
    UNIQUE(owner_table,owner_id)
);
INSERT INTO plan_changes_by_work(seq,repo,owner_table,owner_id)
SELECT max(c.seq*2+(m.owner_table='work_links')),c.repo,m.owner_table,m.owner_id
FROM plan_changes c JOIN plan_work_owners m ON (m.old_table,m.old_id)=(c.owner_table,c.owner_id)
GROUP BY c.repo,m.owner_table,m.owner_id
UNION ALL SELECT seq*2,repo,owner_table,owner_id FROM plan_changes
WHERE owner_table IN ('work_memories','task_comments');

INSERT INTO sqlite_sequence(name,seq)
SELECT 'plan_changes_by_work',seq*2+1 FROM sqlite_sequence
WHERE name='plan_changes' AND NOT EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='plan_changes_by_work');
UPDATE sqlite_sequence SET seq=MAX(seq,(SELECT seq*2+1 FROM sqlite_sequence WHERE name='plan_changes'))
WHERE name='plan_changes_by_work' AND EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='plan_changes');
DROP TABLE plan_changes;
ALTER TABLE plan_changes_by_work RENAME TO plan_changes;
CREATE INDEX plan_changes_repo ON plan_changes(repo,seq);
CREATE TRIGGER store_revision_plan_changes_insert AFTER INSERT ON plan_changes
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_plan_changes_update AFTER UPDATE ON plan_changes
WHEN NEW.seq IS NOT OLD.seq OR NEW.repo IS NOT OLD.repo OR
    NEW.owner_table IS NOT OLD.owner_table OR NEW.owner_id IS NOT OLD.owner_id
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_plan_changes_delete AFTER DELETE ON plan_changes
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- Translate pending fields independently of the frozen upload. Two Machines
-- can edit different fields of the same Work while neither is reachable.
WITH fields(old_field,owner_table,field) AS (
    VALUES ('wave_name','tasks','short_name'),('wave_name','tasks','title'),
           ('wave_parent','tasks','parent_id'),('wave_retired','tasks','ended_at'),
           ('wave_retired','tasks','status'),('wave_retired','tasks','end_reason'),
           ('wave_retired','tasks','superseded_by_id'),
           ('project_summary','tasks','title'),('project_description','tasks','description'),
           ('project_status','tasks','status'),('project_rank','tasks','rank'),
           ('task_project','tasks','parent_id'),('task_parent','tasks','parent_id'),
           ('task_title','tasks','title'),('task_description','tasks','description'),
           ('task_rank','tasks','rank'),('task_assignee','tasks','assignee'),
           ('task_due_date','tasks','due_date'),('task_deleted_at','tasks','deleted_at'),
           ('task_branch','tasks','branch'),('task_pull_request','tasks','pull_request'),
           ('disposition','tasks','status'),('disposition','tasks','ended_at'),
           ('project_linear_id','work_links',''),('project_slug','work_links','external_identifier'),
           ('project_name','work_links','config_json'),
           ('task_linear_id','work_links',''),('task_identifier','work_links','external_identifier'),
           ('task_url','work_links','external_url'),('task_team','work_links','external_scope_id'),
           ('','tasks',''),('','work_links','')
),
pending AS MATERIALIZED (
    SELECT u.repo,m.owner_table,m.owner_id,f.field
    FROM plan_unsent u JOIN plan_work_owners m ON (m.old_table,m.old_id)=(u.owner_table,u.owner_id)
    JOIN fields f ON (f.old_field,f.owner_table)=(u.field,m.owner_table)
)
INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
SELECT repo,owner_table,owner_id,field FROM pending;
DELETE FROM plan_unsent WHERE owner_table IN ('waves','projects')
   OR (owner_table='tasks' AND (field GLOB 'task_*' OR field='disposition'));
UPDATE plan_carriers SET seen_seq=seen_seq*2+1 WHERE carrier='hub' AND seen_seq IS NOT NULL;
UPDATE plan_outgoing SET page=NULL WHERE page IS NOT NULL;
-- Older receipts can name v1-only record kinds. The sender reserves a
-- fresh sequence at cutover, so the accepted sequence alone is sufficient.
UPDATE plan_received SET not_taken='[]' WHERE not_taken<>'[]';
DROP TABLE plan_work_owners;
DROP TABLE wave_survivors;
DROP TABLE held_projects;

-- Running v1 Graphs still publish under the released Task field names.
-- Normalize their pending Work edits as they arrive during the expand window.
CREATE TRIGGER plan_unsent_released_task_field AFTER INSERT ON plan_unsent
WHEN NEW.owner_table='tasks' AND NEW.field IN (
    'task_project','task_parent','task_title','task_description','task_rank','task_assignee',
    'task_due_date','task_deleted_at','task_branch','task_pull_request','disposition')
BEGIN
    INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
    VALUES(NEW.repo,'tasks',NEW.owner_id,CASE NEW.field
        WHEN 'task_project' THEN 'parent_id'
        WHEN 'task_parent' THEN 'parent_id'
        WHEN 'disposition' THEN 'status'
        ELSE substr(NEW.field,6) END);
    INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
    SELECT NEW.repo,'tasks',NEW.owner_id,'ended_at' WHERE NEW.field='disposition';
    DELETE FROM plan_unsent WHERE (repo,owner_table,owner_id,field)=
        (NEW.repo,NEW.owner_table,NEW.owner_id,NEW.field);
END;

-- Current Session membership follows Work ancestry. A Project can still supply
-- the Wave for a released writer whose Wave has no Work row yet.
CREATE VIEW work_released_waves AS
SELECT t.id AS work_id,
    (WITH RECURSIVE lineage(id,parent_id,depth) AS (
        SELECT t.id,t.parent_task_id,0
        UNION ALL
        SELECT a.id,a.parent_task_id,l.depth+1
        FROM lineage l CROSS JOIN tasks a ON a.id=l.parent_id AND a.repository_id=t.repository_id
    )
    SELECT l.id FROM lineage l CROSS JOIN waves w ON w.id=l.id
    CROSS JOIN tasks a ON a.id=l.id WHERE a.short_name IS NOT NULL
    ORDER BY l.depth LIMIT 1) AS wave_id,
    (SELECT p.wave_id FROM projects p WHERE p.id=t.project_id
       AND NOT EXISTS(SELECT 1 FROM tasks w WHERE w.id=p.wave_id)) AS legacy_wave_id
FROM tasks t;

-- Named Work primaries without a released Wave own their Session through task_id.
-- Their scope is independent of the Work's released Project membership.
DROP TRIGGER validate_conversation_ancestry_insert;
CREATE TRIGGER validate_conversation_ancestry_insert BEFORE INSERT ON agent_sessions
WHEN NEW.task_id IS NOT NULL AND NEW.primary_scope IS NOT 'wave'
     AND NEW.wave_id IS NOT NULL
     AND NEW.wave_id IS NOT (SELECT COALESCE(wave_id,legacy_wave_id)
                             FROM work_released_waves WHERE work_id=NEW.task_id)
BEGIN SELECT RAISE(ABORT,'Session Task and Wave disagree'); END;

DROP TRIGGER validate_conversation_ancestry_update;
CREATE TRIGGER validate_conversation_ancestry_update BEFORE UPDATE OF task_id,wave_id ON agent_sessions
BEGIN
    SELECT CASE WHEN NEW.task_id IS NOT NULL AND NEW.wave_id IS NOT NULL
        AND NEW.wave_id IS NOT (SELECT COALESCE(wave_id,legacy_wave_id)
                                FROM work_released_waves WHERE work_id=NEW.task_id)
        THEN RAISE(ABORT,'Session Task and Wave disagree') END;
    SELECT CASE WHEN OLD.task_id IS NOT NULL AND NEW.task_id IS NOT OLD.task_id
        THEN RAISE(ABORT,'Session Task binding is permanent') END;
    SELECT CASE WHEN OLD.task_id IS NULL AND OLD.wave_id IS NOT NULL AND NEW.wave_id IS NOT OLD.wave_id
        AND NOT (OLD.primary_scope IS 'wave' AND NEW.primary_scope IS NULL AND NEW.wave_id IS NULL)
        THEN RAISE(ABORT,'Wave Session binding is permanent') END;
END;

DROP TRIGGER task_session_membership;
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

DROP TRIGGER project_task_session_membership;
CREATE TRIGGER project_task_session_membership AFTER UPDATE OF wave_id ON projects
WHEN NEW.wave_id IS NOT OLD.wave_id
BEGIN
    UPDATE agent_sessions SET wave_id=COALESCE(m.wave_id,m.legacy_wave_id)
    FROM work_released_waves m
    WHERE agent_sessions.task_id=m.work_id AND primary_scope IS NULL
      AND agent_sessions.wave_id IS NOT COALESCE(m.wave_id,m.legacy_wave_id)
      AND m.work_id IN (SELECT id FROM tasks WHERE project_id=NEW.id);
END;

-- Reconcile current membership after backfilling the Work tree. Captures keep
-- the attribution they had when they were recorded.
UPDATE agent_sessions SET wave_id=COALESCE(m.wave_id,m.legacy_wave_id)
FROM work_released_waves m
WHERE agent_sessions.task_id=m.work_id AND primary_scope IS NULL
  AND agent_sessions.wave_id IS NOT COALESCE(m.wave_id,m.legacy_wave_id);
