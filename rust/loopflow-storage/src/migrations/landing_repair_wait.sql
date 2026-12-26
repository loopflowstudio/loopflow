ALTER TABLE pr_landings ADD COLUMN repair_waiting_on TEXT;
ALTER TABLE pr_landings ADD COLUMN repair_waiting_since INTEGER
    CHECK ((repair_waiting_on IS NULL) = (repair_waiting_since IS NULL));

CREATE INDEX ci_incidents_repair_session ON ci_incidents(repair_session_id)
    WHERE repair_session_id IS NOT NULL AND repair_finished_at IS NULL;
CREATE INDEX ci_incidents_repo_pr ON ci_incidents(repo, pr_number);

-- A foreground caller can fix the head before its AfterTurn steer is claimed.
CREATE TRIGGER retract_settled_session_repair
AFTER UPDATE OF repair_finished_at, green_at, merged_at ON ci_incidents
WHEN NEW.repair_session_id IS NOT NULL AND NEW.repair_lf_process_id IS NULL
 AND (NEW.repair_finished_at IS NOT NULL OR NEW.green_at IS NOT NULL OR NEW.merged_at IS NOT NULL)
BEGIN
    UPDATE steers SET retracted_at=unixepoch()
    WHERE source='ci-fix:' || NEW.landing_id AND revision=NEW.identity
      AND session_id=NEW.repair_session_id AND retracted_at IS NULL
      AND NOT EXISTS (SELECT 1 FROM steer_delivered WHERE steer_id=steers.id);
END;
