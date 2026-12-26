-- 0.12.29 retained tracker identities under temporary Project IDs. Repair
-- the owner too: a later first link is still named 'link_' || projects.id.
CREATE TEMP TABLE adoption_project_rewrites(old_id TEXT PRIMARY KEY, new_id TEXT NOT NULL);
WITH candidates AS (
    SELECT id,wave_id,lower(replace(wave_id,'-','')) AS hex_id
    FROM projects WHERE id GLOB 'project_adoption_*'
)
INSERT INTO adoption_project_rewrites
SELECT id, 'proj_' || CASE
    WHEN length(hex_id)=32 AND hex_id NOT GLOB '*[^0-9a-f]*'
        AND NOT EXISTS (SELECT 1 FROM projects WHERE id='proj_' || c.hex_id)
        AND id=(SELECT p.id FROM projects p WHERE p.wave_id=c.wave_id ORDER BY created_at,id LIMIT 1)
    THEN hex_id ELSE lower(hex(randomblob(16))) END
FROM candidates c;

UPDATE projects SET id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=id)
WHERE id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE tasks SET project_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=project_id)
WHERE project_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE task_creation_intents SET project_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=project_id)
WHERE project_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE steers SET project_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=project_id)
WHERE project_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE waves SET current_project_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=current_project_id)
WHERE current_project_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE tracker_actions SET project_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=project_id)
WHERE project_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE project_changes SET project_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=project_id)
WHERE project_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE project_events SET project_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=project_id)
WHERE project_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE plan_stamps SET owner_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=owner_id)
WHERE owner_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE work_memories SET owner_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=owner_id)
WHERE owner_kind='project' AND owner_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE tool_responses SET work_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=work_id)
WHERE work_kind='project' AND work_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE work_pane_layouts SET work_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=work_id)
WHERE kind='project' AND work_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE project_transitions SET successor_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=successor_id)
WHERE successor_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE project_transitions SET predecessor_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=predecessor_id)
WHERE predecessor_id IN (SELECT old_id FROM adoption_project_rewrites);
UPDATE project_transition_items SET successor_id=(SELECT new_id FROM adoption_project_rewrites WHERE old_id=successor_id)
WHERE successor_id IN (SELECT old_id FROM adoption_project_rewrites);

-- Only rewrite typed destinations, never prose or provider IDs.
WITH destinations AS (
    SELECT a.seq,f.fullkey || '.value' AS path,r.new_id
    FROM tracker_actions a JOIN json_each(a.value_json) f
    JOIN adoption_project_rewrites r ON json_extract(f.value,'$.value')=r.old_id
    WHERE a.kind='create' AND f.type='object' AND a.value_json GLOB '*project_adoption_*'
      AND json_extract(f.value,'$.field') IN ('task_project','wave_project')
)
UPDATE tracker_actions SET value_json=json_set(value_json,d.path,d.new_id)
FROM destinations d WHERE tracker_actions.seq=d.seq;
UPDATE tracker_actions SET value_json=json_set(value_json,'$.value',new_id)
FROM adoption_project_rewrites WHERE subject IN ('task_project','wave_project')
    AND json_extract(value_json,'$.value')=old_id;
UPDATE tracker_actions SET base_json=json_set(base_json,'$.value.value',new_id)
FROM adoption_project_rewrites WHERE subject IN ('task_project','wave_project')
    AND json_extract(base_json,'$.value.value')=old_id;
UPDATE tracker_actions SET conflict_json=json_set(conflict_json,'$.value.value',new_id)
FROM adoption_project_rewrites WHERE subject IN ('task_project','wave_project')
    AND json_extract(conflict_json,'$.value.value')=old_id;

CREATE TEMP TABLE adoption_link_rewrites(old_id TEXT PRIMARY KEY, new_id TEXT NOT NULL, repo TEXT NOT NULL);
INSERT INTO adoption_link_rewrites
SELECT l.id, CASE WHEN r.new_id IS NOT NULL
    AND NOT EXISTS (SELECT 1 FROM work_links WHERE id='link_' || r.new_id)
    THEN 'link_' || r.new_id ELSE 'link_proj_' || lower(hex(randomblob(16))) END, p.repo
FROM work_links l JOIN repository_plans p ON p.id=l.repo_id
LEFT JOIN adoption_project_rewrites r ON r.old_id=substr(l.id,6)
WHERE l.id GLOB 'link_project_adoption_*';
UPDATE work_links SET id=(SELECT new_id FROM adoption_link_rewrites WHERE old_id=id)
WHERE id IN (SELECT old_id FROM adoption_link_rewrites);

-- Give repaired links a fresh sequence even on Hubs with advanced cursors.
DELETE FROM plan_changes WHERE owner_table='work_links' AND owner_id IN (SELECT old_id FROM adoption_link_rewrites);
INSERT INTO plan_changes(repo,owner_table,owner_id)
SELECT repo,'work_links',new_id FROM adoption_link_rewrites;
UPDATE plan_unsent SET owner_id=(SELECT new_id FROM adoption_link_rewrites WHERE old_id=owner_id)
WHERE owner_table='work_links' AND owner_id IN (SELECT old_id FROM adoption_link_rewrites);
INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
SELECT repo,'work_links',new_id,'' FROM adoption_link_rewrites r
WHERE EXISTS (SELECT 1 FROM plan_carriers c WHERE c.repo=r.repo AND c.carrier='hub');
DELETE FROM plan_changes WHERE owner_table='projects' AND owner_id GLOB 'project_adoption_*';
DELETE FROM plan_unsent WHERE owner_table='projects' AND owner_id GLOB 'project_adoption_*';

-- The Hub decodes the entire page before applying anything. Only a page
-- with an invalid record ID is safe to discard after a lost reply.
UPDATE plan_outgoing SET page=NULL WHERE page GLOB '*link_project_adoption_*'
AND EXISTS (SELECT 1 FROM json_each(page,'$.records') r
    WHERE r.value->>'kind'='work_link' AND r.value->>'id' GLOB 'link_project_adoption_*');

DROP TABLE adoption_link_rewrites;
DROP TABLE adoption_project_rewrites;
