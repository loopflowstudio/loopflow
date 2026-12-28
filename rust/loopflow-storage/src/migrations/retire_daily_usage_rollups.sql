-- leaving: usage_daily_rollups LOO-1279
DELETE FROM plan_unsent WHERE owner_table = 'usage_daily_rollups';
DELETE FROM plan_changes WHERE owner_table = 'usage_daily_rollups';

-- The Hub may already have received this sequence. Restage surviving
-- unsent fields at the next sequence, including edits made in flight.
UPDATE plan_outgoing SET page = NULL
WHERE page IS NOT NULL AND EXISTS (
    SELECT 1 FROM json_each(plan_outgoing.page, '$.records')
    WHERE value ->> 'kind' = 'usage_daily_rollup'
);

UPDATE plan_epoch SET protocol_version = 7 WHERE singleton = 1;
