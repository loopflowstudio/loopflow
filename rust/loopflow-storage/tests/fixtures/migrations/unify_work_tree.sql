-- Upgrade rehearsal. Register this migration with the Work readers and writers.
CREATE TABLE works (
    id TEXT PRIMARY KEY NOT NULL,
    repo_id TEXT NOT NULL,
    parent_id TEXT REFERENCES works(id) DEFERRABLE INITIALLY DEFERRED,
    short_name TEXT,
    title TEXT NOT NULL,
    description TEXT,
    rank INTEGER NOT NULL DEFAULT 0,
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
CREATE UNIQUE INDEX idx_works_sibling_name ON works(parent_id,lower(short_name))
    WHERE short_name IS NOT NULL AND ended_at IS NULL;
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
CREATE UNIQUE INDEX idx_work_links_tracker_kind ON work_links(work_id,domain,provider,external_kind)
    WHERE domain='tracker' AND unlinked_at IS NULL;
CREATE UNIQUE INDEX idx_work_links_external ON work_links(repo_id,domain,provider,external_id)
    WHERE unlinked_at IS NULL;
CREATE INDEX idx_work_links_identifier ON work_links(repo_id,external_identifier)
    WHERE unlinked_at IS NULL;

INSERT INTO works(id,repo_id,title,status,created_at,updated_at)
SELECT id,id,'Repository','planned',0,0 FROM repository_plans WHERE selected=1;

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

INSERT INTO work_pins(work_id,pinned_at)
SELECT id,created_at FROM waves WHERE retired_at IS NULL;

INSERT INTO works(id,repo_id,parent_id,title,description,rank,status,ended_at,end_reason,deleted_at,
                  assignee,due_date,pull_request,planning_revision,created_at,updated_at,synced_at)
SELECT t.id,r.id,COALESCE(t.parent_task_id,p.wave_id,r.id),COALESCE(t.issue_title,t.issue_identifier),
       t.issue_description,t.planning_rank,
       CASE WHEN t.abandoned_at IS NOT NULL THEN 'canceled'
            ELSE COALESCE(t.planning_state,'unstarted') END,
       COALESCE(t.abandoned_at,unixepoch(t.planning_completed_at)),t.abandon_reason,t.planning_deleted_at,
       t.planning_assignee,t.planning_due_date,t.planning_pull_request,t.planning_revision,
       t.created_at,COALESCE(t.updated_at,t.created_at),t.pm_snapshot_synced_at
FROM tasks t JOIN repository_plans locator ON locator.id=t.repository_id
JOIN repository_plans r ON r.repo=locator.repo AND r.selected=1
LEFT JOIN projects p ON p.id=t.project_id;

-- Retain the old owner namespace so independent upgrades assign the same
-- link IDs even when a Project and a Task share a UUID suffix. A binding
-- that predates tracker observations was Linear.
INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,external_identifier,
                       external_url,synced_at,created_at,updated_at)
SELECT 'link_' || p.id,w.repo_id,w.id,'tracker',COALESCE(o.tracker,'linear'),
       'project',p.external_project_id,p.project_slug,o.url,p.pm_snapshot_synced_at,w.created_at,w.updated_at
FROM held_projects h JOIN projects p ON p.id=h.project_id JOIN works w ON w.id=h.wave_id
JOIN waves old ON old.id=w.id
LEFT JOIN tracker_projects o ON (o.repo,o.id)=(old.repo,p.external_project_id)
WHERE p.external_project_id IS NOT NULL;

INSERT INTO work_links(id,repo_id,work_id,domain,provider,external_kind,external_id,external_identifier,
                       external_url,external_scope_id,synced_at,created_at,updated_at)
SELECT 'link_' || t.id,w.repo_id,w.id,'tracker',COALESCE(o.tracker,'linear'),
       CASE o.tracker WHEN 'asana' THEN 'task' ELSE 'issue' END,
       t.external_issue_id,t.issue_identifier,t.planning_url,t.planning_team_id,
       t.pm_snapshot_synced_at,w.created_at,w.updated_at
FROM tasks t JOIN works w ON w.id=t.id JOIN repository_plans r ON r.id=w.repo_id
LEFT JOIN tracker_items o ON (o.repo,o.id)=(r.repo,t.external_issue_id)
WHERE t.external_issue_id IS NOT NULL;

ALTER TABLE work_memories ADD COLUMN work_id TEXT REFERENCES works(id);
UPDATE work_memories AS m SET work_id=CASE m.owner_kind
    WHEN 'repository' THEN (SELECT r.id FROM repository_plans r WHERE r.repo=m.repo AND r.selected=1)
    WHEN 'project' THEN (SELECT p.wave_id FROM projects p WHERE p.id=m.owner_id)
    ELSE m.owner_id END;
CREATE INDEX idx_work_memories_work ON work_memories(work_id,retired_at);

DROP TABLE held_projects;
