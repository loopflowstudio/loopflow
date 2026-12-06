ALTER TABLE pool_machines ADD COLUMN slots INTEGER NOT NULL DEFAULT 1 CHECK (slots >= 1);

-- Find the Tasks a Machine may still hold without scanning other Machines' claims.
CREATE INDEX task_ownership_machine_task ON task_ownership(machine_id, task_id);
