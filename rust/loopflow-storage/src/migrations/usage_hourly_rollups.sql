CREATE TABLE usage_hourly_rollups (
    machine_id TEXT NOT NULL,
    hour TEXT NOT NULL,
    work_id TEXT NOT NULL,
    skill TEXT NOT NULL,
    agent TEXT NOT NULL,
    turn_count INTEGER NOT NULL,
    priced_turns INTEGER NOT NULL,
    metered_turns INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL,
    cached_input_tokens INTEGER NOT NULL,
    cache_write_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    reasoning_tokens INTEGER NOT NULL,
    cost_usd REAL,
    routed_turns INTEGER NOT NULL DEFAULT 0,
    fallback_turns INTEGER NOT NULL DEFAULT 0,
    history_generation TEXT,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(machine_id,hour,work_id,skill,agent)
) WITHOUT ROWID;
CREATE INDEX usage_daily_rollups_machine_updated ON usage_daily_rollups(machine_id,updated_at);
CREATE INDEX usage_hourly_rollups_machine_updated ON usage_hourly_rollups(machine_id,updated_at);
CREATE INDEX usage_hourly_rollups_work_hour ON usage_hourly_rollups(work_id,hour);
CREATE INDEX usage_hourly_rollups_hour_work ON usage_hourly_rollups(hour,work_id);
CREATE TRIGGER store_revision_usage_hourly_rollups_insert AFTER INSERT ON usage_hourly_rollups
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_usage_hourly_rollups_update AFTER UPDATE ON usage_hourly_rollups
WHEN NEW.machine_id IS NOT OLD.machine_id
    OR NEW.hour IS NOT OLD.hour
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
    OR NEW.history_generation IS NOT OLD.history_generation
    OR NEW.routed_turns IS NOT OLD.routed_turns
    OR NEW.fallback_turns IS NOT OLD.fallback_turns
    OR NEW.updated_at IS NOT OLD.updated_at
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_usage_hourly_rollups_delete AFTER DELETE ON usage_hourly_rollups
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- Extend the owner constraint without reusing any issued cursor.
CREATE TABLE plan_changes_v5 (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    repo TEXT NOT NULL,
    owner_table TEXT NOT NULL CHECK(owner_table IN
        ('waves','projects','tasks','task_comments','work_memories','work_links',
         'work_settings','usage_daily_rollups','usage_hourly_rollups')),
    owner_id TEXT NOT NULL,
    UNIQUE(owner_table,owner_id)
);
INSERT INTO plan_changes_v5(seq,repo,owner_table,owner_id)
SELECT seq,repo,owner_table,owner_id FROM plan_changes;
INSERT INTO sqlite_sequence(name,seq)
SELECT 'plan_changes_v5',seq FROM sqlite_sequence
WHERE name='plan_changes' AND NOT EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='plan_changes_v5');
UPDATE sqlite_sequence SET seq=MAX(seq,(SELECT seq FROM sqlite_sequence WHERE name='plan_changes'))
WHERE name='plan_changes_v5' AND EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='plan_changes');
DROP TABLE plan_changes;
ALTER TABLE plan_changes_v5 RENAME TO plan_changes;
CREATE INDEX plan_changes_repo ON plan_changes(repo,seq);
CREATE TRIGGER store_revision_plan_changes_insert AFTER INSERT ON plan_changes
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_plan_changes_update AFTER UPDATE ON plan_changes
WHEN NEW.seq IS NOT OLD.seq OR NEW.repo IS NOT OLD.repo OR
    NEW.owner_table IS NOT OLD.owner_table OR NEW.owner_id IS NOT OLD.owner_id
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_plan_changes_delete AFTER DELETE ON plan_changes
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- Frozen v4 uploads contain records with unchanged wire shapes.
UPDATE plan_epoch SET protocol_version=5 WHERE singleton=1;
