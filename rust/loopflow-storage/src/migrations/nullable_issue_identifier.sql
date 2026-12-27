-- breaks: Older readers require non-null tasks.issue_identifier and tracker_items.identifier.

ALTER TABLE tasks ALTER COLUMN issue_identifier DROP NOT NULL;
ALTER TABLE tracker_items ALTER COLUMN identifier DROP NOT NULL;
ALTER TABLE pm_items ALTER COLUMN identifier DROP NOT NULL;

UPDATE tasks SET issue_identifier=NULL
WHERE external_issue_id IS NULL OR id IN (
    SELECT work_id FROM work_links
    WHERE domain='tracker' AND provider='asana' AND external_kind='task' AND unlinked_at IS NULL
);

-- The tracker_items update trigger also clears the pm_items mirror.
UPDATE tracker_items SET identifier=NULL WHERE tracker='asana';
UPDATE work_links SET external_identifier=NULL
WHERE domain='tracker' AND provider='asana' AND external_kind='task';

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
