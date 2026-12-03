ALTER TABLE task_graphs ADD COLUMN breakpoint TEXT CHECK (breakpoint IS NULL OR (json_valid(breakpoint) AND lf_process_id IS NULL));
ALTER TABLE graph_processes ADD COLUMN parked TEXT CHECK (parked IS NULL OR json_valid(parked));
ALTER TABLE graph_processes ADD COLUMN continued_by TEXT;
