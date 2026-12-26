-- Keep local history and the locator when a missing checkout is forgotten.
ALTER TABLE repository_plans ADD COLUMN removed_at INTEGER;

-- The selected-plan index omits earlier IDs and locator-only registrations.
CREATE INDEX repository_plans_by_path ON repository_plans(repo,id);
