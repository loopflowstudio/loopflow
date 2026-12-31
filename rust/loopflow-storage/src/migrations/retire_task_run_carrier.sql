-- leaving: runs.run_pid LOO-1075
-- leaving: runs.run_os_started_at LOO-1075
-- leaving: runs.run_died_at LOO-1075
-- leaving: runs.continuing_from LOO-1075
-- leaving: primary_runs.run_pid LOO-1075
-- leaving: primary_runs.run_os_started_at LOO-1075
-- leaving: primary_runs.run_died_at LOO-1075
-- leaving: primary_runs.continuing_from LOO-1075
-- leaving: run_attempts.task_carrier_id LOO-1075
DROP TRIGGER run_carrier_start_from_process;

-- A live older launcher still compares its own ID when moving the cursor.
-- Keep unmatched claims (including arrivals from another Machine) intact.
UPDATE runs AS p
SET lf_process_id = (
    SELECT a.lf_process_id FROM run_attempts a
    WHERE a.task_carrier_id=p.lf_process_id AND a.task_id=p.task_id AND a.run_id=p.run_id
    ORDER BY a.started_at DESC, a.lf_process_id DESC LIMIT 1
)
WHERE p.is_primary=1 AND p.replaced_at IS NULL AND p.run_pid IS NULL
  AND p.lf_process_id IS NOT NULL AND EXISTS (
    SELECT 1 FROM run_attempts a
    WHERE a.task_carrier_id=p.lf_process_id AND a.task_id=p.task_id AND a.run_id=p.run_id
);
