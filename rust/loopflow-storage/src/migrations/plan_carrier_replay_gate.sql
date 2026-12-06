-- A previously bootstrapped spoke must replay the hub after a Work shadow repair.
ALTER TABLE plan_carriers ADD COLUMN replay_before_upload INTEGER NOT NULL DEFAULT 0
    CHECK (replay_before_upload IN (0, 1));

DROP TRIGGER store_revision_plan_carriers_update;
CREATE TRIGGER store_revision_plan_carriers_update AFTER UPDATE ON plan_carriers
WHEN NEW.repo IS NOT OLD.repo OR NEW.carrier IS NOT OLD.carrier OR
    NEW.peer IS NOT OLD.peer OR NEW.sent_seq IS NOT OLD.sent_seq OR
    NEW.seen_seq IS NOT OLD.seen_seq OR NEW.error IS NOT OLD.error OR
    NEW.failing_since IS NOT OLD.failing_since OR NEW.not_taken IS NOT OLD.not_taken OR
    NEW.not_taken_reason IS NOT OLD.not_taken_reason OR NEW.scope IS NOT OLD.scope OR
    NEW.bootstrapped IS NOT OLD.bootstrapped OR
    NEW.tracker_reading IS NOT OLD.tracker_reading OR
    (NEW.tracker_read_at IS NULL) IS NOT (OLD.tracker_read_at IS NULL) OR
    NEW.tracker_read_error IS NOT OLD.tracker_read_error OR
    NEW.replay_before_upload IS NOT OLD.replay_before_upload
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
