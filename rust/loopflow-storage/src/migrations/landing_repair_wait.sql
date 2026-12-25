ALTER TABLE pr_landings ADD COLUMN repair_waiting_on TEXT;
ALTER TABLE pr_landings ADD COLUMN repair_waiting_since INTEGER
    CHECK ((repair_waiting_on IS NULL) = (repair_waiting_since IS NULL));

CREATE INDEX ci_incidents_repair_session ON ci_incidents(repair_session_id)
    WHERE repair_session_id IS NOT NULL AND repair_finished_at IS NULL;
CREATE INDEX ci_incidents_repo_pr ON ci_incidents(repo, pr_number);
