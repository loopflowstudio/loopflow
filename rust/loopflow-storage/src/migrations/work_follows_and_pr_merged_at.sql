-- Earlier filings allowed several targets. Keep the last one filed.
DELETE FROM work_follow_ups WHERE rowid IN (
    SELECT rowid FROM (
        SELECT rowid, row_number() OVER (
            PARTITION BY work_id ORDER BY created_at DESC, rowid DESC
        ) AS position FROM work_follow_ups
    ) WHERE position > 1
);

UPDATE tasks AS t
SET planning_pull_request=json_set(planning_pull_request,'$.merged_at',
    CASE WHEN json_extract(planning_pull_request,'$.phase')='merged' THEN (
        SELECT p.merged_at FROM pull_requests p
        WHERE p.task_id=t.id
          AND p.github_number=json_extract(t.planning_pull_request,'$.number')
          AND p.github_url=json_extract(t.planning_pull_request,'$.url')
          AND p.merged_at IS NOT NULL
        ORDER BY p.sequence DESC LIMIT 1
    ) END)
WHERE planning_pull_request IS NOT NULL;

-- Advance Hub cursors and offer only facts this Machine actually knows.
CREATE TEMP TABLE review_changes AS
SELECT COALESCE(r.repo,'personal') AS repo,t.id,'pull_request' AS field
FROM tasks t LEFT JOIN repository_plans r ON r.id=t.repository_id
WHERE json_extract(t.planning_pull_request,'$.merged_at') IS NOT NULL
UNION ALL
SELECT COALESCE(r.repo,'personal'),f.work_id,'follows'
FROM work_follow_ups f JOIN tasks t ON t.id=f.work_id
LEFT JOIN repository_plans r ON r.id=t.repository_id;

INSERT OR REPLACE INTO plan_changes(repo,owner_table,owner_id)
SELECT DISTINCT repo,'tasks',id FROM review_changes;
INSERT OR IGNORE INTO plan_unsent(repo,owner_table,owner_id,field)
SELECT repo,'tasks',id,field FROM review_changes c
WHERE EXISTS (SELECT 1 FROM plan_carriers WHERE repo=c.repo AND carrier='hub');
DROP TABLE review_changes;

UPDATE plan_epoch SET protocol_version=6 WHERE singleton=1;
