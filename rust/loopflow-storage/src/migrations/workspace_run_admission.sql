-- Machine-local identity. An old writer that inserts or replaces the row
-- follows the same identity rule as a new one.
ALTER TABLE task_checkouts ADD COLUMN workspace_id TEXT;
UPDATE task_checkouts SET workspace_id='ws_' || lower(hex(randomblob(16)));
CREATE UNIQUE INDEX task_checkouts_workspace_id ON task_checkouts(workspace_id)
    WHERE workspace_id IS NOT NULL;
CREATE TRIGGER task_checkouts_mint_workspace AFTER INSERT ON task_checkouts
WHEN NEW.workspace_id IS NULL
BEGIN
    UPDATE task_checkouts SET workspace_id='ws_' || lower(hex(randomblob(16))) WHERE task_id=NEW.task_id;
END;

ALTER TABLE task_graphs ADD COLUMN run_id TEXT;
UPDATE task_graphs SET run_id='run_' || lower(hex(randomblob(16)));
CREATE UNIQUE INDEX task_graphs_run_id ON task_graphs(run_id)
    WHERE run_id IS NOT NULL;
CREATE TRIGGER task_graphs_mint_run AFTER INSERT ON task_graphs
WHEN NEW.run_id IS NULL
BEGIN
    UPDATE task_graphs SET run_id='run_' || lower(hex(randomblob(16))) WHERE task_id=NEW.task_id;
END;

CREATE INDEX pr_landings_workspace_latest
    ON pr_landings(task_id, pr_number, updated_at DESC, id DESC);

-- A registered attempt is durable launch evidence even if Process tracing
-- had a recording gap. The attempt itself records who authorized it.
ALTER TABLE graph_processes ADD COLUMN task_carrier_id TEXT;
CREATE INDEX graph_processes_carrier
    ON graph_processes(task_carrier_id, task_id, started_at DESC, lf_process_id DESC)
    WHERE task_carrier_id IS NOT NULL;

CREATE INDEX ci_incidents_workspace_open
    ON ci_incidents(landing_id, claimed_landing_generation, created_at DESC)
    WHERE green_at IS NULL AND merged_at IS NULL;
