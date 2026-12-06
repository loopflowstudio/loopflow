ALTER TABLE task_graphs ADD COLUMN breakpoint TEXT CHECK (breakpoint IS NULL OR (json_valid(breakpoint) AND lf_process_id IS NULL));
ALTER TABLE graph_processes ADD COLUMN parked TEXT CHECK (parked IS NULL OR json_valid(parked));
ALTER TABLE graph_processes ADD COLUMN continued_by TEXT;
ALTER TABLE task_graphs ADD COLUMN continuing_from TEXT;
CREATE INDEX graph_processes_waiting ON graph_processes(lf_process_id)
    WHERE parked IS NOT NULL AND continued_by IS NULL;
