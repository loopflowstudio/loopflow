-- Apply after the checkout and completion backfill in unify_work_tree.sql.
-- Register this cutover with the Work writers.
CREATE TABLE works (
    id TEXT PRIMARY KEY NOT NULL,
    repo_id TEXT NOT NULL,
    parent_id TEXT REFERENCES works(id) DEFERRABLE INITIALLY DEFERRED,
    short_name TEXT,
    title TEXT NOT NULL,
    description TEXT,
    rank INTEGER NOT NULL DEFAULT 0,
    branch TEXT,
    status TEXT NOT NULL,
    ended_at INTEGER,
    end_reason TEXT,
    superseded_by_id TEXT REFERENCES works(id) DEFERRABLE INITIALLY DEFERRED,
    deleted_at INTEGER,
    promoted_at INTEGER,
    assignee TEXT,
    due_date TEXT,
    pull_request TEXT,
    planning_revision INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    synced_at INTEGER
);
CREATE INDEX idx_works_repo ON works(repo_id);
CREATE INDEX idx_works_parent ON works(parent_id);
CREATE INDEX idx_works_superseded_by ON works(superseded_by_id);
CREATE INDEX idx_works_repo_name ON works(repo_id,lower(short_name))
    WHERE short_name IS NOT NULL AND ended_at IS NULL;

CREATE TABLE work_pins (
    work_id TEXT PRIMARY KEY NOT NULL REFERENCES works(id),
    pinned_at INTEGER NOT NULL
);
CREATE TABLE work_settings (
    work_id TEXT NOT NULL REFERENCES works(id),
    key TEXT NOT NULL,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(work_id,key)
) WITHOUT ROWID;
CREATE TABLE work_links (
    id TEXT PRIMARY KEY NOT NULL,
    repo_id TEXT NOT NULL,
    work_id TEXT NOT NULL REFERENCES works(id),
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

WITH RECURSIVE
    repository_names(id,repo,name) AS (
        SELECT id,repo,rtrim(repo,'/') FROM repository_plans WHERE selected=1
        UNION ALL
        SELECT id,repo,substr(name,instr(name,'/')+1)
        FROM repository_names WHERE instr(name,'/')>0
    ),
    first_work AS (
        SELECT repo,min(created_at) AS created_at FROM (
            SELECT repo,created_at FROM waves
            UNION ALL
            SELECT r.repo,t.created_at FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
        ) GROUP BY repo
    )
INSERT INTO works(id,repo_id,title,status,created_at,updated_at)
SELECT r.id,r.id,COALESCE(NULLIF(r.name,''),r.repo),'planned',
       COALESCE(f.created_at,unixepoch()),COALESCE(f.created_at,unixepoch())
FROM repository_names r LEFT JOIN first_work f ON f.repo=r.repo
WHERE instr(r.name,'/')=0;

-- Match held_wave_project_in. The held Project supplies the Wave's text
-- and link. Membership still resolves through every Project on that Wave.
CREATE TEMP TABLE held_projects(wave_id TEXT PRIMARY KEY,project_id TEXT NOT NULL) WITHOUT ROWID;
INSERT INTO held_projects(wave_id,project_id)
SELECT w.id,p.id FROM waves w JOIN projects p ON p.id=COALESCE(
    (SELECT id FROM projects WHERE wave_id=w.id AND id='proj_' || replace(w.id,'-','')),
    (SELECT id FROM projects WHERE wave_id=w.id ORDER BY created_at,id LIMIT 1)
);

INSERT INTO works(id,repo_id,parent_id,short_name,title,description,rank,status,
                  ended_at,end_reason,superseded_by_id,promoted_at,created_at,updated_at,synced_at)
SELECT w.id,r.id,COALESCE(w.parent_wave_id,r.id),w.name,
       COALESCE(NULLIF(p.project_summary,''),w.name),p.description,COALESCE(p.planning_rank,0),
       CASE WHEN w.retired_at IS NOT NULL OR w.work_state='abandoned' THEN 'canceled'
            WHEN w.work_state='done' THEN 'completed' ELSE COALESCE(p.status,'planned') END,
       COALESCE(w.retired_at,w.work_terminal_at),w.retirement_reason,w.superseded_by_wave_id,
       w.promoted_at,w.created_at,COALESCE(p.updated_at,w.created_at),p.pm_snapshot_synced_at
FROM waves w JOIN repository_plans r ON r.repo=w.repo AND r.selected=1
LEFT JOIN held_projects h ON h.wave_id=w.id LEFT JOIN projects p ON p.id=h.project_id;

INSERT INTO works(id,repo_id,parent_id,title,description,rank,status,ended_at,end_reason,deleted_at,
                  branch,assignee,due_date,pull_request,planning_revision,created_at,updated_at,synced_at)
SELECT t.id,r.id,COALESCE(t.parent_task_id,p.wave_id,r.id),COALESCE(t.issue_title,t.issue_identifier),
       t.issue_description,t.planning_rank,
       CASE WHEN t.abandoned_at IS NOT NULL THEN 'canceled'
            ELSE COALESCE(t.planning_state,'unstarted') END,
       COALESCE(t.abandoned_at,unixepoch(t.planning_completed_at)),t.abandon_reason,t.planning_deleted_at,
       t.planning_branch_name,t.planning_assignee,t.planning_due_date,t.planning_pull_request,t.planning_revision,
       t.created_at,COALESCE(t.updated_at,t.created_at),t.pm_snapshot_synced_at
FROM tasks t JOIN repository_plans locator ON locator.id=t.repository_id
JOIN repository_plans r ON r.repo=locator.repo AND r.selected=1
LEFT JOIN projects p ON p.id=t.project_id;

-- Equivalent named paths can contain more twins under the twins themselves.
-- Use length-prefixed segments so historical name punctuation is unambiguous.
-- An already-ended Wave keeps its own path and its children's ancestry.
CREATE TEMP TABLE wave_survivors (
    wave_id TEXT PRIMARY KEY,
    work_id TEXT NOT NULL
) WITHOUT ROWID;
INSERT INTO wave_survivors(wave_id,work_id)
WITH RECURSIVE paths(id,repo_id,address) AS (
    SELECT id,id,'' FROM works WHERE parent_id IS NULL
    UNION ALL
    SELECT w.id,p.repo_id,p.address || CASE WHEN w.ended_at IS NOT NULL THEN 'id' || length(w.id) || ':' || w.id
        ELSE length(w.short_name) || ':' || lower(w.short_name) END
    FROM paths p JOIN works w ON w.parent_id=p.id AND w.repo_id=p.repo_id
    WHERE w.short_name IS NOT NULL
)
SELECT w.id,first_value(w.id) OVER (
    PARTITION BY p.repo_id,p.address ORDER BY w.created_at,w.id
)
FROM paths p JOIN works w ON w.id=p.id WHERE w.short_name IS NOT NULL;

UPDATE works AS w SET
    ended_at=unixepoch(),end_reason='superseded',status='canceled',superseded_by_id=s.work_id,
    updated_at=unixepoch()
FROM wave_survivors s WHERE w.id=s.wave_id AND s.wave_id<>s.work_id;
UPDATE works AS w SET parent_id=s.work_id
FROM wave_survivors s
WHERE w.parent_id=s.wave_id AND s.wave_id<>s.work_id AND w.ended_at IS NULL;

CREATE UNIQUE INDEX idx_works_sibling_name ON works(parent_id,lower(short_name))
    WHERE short_name IS NOT NULL AND ended_at IS NULL;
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
SELECT 'link_' || p.id,w.repo_id,w.id,'tracker',COALESCE(o.tracker,'linear'),
       'project',p.external_project_id,p.project_slug,o.url,
       json_object('name',p.project_name),p.pm_snapshot_synced_at,w.created_at,w.updated_at
FROM held_projects h JOIN projects p ON p.id=h.project_id JOIN works w ON w.id=h.wave_id
JOIN waves old ON old.id=w.id
LEFT JOIN tracker_projects o ON (o.repo,o.tracker,o.id)=(old.repo,(
    SELECT tracker FROM tracker_projects WHERE repo=old.repo AND id=p.external_project_id
        AND tracker IN ('linear','asana')
    ORDER BY observed_at DESC,tracker LIMIT 1
),p.external_project_id)
WHERE p.external_project_id IS NOT NULL;

INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,external_identifier,
                       external_url,external_scope_id,synced_at,created_at,updated_at)
SELECT 'link_' || t.id,w.repo_id,w.id,'tracker',COALESCE(o.tracker,'linear'),
       CASE o.tracker WHEN 'asana' THEN 'task' ELSE 'issue' END,
       t.external_issue_id,t.issue_identifier,t.planning_url,t.planning_team_id,
       t.pm_snapshot_synced_at,w.created_at,w.updated_at
FROM tasks t JOIN works w ON w.id=t.id JOIN repository_plans r ON r.id=w.repo_id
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

-- Different repository locators could previously carry the same tracker
-- object. Keep the selected locator's binding and retain the other Work.
WITH bindings AS MATERIALIZED (
    SELECT l.id,row_number() OVER (
        PARTITION BY l.repo_id,l.domain,l.provider,l.external_id
        ORDER BY (t.repository_id=l.repo_id) DESC,l.created_at,l.id
    ) AS position
    FROM work_links l LEFT JOIN tasks t ON t.id=l.work_id WHERE l.unlinked_at IS NULL
)
UPDATE work_links SET unlinked_at=unixepoch()
FROM bindings b WHERE work_links.id=b.id AND b.position>1;
CREATE UNIQUE INDEX idx_work_links_external ON work_links(repo_id,external_id,domain,provider)
    WHERE unlinked_at IS NULL;

-- A removed Wave's notes already read at its first surviving ancestor.
-- Persist that owner so readers only need the Work lineage.
CREATE TEMP TABLE memory_areas (
    wave_id TEXT PRIMARY KEY,
    work_id TEXT NOT NULL
) WITHOUT ROWID;
INSERT INTO memory_areas(wave_id,work_id)
WITH RECURSIVE handoff(wave_id,owner_wave,work_id) AS (
    SELECT w.id,w.id,CASE WHEN w.retired_at IS NULL THEN s.work_id
                          WHEN w.parent_wave_id IS NULL THEN r.id END
    FROM waves w JOIN wave_survivors s ON s.wave_id=w.id
    JOIN repository_plans r ON r.repo=w.repo AND r.selected=1
    UNION ALL
    SELECT h.wave_id,p.id,CASE WHEN p.retired_at IS NULL THEN s.work_id
                              WHEN p.parent_wave_id IS NULL THEN r.id END
    FROM handoff h JOIN waves w ON w.id=h.owner_wave JOIN waves p ON p.id=w.parent_wave_id
    JOIN wave_survivors s ON s.wave_id=p.id
    JOIN repository_plans r ON r.repo=p.repo AND r.selected=1
    WHERE h.work_id IS NULL
)
SELECT wave_id,work_id FROM handoff WHERE work_id IS NOT NULL;

CREATE TABLE work_memories_by_id (
    id TEXT PRIMARY KEY,
    repo TEXT NOT NULL,
    owner_kind TEXT CHECK(owner_kind IN ('repository','wave','project','task')),
    owner_id TEXT,
    body TEXT NOT NULL CHECK(length(trim(body))>0),
    source TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    retired_at INTEGER,
    work_id TEXT REFERENCES works(id),
    CHECK ((owner_kind='repository')=(owner_id IS NULL)),
    CHECK (owner_kind IS NOT NULL OR work_id IS NOT NULL)
);
INSERT INTO work_memories_by_id(id,repo,owner_kind,owner_id,body,source,created_at,updated_at,retired_at,work_id)
SELECT m.id,m.repo,m.owner_kind,m.owner_id,m.body,m.source,m.created_at,m.updated_at,m.retired_at,
CASE m.owner_kind
    WHEN 'repository' THEN r.id
    WHEN 'task' THEN COALESCE(t.id,r.id)
    ELSE COALESCE(a.work_id,r.id) END
FROM work_memories m LEFT JOIN repository_plans r ON r.repo=m.repo AND r.selected=1
LEFT JOIN works t ON m.owner_kind='task' AND t.id=m.owner_id AND t.repo_id=r.id
LEFT JOIN projects p ON m.owner_kind='project' AND p.id=m.owner_id
LEFT JOIN memory_areas a ON a.wave_id=CASE m.owner_kind WHEN 'project' THEN p.wave_id WHEN 'wave' THEN m.owner_id END
    AND EXISTS(SELECT 1 FROM works w WHERE w.id=a.work_id AND w.repo_id=r.id);
DROP TABLE work_memories;
ALTER TABLE work_memories_by_id RENAME TO work_memories;
CREATE INDEX work_memories_work ON work_memories(work_id,retired_at);
CREATE INDEX work_memories_repo_id ON work_memories(repo,id);

CREATE TRIGGER store_revision_work_memories_insert AFTER INSERT ON work_memories
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_memories_update AFTER UPDATE ON work_memories
WHEN NEW.id IS NOT OLD.id OR NEW.repo IS NOT OLD.repo OR NEW.work_id IS NOT OLD.work_id OR
    NEW.owner_kind IS NOT OLD.owner_kind OR NEW.owner_id IS NOT OLD.owner_id OR
    NEW.body IS NOT OLD.body OR NEW.source IS NOT OLD.source OR
    NEW.created_at IS NOT OLD.created_at OR NEW.updated_at IS NOT OLD.updated_at OR
    NEW.retired_at IS NOT OLD.retired_at
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_memories_delete AFTER DELETE ON work_memories
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TRIGGER store_revision_works_insert AFTER INSERT ON works
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_works_update AFTER UPDATE ON works
WHEN NEW.id IS NOT OLD.id OR NEW.repo_id IS NOT OLD.repo_id OR NEW.parent_id IS NOT OLD.parent_id OR
    NEW.short_name IS NOT OLD.short_name OR NEW.title IS NOT OLD.title OR NEW.description IS NOT OLD.description OR
    NEW.rank IS NOT OLD.rank OR NEW.branch IS NOT OLD.branch OR NEW.status IS NOT OLD.status OR
    NEW.ended_at IS NOT OLD.ended_at OR NEW.end_reason IS NOT OLD.end_reason OR
    NEW.superseded_by_id IS NOT OLD.superseded_by_id OR NEW.deleted_at IS NOT OLD.deleted_at OR
    NEW.promoted_at IS NOT OLD.promoted_at OR NEW.assignee IS NOT OLD.assignee OR NEW.due_date IS NOT OLD.due_date OR
    NEW.pull_request IS NOT OLD.pull_request OR NEW.planning_revision IS NOT OLD.planning_revision OR
    NEW.created_at IS NOT OLD.created_at OR NEW.updated_at IS NOT OLD.updated_at OR
    (NEW.synced_at IS NULL) IS NOT (OLD.synced_at IS NULL)
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_works_delete AFTER DELETE ON works
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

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

DROP TABLE memory_areas;


-- Tracker actions retain their place in the queue and their original payloads.
CREATE TABLE tracker_actions_by_work (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    wave_id TEXT REFERENCES waves(id) ON DELETE RESTRICT,
    project_id TEXT REFERENCES projects(id) ON DELETE RESTRICT,
    task_id TEXT REFERENCES tasks(id) ON DELETE RESTRICT,
    subject TEXT,
    kind TEXT NOT NULL CHECK(kind IN ('create','field','order','state','comment','delete','link')),
    value_json TEXT NOT NULL CHECK(json_valid(value_json)),
    base_json TEXT CHECK(base_json IS NULL OR json_valid(base_json)),
    conflict_json TEXT CHECK(conflict_json IS NULL OR json_valid(conflict_json)),
    phase TEXT NOT NULL CHECK(phase IN ('queued','sent','confirmed','conflicted','retired')),
    tracker TEXT NOT NULL CHECK(tracker IN ('linear','asana')),
    remote_id TEXT,
    confirmed_revision TEXT,
    error TEXT,
    sent_at INTEGER,
    looked_at INTEGER,
    retired_at INTEGER,
    work_id TEXT REFERENCES works(id) ON DELETE RESTRICT,
    CHECK((wave_id IS NOT NULL)+(project_id IS NOT NULL)+(task_id IS NOT NULL)<=1),
    CHECK(work_id IS NOT NULL OR wave_id IS NOT NULL OR project_id IS NOT NULL OR task_id IS NOT NULL)
);
WITH actions AS (
    SELECT a.*,COALESCE(a.task_id,s.work_id) AS work_id,
        a.phase IN ('queued','sent','conflicted') AND a.project_id IS NOT NULL AND
        (h.project_id IS NULL OR (s.wave_id<>s.work_id AND (l.id IS NULL OR l.unlinked_at IS NOT NULL))) AS displaced
    FROM tracker_actions a LEFT JOIN projects p ON p.id=a.project_id
    LEFT JOIN held_projects h ON h.project_id=p.id
    LEFT JOIN wave_survivors s ON s.wave_id=COALESCE(a.wave_id,p.wave_id)
    LEFT JOIN work_links l ON l.id='link_' || p.id
)
INSERT INTO tracker_actions_by_work(seq,id,wave_id,project_id,task_id,subject,kind,value_json,base_json,
    conflict_json,phase,tracker,remote_id,confirmed_revision,error,sent_at,looked_at,retired_at,work_id)
SELECT seq,id,wave_id,project_id,task_id,subject,kind,value_json,base_json,conflict_json,
    CASE WHEN displaced THEN 'retired' ELSE phase END,
    tracker,remote_id,confirmed_revision,
    CASE WHEN displaced THEN 'the original Project link did not survive the Work upgrade' ELSE error END,
    sent_at,looked_at,CASE WHEN displaced THEN unixepoch() ELSE retired_at END,work_id
FROM actions;

INSERT INTO sqlite_sequence(name,seq)
SELECT 'tracker_actions_by_work',seq FROM sqlite_sequence
WHERE name='tracker_actions' AND NOT EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='tracker_actions_by_work');
UPDATE sqlite_sequence SET seq=MAX(seq,(SELECT seq FROM sqlite_sequence WHERE name='tracker_actions'))
WHERE name='tracker_actions_by_work' AND EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='tracker_actions');
DROP TABLE tracker_actions;
ALTER TABLE tracker_actions_by_work RENAME TO tracker_actions;
CREATE INDEX tracker_actions_work ON tracker_actions(work_id,subject,seq);
CREATE INDEX tracker_actions_project ON tracker_actions(project_id,subject,seq) WHERE project_id IS NOT NULL;
CREATE INDEX tracker_actions_recent_retirements ON tracker_actions(retired_at)
    WHERE phase='retired' AND retired_at IS NOT NULL;
CREATE INDEX tracker_actions_task ON tracker_actions(task_id,subject,seq) WHERE task_id IS NOT NULL;
CREATE INDEX tracker_actions_unconfirmed ON tracker_actions(phase,seq)
    WHERE phase IN ('queued','sent');
CREATE INDEX tracker_actions_wave ON tracker_actions(wave_id,subject,seq) WHERE wave_id IS NOT NULL;
CREATE TRIGGER canonical_tracker_actions_insert BEFORE INSERT ON tracker_actions
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: tracker_actions') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'proj_' AS domain,NEW.project_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.wave_id AS original
UNION ALL
SELECT CASE WHEN path='$.value' AND json_extract(doc,'$.field') IN ('wave_parent','project_wave','project_linear_id','task_linear_id','task_assignee','task_team') THEN 'uuid' WHEN path='$.value' AND json_extract(doc,'$.field') IN ('wave_project','task_project') THEN 'proj_' WHEN path='$.value' AND json_extract(doc,'$.field') IN ('comment_task') THEN 'task_' WHEN path='$.value' AND json_extract(doc,'$.field') IN ('task_identifier') THEN 'label' WHEN parent='$.value' AND typeof(key)='integer' AND json_extract(doc,'$.field') IN ('project_initiatives','project_teams') THEN 'uuid' WHEN path='$.value.machine_id' AND json_extract(doc,'$.field') IN ('wave_delegation','project_delegation','task_delegation','task_admission_authority') THEN 'home_' WHEN path='$.value.repository_id' AND json_extract(doc,'$.field')='task_admission_authority' THEN 'repo_' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.value_json AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.value_json) THEN NEW.value_json END) WHERE type='text')
UNION ALL
SELECT CASE WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('wave_parent','project_wave','project_linear_id','task_linear_id','task_assignee','task_team') THEN 'uuid' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('wave_project','task_project') THEN 'proj_' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('comment_task') THEN 'task_' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('task_identifier') THEN 'label' WHEN parent='$.value.value' AND typeof(key)='integer' AND json_extract(doc,'$.value.field') IN ('project_initiatives','project_teams') THEN 'uuid' WHEN path='$.value.value.machine_id' AND json_extract(doc,'$.value.field') IN ('wave_delegation','project_delegation','task_delegation','task_admission_authority') THEN 'home_' WHEN path='$.value.value.repository_id' AND json_extract(doc,'$.value.field')='task_admission_authority' THEN 'repo_' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.base_json AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.base_json) THEN NEW.base_json END) WHERE type='text')
UNION ALL
SELECT CASE WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('wave_parent','project_wave','project_linear_id','task_linear_id','task_assignee','task_team') THEN 'uuid' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('wave_project','task_project') THEN 'proj_' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('comment_task') THEN 'task_' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('task_identifier') THEN 'label' WHEN parent='$.value.value' AND typeof(key)='integer' AND json_extract(doc,'$.value.field') IN ('project_initiatives','project_teams') THEN 'uuid' WHEN path='$.value.value.machine_id' AND json_extract(doc,'$.value.field') IN ('wave_delegation','project_delegation','task_delegation','task_admission_authority') THEN 'home_' WHEN path='$.value.value.repository_id' AND json_extract(doc,'$.value.field')='task_admission_authority' THEN 'repo_' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.conflict_json AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.conflict_json) THEN NEW.conflict_json END) WHERE type='text')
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
CREATE TRIGGER canonical_tracker_actions_update BEFORE UPDATE OF id,wave_id,project_id,task_id,value_json,base_json,conflict_json ON tracker_actions
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: tracker_actions') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'proj_' AS domain,NEW.project_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.wave_id AS original
UNION ALL
SELECT CASE WHEN path='$.value' AND json_extract(doc,'$.field') IN ('wave_parent','project_wave','project_linear_id','task_linear_id','task_assignee','task_team') THEN 'uuid' WHEN path='$.value' AND json_extract(doc,'$.field') IN ('wave_project','task_project') THEN 'proj_' WHEN path='$.value' AND json_extract(doc,'$.field') IN ('comment_task') THEN 'task_' WHEN path='$.value' AND json_extract(doc,'$.field') IN ('task_identifier') THEN 'label' WHEN parent='$.value' AND typeof(key)='integer' AND json_extract(doc,'$.field') IN ('project_initiatives','project_teams') THEN 'uuid' WHEN path='$.value.machine_id' AND json_extract(doc,'$.field') IN ('wave_delegation','project_delegation','task_delegation','task_admission_authority') THEN 'home_' WHEN path='$.value.repository_id' AND json_extract(doc,'$.field')='task_admission_authority' THEN 'repo_' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.value_json AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.value_json) THEN NEW.value_json END) WHERE type='text')
UNION ALL
SELECT CASE WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('wave_parent','project_wave','project_linear_id','task_linear_id','task_assignee','task_team') THEN 'uuid' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('wave_project','task_project') THEN 'proj_' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('comment_task') THEN 'task_' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('task_identifier') THEN 'label' WHEN parent='$.value.value' AND typeof(key)='integer' AND json_extract(doc,'$.value.field') IN ('project_initiatives','project_teams') THEN 'uuid' WHEN path='$.value.value.machine_id' AND json_extract(doc,'$.value.field') IN ('wave_delegation','project_delegation','task_delegation','task_admission_authority') THEN 'home_' WHEN path='$.value.value.repository_id' AND json_extract(doc,'$.value.field')='task_admission_authority' THEN 'repo_' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.base_json AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.base_json) THEN NEW.base_json END) WHERE type='text')
UNION ALL
SELECT CASE WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('wave_parent','project_wave','project_linear_id','task_linear_id','task_assignee','task_team') THEN 'uuid' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('wave_project','task_project') THEN 'proj_' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('comment_task') THEN 'task_' WHEN path='$.value.value' AND json_extract(doc,'$.value.field') IN ('task_identifier') THEN 'label' WHEN parent='$.value.value' AND typeof(key)='integer' AND json_extract(doc,'$.value.field') IN ('project_initiatives','project_teams') THEN 'uuid' WHEN path='$.value.value.machine_id' AND json_extract(doc,'$.value.field') IN ('wave_delegation','project_delegation','task_delegation','task_admission_authority') THEN 'home_' WHEN path='$.value.value.repository_id' AND json_extract(doc,'$.value.field')='task_admission_authority' THEN 'repo_' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.conflict_json AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.conflict_json) THEN NEW.conflict_json END) WHERE type='text')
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
CREATE TRIGGER store_revision_tracker_actions_delete AFTER DELETE ON tracker_actions
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_tracker_actions_insert AFTER INSERT ON tracker_actions
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_tracker_actions_update AFTER UPDATE ON tracker_actions
WHEN NEW.seq IS NOT OLD.seq OR NEW.id IS NOT OLD.id OR NEW.work_id IS NOT OLD.work_id OR
    NEW.wave_id IS NOT OLD.wave_id OR NEW.project_id IS NOT OLD.project_id OR
    NEW.task_id IS NOT OLD.task_id OR NEW.subject IS NOT OLD.subject OR
    NEW.kind IS NOT OLD.kind OR NEW.value_json IS NOT OLD.value_json OR
    NEW.base_json IS NOT OLD.base_json OR NEW.retired_at IS NOT OLD.retired_at OR
    NEW.conflict_json IS NOT OLD.conflict_json OR
    NEW.phase IS NOT OLD.phase OR NEW.tracker IS NOT OLD.tracker OR
    NEW.remote_id IS NOT OLD.remote_id OR
    NEW.confirmed_revision IS NOT OLD.confirmed_revision OR
    NEW.error IS NOT OLD.error OR NEW.sent_at IS NOT OLD.sent_at OR
    (NEW.looked_at IS NULL) IS NOT (OLD.looked_at IS NULL)
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- Keep the Machine records and running Graphs at their original IDs.
PRAGMA legacy_alter_table = ON;

CREATE TABLE task_checkouts_by_work (
    task_id TEXT PRIMARY KEY REFERENCES works(id) ON DELETE CASCADE,
    worktree TEXT NOT NULL CHECK (worktree != ''),
    branch TEXT NOT NULL DEFAULT '',
    base_commit TEXT NOT NULL DEFAULT '',
    parent_pr_id TEXT REFERENCES task_prs(id),
    workspace_slug TEXT NOT NULL DEFAULT ''
);
INSERT INTO task_checkouts_by_work(task_id,worktree,branch,base_commit,parent_pr_id,workspace_slug)
SELECT task_id,worktree,branch,base_commit,parent_pr_id,workspace_slug FROM task_checkouts;
DROP TABLE task_checkouts;
ALTER TABLE task_checkouts_by_work RENAME TO task_checkouts;
CREATE INDEX task_checkouts_branch ON task_checkouts(branch);
CREATE INDEX task_checkouts_parent_pr ON task_checkouts(parent_pr_id)
    WHERE parent_pr_id IS NOT NULL;
CREATE INDEX task_checkouts_root ON task_checkouts(rtrim(worktree,'/'));
CREATE UNIQUE INDEX task_checkouts_worktree ON task_checkouts(worktree);
CREATE TRIGGER cancel_task_retirement_checkout_delete AFTER DELETE ON task_checkouts
BEGIN DELETE FROM task_retirements WHERE task_id=OLD.task_id; END;
CREATE TRIGGER cancel_task_retirement_checkout_update
AFTER UPDATE OF worktree,branch ON task_checkouts
WHEN NEW.worktree IS NOT OLD.worktree OR NEW.branch IS NOT OLD.branch
BEGIN DELETE FROM task_retirements WHERE task_id=NEW.task_id; END;
CREATE TRIGGER store_revision_task_checkouts_delete AFTER DELETE ON task_checkouts
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates'); END;
CREATE TRIGGER store_revision_task_checkouts_insert AFTER INSERT ON task_checkouts
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates'); END;
CREATE TRIGGER store_revision_task_checkouts_update AFTER UPDATE ON task_checkouts
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates'); END;
CREATE TRIGGER task_checkout_to_pr_insert AFTER INSERT ON task_checkouts
BEGIN
 UPDATE task_prs SET branch=NEW.branch, base_commit=NEW.base_commit,
 parent_pr_id=NEW.parent_pr_id WHERE task_id=NEW.task_id AND historical=0
 AND merge_commit IS NULL AND abandoned_at IS NULL;
END;
CREATE TRIGGER task_checkout_to_pr_update AFTER UPDATE OF branch,base_commit,parent_pr_id ON task_checkouts
BEGIN
 UPDATE task_prs SET branch=NEW.branch, base_commit=NEW.base_commit,
 parent_pr_id=NEW.parent_pr_id WHERE task_id=NEW.task_id AND historical=0
 AND merge_commit IS NULL AND abandoned_at IS NULL;
END;

CREATE TABLE graph_processes_by_work (
    lf_process_id TEXT PRIMARY KEY,
    graph TEXT NOT NULL,
    compiled TEXT NOT NULL CHECK (json_valid(compiled)),
    task_id TEXT REFERENCES works(id),
    started_at INTEGER,
    ended_at INTEGER,
    pid INTEGER,
    os_started_at INTEGER,
    exit_code INTEGER,
    error TEXT,
    repo TEXT,
    cwd TEXT,
    held_terminal_id TEXT,
    caller_session_id TEXT
) STRICT;
INSERT INTO graph_processes_by_work(lf_process_id,graph,compiled,task_id,started_at,ended_at,pid,os_started_at,exit_code,error,repo,cwd,held_terminal_id,caller_session_id)
SELECT lf_process_id,graph,compiled,task_id,started_at,ended_at,pid,os_started_at,exit_code,error,repo,cwd,held_terminal_id,caller_session_id FROM graph_processes;
DROP TABLE graph_processes;
ALTER TABLE graph_processes_by_work RENAME TO graph_processes;
CREATE INDEX graph_processes_task ON graph_processes(task_id) WHERE task_id IS NOT NULL;
CREATE INDEX graph_processes_unended ON graph_processes(held_terminal_id) WHERE ended_at IS NULL;
CREATE TRIGGER graph_processes_launch_is_immutable BEFORE UPDATE ON graph_processes
WHEN NEW.lf_process_id IS NOT OLD.lf_process_id OR NEW.graph IS NOT OLD.graph
    OR NEW.compiled IS NOT OLD.compiled OR NEW.task_id IS NOT OLD.task_id
    OR NEW.caller_session_id IS NOT OLD.caller_session_id
BEGIN
    SELECT RAISE(ABORT,'A Graph record is append-only');
END;
CREATE TRIGGER graph_run_start_from_process AFTER INSERT ON graph_processes
WHEN NEW.started_at IS NULL
BEGIN
    UPDATE graph_processes SET (started_at,ended_at,pid,os_started_at,exit_code,error,repo,cwd,held_terminal_id)=(
        SELECT started_at,completed_at,CASE WHEN completed_at IS NULL THEN pid END,
            CASE WHEN completed_at IS NULL THEN os_started_at END,exit_code,error,repo,cwd,held_terminal_id
        FROM processes WHERE id=NEW.lf_process_id)
    WHERE lf_process_id=NEW.lf_process_id;
END;
CREATE TRIGGER store_revision_graph_processes_delete AFTER DELETE ON graph_processes
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'graphs';
END;
CREATE TRIGGER store_revision_graph_processes_insert AFTER INSERT ON graph_processes
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'graphs';
END;
CREATE TRIGGER store_revision_graph_processes_update AFTER UPDATE ON graph_processes
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'graphs';
END;
CREATE TRIGGER task_update_graph_processes_delete AFTER DELETE ON graph_processes
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER task_update_graph_processes_insert AFTER INSERT ON graph_processes
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER task_update_graph_processes_update AFTER UPDATE ON graph_processes
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

CREATE TABLE task_graphs_by_work (
    task_id TEXT PRIMARY KEY REFERENCES works(id) ON DELETE CASCADE,
    graph TEXT NOT NULL CHECK (json_valid(graph)),
    step TEXT NOT NULL,
    run_start TEXT CHECK (run_start IS NULL OR json_valid(run_start)),
    lf_process_id TEXT,
    updated_at INTEGER NOT NULL, run_pid INTEGER, run_os_started_at INTEGER, restarts INTEGER NOT NULL DEFAULT 0, restarted_at INTEGER, run_died_at INTEGER,
    CHECK ((run_start IS NULL) = (lf_process_id IS NULL))
) STRICT;
INSERT INTO task_graphs_by_work(task_id,graph,step,run_start,lf_process_id,updated_at,run_pid,run_os_started_at,restarts,restarted_at,run_died_at)
SELECT task_id,graph,step,run_start,lf_process_id,updated_at,run_pid,run_os_started_at,restarts,restarted_at,run_died_at FROM task_graphs;
DROP TABLE task_graphs;
ALTER TABLE task_graphs_by_work RENAME TO task_graphs;
CREATE INDEX task_graphs_process ON task_graphs(lf_process_id)
    WHERE lf_process_id IS NOT NULL;
CREATE TRIGGER store_revision_task_graphs_delete AFTER DELETE ON task_graphs
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_task_graphs_insert AFTER INSERT ON task_graphs
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_task_graphs_update AFTER UPDATE ON task_graphs
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER task_carrier_start_from_process AFTER UPDATE OF lf_process_id ON task_graphs
WHEN NEW.lf_process_id IS NOT NULL AND NEW.lf_process_id IS NOT OLD.lf_process_id
    AND NEW.run_pid IS NULL
BEGIN
    UPDATE task_graphs SET (run_pid,run_os_started_at)=(
        SELECT pid,os_started_at FROM processes WHERE id=NEW.lf_process_id AND completed_at IS NULL)
    WHERE task_id=NEW.task_id;
END;
CREATE TRIGGER task_graph_is_fixed BEFORE UPDATE OF graph ON task_graphs BEGIN
    SELECT RAISE(ABORT,'A Task Graph is fixed when taken up; take up another to replace it');
END;
CREATE TRIGGER task_update_task_graphs_delete AFTER DELETE ON task_graphs
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER task_update_task_graphs_insert AFTER INSERT ON task_graphs
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER task_update_task_graphs_update AFTER UPDATE ON task_graphs
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

CREATE TABLE task_primary_sessions_by_work (
    task_id TEXT PRIMARY KEY REFERENCES works(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL UNIQUE REFERENCES agent_sessions(id) ON DELETE CASCADE
);
INSERT INTO task_primary_sessions_by_work(task_id,session_id)
SELECT task_id,session_id FROM task_primary_sessions;
DROP TABLE task_primary_sessions;
ALTER TABLE task_primary_sessions_by_work RENAME TO task_primary_sessions;
CREATE TRIGGER store_revision_task_primary_sessions_delete AFTER DELETE ON task_primary_sessions
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_primary_sessions_insert AFTER INSERT ON task_primary_sessions
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_primary_sessions_update AFTER UPDATE ON task_primary_sessions
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TABLE task_auto_by_work (
    task_id TEXT PRIMARY KEY REFERENCES works(id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (state IN ('on','off')),
    set_at INTEGER NOT NULL,
    set_by TEXT NOT NULL CHECK (json_valid(set_by))
) STRICT;
INSERT INTO task_auto_by_work(task_id,state,set_at,set_by)
SELECT task_id,state,set_at,set_by FROM task_auto;
DROP TABLE task_auto;
ALTER TABLE task_auto_by_work RENAME TO task_auto;
CREATE TRIGGER store_revision_task_auto_delete AFTER DELETE ON task_auto
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_auto_insert AFTER INSERT ON task_auto
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_auto_update AFTER UPDATE ON task_auto
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TABLE task_pauses_by_work (
    task_id TEXT PRIMARY KEY REFERENCES works(id) ON DELETE CASCADE,
    paused_at INTEGER NOT NULL,
    paused_by TEXT NOT NULL CHECK (json_valid(paused_by)),
    stopping_sessions TEXT CHECK (stopping_sessions IS NULL OR json_valid(stopping_sessions))
) STRICT;
INSERT INTO task_pauses_by_work(task_id,paused_at,paused_by,stopping_sessions)
SELECT task_id,paused_at,paused_by,stopping_sessions FROM task_pauses;
DROP TABLE task_pauses;
ALTER TABLE task_pauses_by_work RENAME TO task_pauses;
CREATE TRIGGER store_revision_task_pauses_delete AFTER DELETE ON task_pauses
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_pauses_insert AFTER INSERT ON task_pauses
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_pauses_update AFTER UPDATE ON task_pauses
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TABLE task_completion_requests_by_work (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    request INTEGER NOT NULL,
    error TEXT
) WITHOUT ROWID;
INSERT INTO task_completion_requests_by_work(task_id,request,error)
SELECT task_id,request,error FROM task_completion_requests;
DROP TABLE task_completion_requests;
ALTER TABLE task_completion_requests_by_work RENAME TO task_completion_requests;
CREATE TRIGGER store_revision_task_completion_requests_insert AFTER INSERT ON task_completion_requests
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_completion_requests_update AFTER UPDATE ON task_completion_requests
WHEN NEW.task_id IS NOT OLD.task_id OR NEW.request IS NOT OLD.request OR NEW.error IS NOT OLD.error
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_completion_requests_delete AFTER DELETE ON task_completion_requests
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TABLE task_moves_by_work (
    id INTEGER PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    from_machine_id TEXT NOT NULL,
    to_machine_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('checked', 'leaving', 'sent', 'arrived')),
    -- When the move was checked or began; when it arrived, once arrived.
    at INTEGER NOT NULL,
    -- The ownership entry claiming the Task for the target, until it arrives.
    claim_id TEXT,
    -- The Graph the move stopped, while leaving.
    stopped TEXT CHECK (stopped IS NULL OR json_valid(stopped)),
    -- The move as sent, while it has not arrived.
    payload TEXT CHECK (payload IS NULL OR json_valid(payload)),
    CHECK ((state IN ('leaving', 'sent')) = (claim_id IS NOT NULL)),
    CHECK (state = 'leaving' OR stopped IS NULL),
    CHECK ((state = 'sent') = (payload IS NOT NULL))
);
INSERT INTO task_moves_by_work(id,task_id,from_machine_id,to_machine_id,state,at,claim_id,stopped,payload)
SELECT id,task_id,from_machine_id,to_machine_id,state,at,claim_id,stopped,payload FROM task_moves;
DROP TABLE task_moves;
ALTER TABLE task_moves_by_work RENAME TO task_moves;
CREATE INDEX task_moves_task ON task_moves(task_id, id);
CREATE TRIGGER store_revision_task_moves_delete AFTER DELETE ON task_moves
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_moves_insert AFTER INSERT ON task_moves
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_moves_update AFTER UPDATE ON task_moves
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TABLE task_retirements_by_work (
    task_id TEXT PRIMARY KEY REFERENCES works(id),
    completion TEXT NOT NULL,
    checkout TEXT NOT NULL,
    branch TEXT NOT NULL,
    due_at INTEGER,
    phase TEXT NOT NULL CHECK(phase IN ('waiting','closing','retired')),
    reason TEXT,
    retry_at INTEGER,
    failures INTEGER NOT NULL DEFAULT 0
);
INSERT INTO task_retirements_by_work(task_id,completion,checkout,branch,due_at,phase,reason,retry_at,failures)
SELECT task_id,completion,checkout,branch,due_at,phase,reason,retry_at,failures FROM task_retirements;
DROP TABLE task_retirements;
ALTER TABLE task_retirements_by_work RENAME TO task_retirements;
CREATE INDEX task_retirements_unfinished ON task_retirements(task_id)
    WHERE phase!='retired';
CREATE TRIGGER store_revision_task_retirements_delete AFTER DELETE ON task_retirements BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='processes';
END;
CREATE TRIGGER store_revision_task_retirements_insert AFTER INSERT ON task_retirements BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='processes';
END;
CREATE TRIGGER store_revision_task_retirements_update AFTER UPDATE ON task_retirements BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='processes';
END;

CREATE TABLE task_prs_by_work (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL CHECK (sequence >= 1),
    slug TEXT NOT NULL,
    branch TEXT NOT NULL,
    base_commit TEXT NOT NULL,
    publication_requested_at INTEGER,
    after_merge TEXT CHECK (after_merge IN ('continue_task', 'complete_task')),
    next_slug TEXT,
    github_number INTEGER CHECK (github_number > 0),
    github_url TEXT,
    merge_commit TEXT,
    abandoned_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    github_head_sha TEXT,
    ci_observation TEXT,
    parent_pr_id TEXT REFERENCES "task_prs"(id),
    github_observation TEXT,
    linear_attachment_id TEXT,
    linear_comment_id TEXT,
    linear_link_error TEXT,
    merge_mode TEXT CHECK (merge_mode IN ('user', 'auto')),
    merge_requested_at INTEGER,
    merge_head_sha TEXT CHECK (merge_head_sha IS NULL OR length(trim(merge_head_sha)) > 0),
    merged_at INTEGER,
    merge_tracking_complete INTEGER NOT NULL DEFAULT 0 CHECK(merge_tracking_complete IN (0,1)),
    repair_tracking_complete INTEGER NOT NULL DEFAULT 0 CHECK(repair_tracking_complete IN (0,1)),
    pr_title TEXT, pr_body TEXT, pr_copy_head_sha TEXT, historical INTEGER NOT NULL DEFAULT 0 CHECK(historical IN (0,1)),
    UNIQUE (task_id, sequence),
    CHECK ((github_number IS NULL) = (github_url IS NULL)),
    CHECK (github_number IS NULL OR publication_requested_at IS NOT NULL),
    CHECK (after_merge != 'complete_task' OR next_slug IS NULL),
    CHECK (merge_commit IS NULL OR github_number IS NOT NULL),
    CHECK (merge_commit IS NULL OR abandoned_at IS NULL),
    CHECK ((merge_mode IS NULL) = (merge_requested_at IS NULL)),
    CHECK ((merge_mode IS NULL) = (merge_head_sha IS NULL)),
    CHECK (merge_mode IS NULL OR github_number IS NOT NULL),
    CHECK (merge_mode IS NULL OR merge_head_sha = github_head_sha)
);
INSERT INTO task_prs_by_work(id,task_id,sequence,slug,branch,base_commit,publication_requested_at,after_merge,next_slug,github_number,github_url,merge_commit,abandoned_at,created_at,updated_at,github_head_sha,ci_observation,parent_pr_id,github_observation,linear_attachment_id,linear_comment_id,linear_link_error,merge_mode,merge_requested_at,merge_head_sha,merged_at,merge_tracking_complete,repair_tracking_complete,pr_title,pr_body,pr_copy_head_sha,historical)
SELECT id,task_id,sequence,slug,branch,base_commit,publication_requested_at,after_merge,next_slug,github_number,github_url,merge_commit,abandoned_at,created_at,updated_at,github_head_sha,ci_observation,parent_pr_id,github_observation,linear_attachment_id,linear_comment_id,linear_link_error,merge_mode,merge_requested_at,merge_head_sha,merged_at,merge_tracking_complete,repair_tracking_complete,pr_title,pr_body,pr_copy_head_sha,historical FROM task_prs;
DROP TABLE task_prs;
ALTER TABLE task_prs_by_work RENAME TO task_prs;
CREATE UNIQUE INDEX idx_task_prs_current ON task_prs(task_id) WHERE historical=0;
CREATE UNIQUE INDEX idx_task_prs_current_branch ON task_prs(branch) WHERE historical=0;
CREATE INDEX task_prs_branch ON task_prs(branch);
CREATE TRIGGER canonical_task_prs_insert BEFORE INSERT ON task_prs
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: task_prs') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.linear_attachment_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.linear_comment_id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'pr_' AS domain,NEW.id AS original
UNION ALL
SELECT 'pr_' AS domain,NEW.parent_pr_id AS original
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
CREATE TRIGGER canonical_task_prs_update BEFORE UPDATE OF linear_attachment_id,linear_comment_id,task_id,id,parent_pr_id ON task_prs
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: task_prs') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.linear_attachment_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.linear_comment_id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'pr_' AS domain,NEW.id AS original
UNION ALL
SELECT 'pr_' AS domain,NEW.parent_pr_id AS original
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
CREATE TRIGGER store_revision_task_prs_delete AFTER DELETE ON task_prs
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_task_prs_insert AFTER INSERT ON task_prs
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_task_prs_update AFTER UPDATE ON task_prs
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER task_pr_history_immutable BEFORE UPDATE ON task_prs WHEN OLD.historical=1
BEGIN SELECT RAISE(ABORT, 'historical Task PRs are read-only'); END;
CREATE TRIGGER task_pr_history_no_delete BEFORE DELETE ON task_prs WHEN OLD.historical=1
BEGIN SELECT RAISE(ABORT, 'historical Task PRs are read-only'); END;
CREATE TRIGGER task_pr_history_no_insert BEFORE INSERT ON task_prs WHEN NEW.historical=1
BEGIN SELECT RAISE(ABORT, 'only migration can create historical Task PRs'); END;
CREATE TRIGGER task_pr_history_no_mark BEFORE UPDATE OF historical ON task_prs
WHEN NEW.historical<>OLD.historical AND NOT (
 OLD.historical=0 AND NEW.historical=1
 AND (OLD.merge_commit IS NOT NULL OR OLD.abandoned_at IS NOT NULL))
BEGIN SELECT RAISE(ABORT, 'only settled Task PRs can become history'); END;
CREATE TRIGGER task_pr_placement_insert BEFORE INSERT ON task_prs WHEN NEW.historical=0
AND NOT EXISTS(SELECT 1 FROM task_checkouts c WHERE c.task_id=NEW.task_id AND c.branch=NEW.branch
    AND c.base_commit=NEW.base_commit AND c.parent_pr_id IS NEW.parent_pr_id)
AND (EXISTS(SELECT 1 FROM task_checkouts c WHERE c.task_id=NEW.task_id)
    OR NEW.branch!='' OR NEW.base_commit!='' OR NEW.parent_pr_id IS NOT NULL)
BEGIN SELECT RAISE(ABORT, 'Task PR placement differs from Task'); END;
CREATE TRIGGER task_pr_placement_update BEFORE UPDATE OF branch,base_commit,parent_pr_id ON task_prs
WHEN NEW.historical=0
AND NOT EXISTS(SELECT 1 FROM task_checkouts c WHERE c.task_id=NEW.task_id AND c.branch=NEW.branch
    AND c.base_commit=NEW.base_commit AND c.parent_pr_id IS NEW.parent_pr_id)
AND (EXISTS(SELECT 1 FROM task_checkouts c WHERE c.task_id=NEW.task_id)
    OR NEW.branch!='' OR NEW.base_commit!='' OR NEW.parent_pr_id IS NOT NULL)
BEGIN SELECT RAISE(ABORT, 'Task PR placement differs from Task'); END;
CREATE TRIGGER task_prs_enable_performance_tracking
AFTER INSERT ON task_prs
BEGIN
    UPDATE task_prs
    SET merge_tracking_complete = 1,
        repair_tracking_complete = 1
    WHERE id = NEW.id;
END;
CREATE TRIGGER task_prs_preserve_merged_at
BEFORE UPDATE OF merged_at ON task_prs
WHEN OLD.merged_at IS NOT NULL
 AND NEW.merged_at IS NOT OLD.merged_at
BEGIN
    SELECT RAISE(ABORT, 'Task PR merge evidence is immutable');
END;
CREATE TRIGGER task_update_task_prs_merge AFTER UPDATE OF merge_commit ON task_prs
WHEN NEW.merge_commit IS NOT OLD.merge_commit
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

CREATE TABLE task_events_by_work (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    kind_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
INSERT INTO task_events_by_work(id,task_id,kind_json,created_at)
SELECT id,task_id,kind_json,created_at FROM task_events;
INSERT INTO sqlite_sequence(name,seq)
SELECT 'task_events_by_work',seq FROM sqlite_sequence WHERE name='task_events'
    AND NOT EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='task_events_by_work');
UPDATE sqlite_sequence SET seq=MAX(seq,(SELECT seq FROM sqlite_sequence WHERE name='task_events'))
WHERE name='task_events_by_work' AND EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='task_events');
DROP TABLE task_events;
ALTER TABLE task_events_by_work RENAME TO task_events;
CREATE INDEX idx_task_events_task ON task_events(task_id, id);
CREATE TRIGGER canonical_task_events_insert BEFORE INSERT ON task_events
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: task_events') FROM (
 WITH incoming AS (
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT CASE WHEN path='$.pr_id' THEN 'pr_' WHEN path='$.steer_id' THEN 'uuid' WHEN path='$.invocation_id' THEN 'uuid' WHEN path='$.relation_id' THEN 'uuid' WHEN path='$.source_issue_id' THEN 'uuid' WHEN path='$.target_issue_id' THEN 'uuid' WHEN parent='$.lf_process_ids' AND typeof(key)='integer' THEN 'uuid' WHEN parent='$.exec_ids' AND typeof(key)='integer' THEN 'uuid' WHEN path='$.intent.issue_id' THEN 'task_or_uuid' WHEN path='$.intent.project_id' THEN 'project_or_uuid' WHEN path='$.intent.relation_id' THEN 'uuid' WHEN path='$.intent.team_id' THEN 'uuid' WHEN path='$.intent.state_id' THEN 'uuid' WHEN path='$.intent.identifier' THEN 'label' WHEN path='$.link.issue_id' THEN 'task_or_uuid' WHEN path='$.link.project_id' THEN 'project_or_uuid' WHEN path='$.link.relation_id' THEN 'uuid' WHEN path='$.link.team_id' THEN 'uuid' WHEN path='$.link.state_id' THEN 'uuid' WHEN path='$.link.identifier' THEN 'label' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.kind_json AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.kind_json) THEN NEW.kind_json END) WHERE type='text')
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
CREATE TRIGGER store_revision_task_events_delete AFTER DELETE ON task_events
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_task_events_insert AFTER INSERT ON task_events
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_task_events_update AFTER UPDATE ON task_events
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;

CREATE TABLE task_comments_by_work (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES works(id) ON DELETE RESTRICT,
    body TEXT NOT NULL,
    author TEXT NOT NULL CHECK(json_valid(author)),
    created_at TEXT,
    provider_revision TEXT
);
INSERT INTO task_comments_by_work(id,task_id,body,author,created_at,provider_revision)
SELECT id,task_id,body,author,created_at,provider_revision FROM task_comments;
DROP TABLE task_comments;
ALTER TABLE task_comments_by_work RENAME TO task_comments;
CREATE INDEX idx_task_comments_task ON task_comments(task_id,created_at,id);
CREATE TRIGGER canonical_task_comments_insert BEFORE INSERT ON task_comments
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: task_comments') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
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
CREATE TRIGGER store_revision_task_comments_delete AFTER DELETE ON task_comments
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_comments_insert AFTER INSERT ON task_comments
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_comments_update AFTER UPDATE ON task_comments
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER task_update_task_comments_delete AFTER DELETE ON task_comments
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER task_update_task_comments_insert AFTER INSERT ON task_comments
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER task_update_task_comments_update AFTER UPDATE ON task_comments
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

CREATE TABLE pr_landings_by_work (
    id TEXT PRIMARY KEY,
    repo TEXT NOT NULL,
    pr_number INTEGER NOT NULL CHECK (pr_number > 0),
    worktree TEXT NOT NULL,
    branch TEXT NOT NULL,
    task_id TEXT REFERENCES works(id) ON DELETE RESTRICT,
    requested_head_sha TEXT NOT NULL,
    observed_head_sha TEXT NOT NULL,
    merge_commit TEXT,
    after_merge TEXT CHECK (after_merge IN ('continue_task', 'complete_task')),
    next_slug TEXT,
    state TEXT NOT NULL CHECK (state IN ('watching', 'repairing', 'merged', 'closed', 'blocked')),
    generation INTEGER NOT NULL CHECK (generation > 0),
    supervisor_placement TEXT CHECK (supervisor_placement IN ('local', 'home')),
    supervisor_machine_id TEXT REFERENCES "machines"(id) ON DELETE RESTRICT,
    supervisor_process_id INTEGER,
    supervisor_heartbeat_at INTEGER,
    blocked_reason TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL, retired_supervisor_json TEXT
    CHECK (retired_supervisor_json IS NULL OR json_valid(retired_supervisor_json)),
    CHECK ((supervisor_placement IS NULL) = (supervisor_process_id IS NULL)),
    CHECK ((supervisor_placement IS NULL) = (supervisor_heartbeat_at IS NULL)),
    CHECK (supervisor_placement = 'home' OR supervisor_machine_id IS NULL),
    CHECK (supervisor_placement != 'home' OR supervisor_machine_id IS NOT NULL),
    CHECK ((state = 'blocked') = (blocked_reason IS NOT NULL)),
    CHECK (state != 'merged' OR merge_commit IS NOT NULL),
    CHECK (after_merge != 'complete_task' OR next_slug IS NULL),
    CHECK (task_id IS NOT NULL OR (after_merge IS NULL AND next_slug IS NULL))
);
INSERT INTO pr_landings_by_work(id,repo,pr_number,worktree,branch,task_id,requested_head_sha,observed_head_sha,merge_commit,after_merge,next_slug,state,generation,supervisor_placement,supervisor_machine_id,supervisor_process_id,supervisor_heartbeat_at,blocked_reason,created_at,updated_at,retired_supervisor_json)
SELECT id,repo,pr_number,worktree,branch,task_id,requested_head_sha,observed_head_sha,merge_commit,after_merge,next_slug,state,generation,supervisor_placement,supervisor_machine_id,supervisor_process_id,supervisor_heartbeat_at,blocked_reason,created_at,updated_at,retired_supervisor_json FROM pr_landings;
DROP TABLE pr_landings;
ALTER TABLE pr_landings_by_work RENAME TO pr_landings;
CREATE UNIQUE INDEX idx_pr_landings_active
    ON pr_landings(repo, pr_number)
    WHERE state IN ('watching', 'repairing');
CREATE INDEX idx_pr_landings_supervisor
    ON pr_landings(state, supervisor_heartbeat_at);
CREATE TRIGGER canonical_pr_landings_insert BEFORE INSERT ON pr_landings
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: pr_landings') FROM (
 WITH incoming AS (
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'home_' AS domain,NEW.supervisor_machine_id AS original
UNION ALL
SELECT 'landing_' AS domain,NEW.id AS original
UNION ALL
SELECT CASE WHEN path='$.home_id' THEN 'home_' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.retired_supervisor_json AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.retired_supervisor_json) THEN NEW.retired_supervisor_json END) WHERE type='text')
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
CREATE TRIGGER canonical_pr_landings_update BEFORE UPDATE OF task_id,supervisor_machine_id,id,retired_supervisor_json ON pr_landings
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: pr_landings') FROM (
 WITH incoming AS (
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'home_' AS domain,NEW.supervisor_machine_id AS original
UNION ALL
SELECT 'landing_' AS domain,NEW.id AS original
UNION ALL
SELECT CASE WHEN path='$.home_id' THEN 'home_' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.retired_supervisor_json AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.retired_supervisor_json) THEN NEW.retired_supervisor_json END) WHERE type='text')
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
CREATE TRIGGER pr_landings_no_machine_insert
BEFORE INSERT ON pr_landings WHEN NEW.supervisor_placement='home'
BEGIN
    SELECT RAISE(ABORT, 'Remote machine landing supervision is retired');
END;
CREATE TRIGGER pr_landings_no_machine_update
BEFORE UPDATE OF supervisor_placement ON pr_landings WHEN NEW.supervisor_placement='home'
BEGIN
    SELECT RAISE(ABORT, 'Remote machine landing supervision is retired');
END;
CREATE TRIGGER store_revision_pr_landings_delete AFTER DELETE ON pr_landings
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_pr_landings_insert AFTER INSERT ON pr_landings
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_pr_landings_update AFTER UPDATE ON pr_landings
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;

CREATE TABLE ci_incidents_by_work (
    identity TEXT PRIMARY KEY,
    landing_id TEXT REFERENCES pr_landings(id) ON DELETE RESTRICT,
    task_id TEXT REFERENCES works(id) ON DELETE SET NULL,
    pr_id TEXT REFERENCES task_prs(id) ON DELETE SET NULL,
    repo TEXT NOT NULL,
    pr_number INTEGER NOT NULL CHECK (pr_number > 0),
    failed_head_sha TEXT NOT NULL,
    failure_set_json TEXT NOT NULL,
    provider_completed_at INTEGER,
    poll_observed_at INTEGER,
    webhook_received_at INTEGER,
    claimed_landing_generation INTEGER,
    responded_at INTEGER,
    green_at INTEGER,
    merged_at INTEGER,
    blocked_at INTEGER,
    blocked_reason TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    repaired_head_sha TEXT, "repair_lf_process_id" TEXT, repair_session_id TEXT REFERENCES agent_sessions(id), repair_retries INTEGER NOT NULL DEFAULT 0, repair_finished_at INTEGER, repair_error TEXT, repair_conclusion TEXT CHECK (repair_conclusion IN ('published','blocked')), repair_started_at INTEGER, repair_pid INTEGER, repair_os_started_at INTEGER,
    CHECK (poll_observed_at IS NOT NULL OR webhook_received_at IS NOT NULL),
    CHECK ((blocked_at IS NULL) = (blocked_reason IS NULL)),
    CHECK (landing_id IS NULL OR claimed_landing_generation IS NULL OR claimed_landing_generation > 0)
);
INSERT INTO ci_incidents_by_work(identity,landing_id,task_id,pr_id,repo,pr_number,failed_head_sha,failure_set_json,provider_completed_at,poll_observed_at,webhook_received_at,claimed_landing_generation,responded_at,green_at,merged_at,blocked_at,blocked_reason,created_at,updated_at,repaired_head_sha,repair_lf_process_id,repair_session_id,repair_retries,repair_finished_at,repair_error,repair_conclusion,repair_started_at,repair_pid,repair_os_started_at)
SELECT identity,landing_id,task_id,pr_id,repo,pr_number,failed_head_sha,failure_set_json,provider_completed_at,poll_observed_at,webhook_received_at,claimed_landing_generation,responded_at,green_at,merged_at,blocked_at,blocked_reason,created_at,updated_at,repaired_head_sha,repair_lf_process_id,repair_session_id,repair_retries,repair_finished_at,repair_error,repair_conclusion,repair_started_at,repair_pid,repair_os_started_at FROM ci_incidents;
DROP TABLE ci_incidents;
ALTER TABLE ci_incidents_by_work RENAME TO ci_incidents;
CREATE INDEX ci_incidents_repair_process ON ci_incidents(repair_lf_process_id)
    WHERE repair_lf_process_id IS NOT NULL;
CREATE INDEX idx_ci_incidents_landing ON ci_incidents(landing_id, created_at);
CREATE INDEX idx_ci_incidents_observed
    ON ci_incidents(poll_observed_at, webhook_received_at);
CREATE INDEX idx_ci_incidents_open ON ci_incidents(green_at, merged_at, updated_at);
CREATE INDEX idx_ci_incidents_pr ON ci_incidents(pr_id, created_at);
CREATE TRIGGER ci_repair_start_from_process AFTER UPDATE OF repair_lf_process_id ON ci_incidents
WHEN NEW.repair_lf_process_id IS NOT NULL AND NEW.repair_lf_process_id IS NOT OLD.repair_lf_process_id
    AND NEW.repair_started_at IS OLD.repair_started_at AND NEW.repair_pid IS OLD.repair_pid
BEGIN
    UPDATE ci_incidents SET (repair_started_at,repair_pid,repair_os_started_at)=(
        SELECT started_at,CASE WHEN completed_at IS NULL THEN pid END,
            CASE WHEN completed_at IS NULL THEN os_started_at END
        FROM processes WHERE id=NEW.repair_lf_process_id)
    WHERE identity=NEW.identity;
END;
CREATE TRIGGER store_revision_ci_incidents_delete AFTER DELETE ON ci_incidents
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_ci_incidents_insert AFTER INSERT ON ci_incidents
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_ci_incidents_update AFTER UPDATE ON ci_incidents
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;

CREATE TABLE desktop_shells_by_work (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES works(id),
    checkout TEXT NOT NULL,
    owner TEXT,
    created_at INTEGER NOT NULL,
    jobs_settled INTEGER NOT NULL DEFAULT 0,
    close_requested INTEGER NOT NULL DEFAULT 0
, terminal_id TEXT REFERENCES held_terminals(id), launcher_lf_process_id TEXT);
INSERT INTO desktop_shells_by_work(id,task_id,checkout,owner,created_at,jobs_settled,close_requested,terminal_id,launcher_lf_process_id)
SELECT id,task_id,checkout,owner,created_at,jobs_settled,close_requested,terminal_id,launcher_lf_process_id FROM desktop_shells;
DROP TABLE desktop_shells;
ALTER TABLE desktop_shells_by_work RENAME TO desktop_shells;
CREATE UNIQUE INDEX desktop_shells_owner ON desktop_shells(owner);
CREATE INDEX desktop_shells_task ON desktop_shells(task_id);
CREATE UNIQUE INDEX desktop_shells_terminal ON desktop_shells(terminal_id) WHERE terminal_id IS NOT NULL;
CREATE TRIGGER store_revision_desktop_shells_delete AFTER DELETE ON desktop_shells BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='processes';
END;
CREATE TRIGGER store_revision_desktop_shells_insert AFTER INSERT ON desktop_shells BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='processes';
END;
CREATE TRIGGER store_revision_desktop_shells_update AFTER UPDATE ON desktop_shells BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='processes';
END;

CREATE TABLE task_summaries_by_work (
    task_id TEXT PRIMARY KEY REFERENCES works(id) ON DELETE CASCADE,
    ended TEXT NOT NULL CHECK (ended IN ('done','abandoned')),
    ended_at INTEGER NOT NULL,
    -- The Graph the Task's last Graph process ran.
    graph TEXT,
    -- Times each loop decider sent its loop around again: {"<step>": n}.
    loop_passes TEXT NOT NULL CHECK (json_valid(loop_passes)),
    -- Auto-Ship log rows by kind: {"approved": n, "stopped": n, …}.
    ship_events TEXT NOT NULL CHECK (json_valid(ship_events)),
    -- From the first Graph process's start, else the Task's creation.
    wall_seconds INTEGER NOT NULL,
    -- First line the latest `reflect` step said last.
    reflect TEXT
, auto TEXT CHECK (auto IN ('on','off'))) STRICT;
INSERT INTO task_summaries_by_work(task_id,ended,ended_at,graph,loop_passes,ship_events,wall_seconds,reflect,auto)
SELECT task_id,ended,ended_at,graph,loop_passes,ship_events,wall_seconds,reflect,auto FROM task_summaries;
DROP TABLE task_summaries;
ALTER TABLE task_summaries_by_work RENAME TO task_summaries;
CREATE TRIGGER store_revision_task_summaries_delete AFTER DELETE ON task_summaries
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_summaries_insert AFTER INSERT ON task_summaries
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_task_summaries_update AFTER UPDATE ON task_summaries
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

CREATE TABLE task_update_readings_by_work (
    task_id TEXT PRIMARY KEY REFERENCES works(id),
    observation TEXT NOT NULL
);
INSERT INTO task_update_readings_by_work(task_id,observation)
SELECT task_id,observation FROM task_update_readings;
DROP TABLE task_update_readings;
ALTER TABLE task_update_readings_by_work RENAME TO task_update_readings;

CREATE TABLE task_linear_observations_by_work (
    task_id TEXT PRIMARY KEY REFERENCES works(id) ON DELETE CASCADE,
    last_revision TEXT NOT NULL,
    last_title TEXT NOT NULL,
    last_description TEXT NOT NULL,
    last_success_at INTEGER NOT NULL,
    degraded_reason TEXT,
    updated_at INTEGER NOT NULL
);
INSERT INTO task_linear_observations_by_work(task_id,last_revision,last_title,last_description,last_success_at,degraded_reason,updated_at)
SELECT task_id,last_revision,last_title,last_description,last_success_at,degraded_reason,updated_at FROM task_linear_observations;
DROP TABLE task_linear_observations;
ALTER TABLE task_linear_observations_by_work RENAME TO task_linear_observations;
CREATE TRIGGER store_revision_task_linear_observations_delete AFTER DELETE ON task_linear_observations
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_task_linear_observations_insert AFTER INSERT ON task_linear_observations
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;
CREATE TRIGGER store_revision_task_linear_observations_update AFTER UPDATE ON task_linear_observations
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'planning';
END;

CREATE TABLE task_linear_ingested_comments_by_work (
    task_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    comment_id TEXT NOT NULL,
    ingested_at INTEGER NOT NULL,
    PRIMARY KEY (task_id, comment_id)
);
INSERT INTO task_linear_ingested_comments_by_work(task_id,comment_id,ingested_at)
SELECT task_id,comment_id,ingested_at FROM task_linear_ingested_comments;
DROP TABLE task_linear_ingested_comments;
ALTER TABLE task_linear_ingested_comments_by_work RENAME TO task_linear_ingested_comments;
CREATE TRIGGER canonical_task_linear_ingested_comments_insert BEFORE INSERT ON task_linear_ingested_comments
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: task_linear_ingested_comments') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.comment_id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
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

PRAGMA legacy_alter_table = OFF;

-- A v1 record can become two records. Reserve adjacent sequence slots
-- for the Work and its link, and translate the peer's completed read to the
-- end of that pair. Keep the upload sequence in its separate namespace.
CREATE TEMP TABLE plan_work_owners (
    old_table TEXT NOT NULL,
    old_id TEXT NOT NULL,
    owner_table TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    PRIMARY KEY(old_table,old_id,owner_table)
) WITHOUT ROWID;
INSERT INTO plan_work_owners
SELECT 'waves',id,'works',id FROM waves
UNION ALL SELECT 'projects',project_id,'works',wave_id FROM held_projects
UNION ALL SELECT 'tasks',id,'works',id FROM tasks
UNION ALL SELECT 'projects',h.project_id,'work_links',l.id
          FROM held_projects h JOIN work_links l ON l.id='link_' || h.project_id
UNION ALL SELECT 'tasks',t.id,'work_links',l.id FROM tasks t JOIN work_links l ON l.id='link_' || t.id;

CREATE TABLE plan_changes_by_work (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    repo TEXT NOT NULL,
    owner_table TEXT NOT NULL CHECK(owner_table IN ('works','work_links','work_memories','task_comments')),
    owner_id TEXT NOT NULL,
    UNIQUE(owner_table,owner_id)
);
INSERT INTO plan_changes_by_work(seq,repo,owner_table,owner_id)
SELECT max(c.seq*2+(m.owner_table='work_links')),c.repo,m.owner_table,m.owner_id
FROM plan_changes c JOIN plan_work_owners m ON (m.old_table,m.old_id)=(c.owner_table,c.owner_id)
GROUP BY c.repo,m.owner_table,m.owner_id
UNION ALL
SELECT seq*2,repo,owner_table,owner_id FROM plan_changes WHERE owner_table IN ('work_memories','task_comments');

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

-- A pending field remains a field edit. Marking the whole record unsent
-- would overwrite a disjoint edit made on the other Machine.
WITH fields(old_field,owner_table,field) AS (
    VALUES ('wave_name','works','short_name'),('wave_parent','works','parent_id'),
           ('wave_retired','works','ended_at'),('wave_retired','works','status'),
           ('project_summary','works','title'),('project_description','works','description'),
           ('project_status','works','status'),('project_rank','works','rank'),
           ('task_project','works','parent_id'),('task_parent','works','parent_id'),
           ('task_title','works','title'),('task_description','works','description'),
           ('task_rank','works','rank'),('task_assignee','works','assignee'),
           ('task_due_date','works','due_date'),('task_deleted_at','works','deleted_at'),
           ('task_branch','works','branch'),('task_pull_request','works','pull_request'),
           ('disposition','works','status'),('disposition','works','ended_at'),
           ('project_linear_id','work_links','external_id'),('project_slug','work_links','external_identifier'),
           ('project_name','work_links','config_json'),
           ('task_linear_id','work_links','external_id'),('task_identifier','work_links','external_identifier'),
           ('task_url','work_links','external_url'),('task_team','work_links','external_scope_id'),
           ('','works',''),('','work_links','')
),
pending AS MATERIALIZED (
    SELECT u.repo,m.owner_table,m.owner_id,f.field
    FROM plan_unsent u JOIN plan_work_owners m ON (m.old_table,m.old_id)=(u.owner_table,u.owner_id)
    JOIN fields f ON (f.old_field,f.owner_table)=(u.field,m.owner_table)
    WHERE u.field<>'task_project' OR EXISTS(
        SELECT 1 FROM tasks t WHERE t.id=u.owner_id AND t.parent_task_id IS NULL
    )
)
INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
SELECT repo,owner_table,owner_id,field FROM pending;
DELETE FROM plan_unsent WHERE owner_table IN ('waves','projects','tasks');
UPDATE plan_carriers SET seen_seq=seen_seq*2+1 WHERE carrier='hub' AND seen_seq IS NOT NULL;
UPDATE plan_outgoing SET page=NULL WHERE page IS NOT NULL;

DROP TABLE plan_work_owners;
DROP TABLE wave_survivors;
DROP TABLE held_projects;
