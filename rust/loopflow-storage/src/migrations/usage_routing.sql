ALTER TABLE usage_daily_rollups ADD COLUMN routed_turns INTEGER NOT NULL DEFAULT 0;
ALTER TABLE usage_daily_rollups ADD COLUMN fallback_turns INTEGER NOT NULL DEFAULT 0;

DROP TRIGGER store_revision_usage_daily_rollups_update;
CREATE TRIGGER store_revision_usage_daily_rollups_update AFTER UPDATE ON usage_daily_rollups
WHEN NEW.machine_id IS NOT OLD.machine_id
    OR NEW.day IS NOT OLD.day
    OR NEW.work_id IS NOT OLD.work_id
    OR NEW.skill IS NOT OLD.skill
    OR NEW.agent IS NOT OLD.agent
    OR NEW.turn_count IS NOT OLD.turn_count
    OR NEW.priced_turns IS NOT OLD.priced_turns
    OR NEW.metered_turns IS NOT OLD.metered_turns
    OR NEW.input_tokens IS NOT OLD.input_tokens
    OR NEW.cached_input_tokens IS NOT OLD.cached_input_tokens
    OR NEW.cache_write_tokens IS NOT OLD.cache_write_tokens
    OR NEW.output_tokens IS NOT OLD.output_tokens
    OR NEW.reasoning_tokens IS NOT OLD.reasoning_tokens
    OR NEW.cost_usd IS NOT OLD.cost_usd
    OR NEW.routed_turns IS NOT OLD.routed_turns
    OR NEW.fallback_turns IS NOT OLD.fallback_turns
    OR NEW.updated_at IS NOT OLD.updated_at
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- Older peers reject the new fields on usage_rollup. Frozen pages store
-- records, not a protocol envelope, so their v3 values can still be retried.
UPDATE plan_epoch SET protocol_version=4 WHERE singleton=1;
