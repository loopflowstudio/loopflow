ALTER TABLE run_attempts ADD COLUMN saved_position TEXT CHECK (json_valid(saved_position));
