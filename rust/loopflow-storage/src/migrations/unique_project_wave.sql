-- expand: remove_chapters
-- Released chapter writers could add Projects after remove_chapters ran.
-- Keep the same handle readers chose, even when the Wave has no derived id.
CREATE TEMP TABLE one_project_dropped AS
SELECT * FROM (
    SELECT id, wave_id, external_project_id AS external,
        first_value(id) OVER (PARTITION BY wave_id
            ORDER BY id='proj_' || replace(wave_id,'-','') DESC, created_at, id) AS kept
    FROM projects
) WHERE id!=kept;
CREATE UNIQUE INDEX one_project_dropped_id ON one_project_dropped(id);

-- Creates keep their identity through a lost reply. Change just the destination
-- a retry would send, leaving the rest of the saved fields intact.
WITH destinations AS (
    SELECT a.seq, f.fullkey || '.value' AS path, d.wave_id
    FROM tracker_actions a JOIN json_each(a.value_json) f
    JOIN one_project_dropped d ON d.id=json_extract(f.value,'$.value')
    WHERE a.task_id IS NOT NULL AND a.kind='create' AND a.phase IN ('queued','sent')
      AND json_extract(f.value,'$.field')='task_project'
)
UPDATE tracker_actions SET value_json=json_set(value_json,d.path,d.wave_id)
FROM destinations d WHERE tracker_actions.seq=d.seq;

-- A move has a desired destination and, until the next send, may also have
-- an earlier destination whose reply was lost. Compare that send and saved
-- observations by external ID once the local Project record is gone.
UPDATE tracker_actions AS a SET value_json=json_set(value_json,'$.value',d.wave_id),
    base_json=CASE WHEN phase='sent' AND d.external IS NOT NULL
        THEN json_set(COALESCE(base_json,'{}'),'$.sent_project',d.external) ELSE base_json END
FROM one_project_dropped d WHERE a.task_id IS NOT NULL AND a.subject='task_project'
    AND a.kind='field' AND a.phase IN ('queued','sent','conflicted')
    AND json_extract(a.value_json,'$.value')=d.id;
UPDATE tracker_actions AS a SET base_json=json_set(base_json,'$.value.value',d.external)
FROM one_project_dropped d WHERE a.task_id IS NOT NULL AND a.subject='task_project'
    AND a.phase IN ('queued','sent','conflicted') AND d.external IS NOT NULL
    AND json_extract(a.base_json,'$.value.value')=d.id;
UPDATE tracker_actions AS a SET conflict_json=json_set(conflict_json,'$.value.value',d.external)
FROM one_project_dropped d WHERE a.task_id IS NOT NULL AND a.subject='task_project'
    AND a.phase='conflicted' AND d.external IS NOT NULL
    AND json_extract(a.conflict_json,'$.value.value')=d.id;

UPDATE tasks SET project_id=(SELECT d.kept FROM one_project_dropped d WHERE d.id=tasks.project_id)
WHERE project_id IN (SELECT id FROM one_project_dropped);
UPDATE task_creation_intents SET project_id=(SELECT d.kept FROM one_project_dropped d
    WHERE d.id=task_creation_intents.project_id)
WHERE project_id IN (SELECT id FROM one_project_dropped);
UPDATE steers SET project_id=(SELECT d.kept FROM one_project_dropped d WHERE d.id=steers.project_id)
WHERE project_id IN (SELECT id FROM one_project_dropped);
UPDATE waves SET current_project_id=(SELECT d.kept FROM one_project_dropped d
    WHERE d.id=waves.current_project_id)
WHERE current_project_id IN (SELECT id FROM one_project_dropped);
-- A lost reply still belongs to the Work and its original tracker destination.
-- Never send a queued edit of a discarded chapter to the surviving Project.
UPDATE tracker_actions AS a SET project_id=NULL,
    remote_id=CASE WHEN phase IN ('queued','sent') THEN coalesce(remote_id,d.external) ELSE remote_id END,
    phase=CASE WHEN phase IN ('queued','conflicted')
        OR (phase='sent' AND coalesce(remote_id,d.external) IS NULL)
        THEN 'retired' ELSE phase END
FROM one_project_dropped d WHERE a.project_id=d.id AND a.work_id IS NOT NULL;
DELETE FROM tracker_actions WHERE project_id IN (SELECT id FROM one_project_dropped);
DELETE FROM project_changes WHERE project_id IN (SELECT id FROM one_project_dropped);
DELETE FROM project_events WHERE project_id IN (SELECT id FROM one_project_dropped);
DELETE FROM plan_stamps WHERE owner_id IN (SELECT id FROM one_project_dropped);
DELETE FROM plan_changes WHERE owner_table='projects' AND owner_id IN (SELECT id FROM one_project_dropped);
DELETE FROM plan_unsent WHERE owner_table='projects' AND owner_id IN (SELECT id FROM one_project_dropped);
DELETE FROM projects WHERE id IN (SELECT id FROM one_project_dropped);
DROP TABLE one_project_dropped;

DROP INDEX idx_projects_wave;
CREATE UNIQUE INDEX idx_projects_wave ON projects(wave_id);
