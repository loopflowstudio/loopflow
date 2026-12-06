-- leaving: work_pins LOO-1274
-- leaving: task_pauses LOO-1274
-- leaving: task_completion_requests LOO-1274

CREATE TABLE work_local (
    work_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    open_at INTEGER,
    paused_at INTEGER,
    paused_by TEXT CHECK (json_valid(paused_by)),
    stopping_sessions TEXT CHECK (json_valid(stopping_sessions)),
    completion_request INTEGER,
    completion_error TEXT,
    CHECK ((paused_at IS NULL) = (paused_by IS NULL)),
    CHECK (paused_at IS NOT NULL OR stopping_sessions IS NULL),
    CHECK (completion_request IS NOT NULL OR completion_error IS NULL)
) STRICT, WITHOUT ROWID;
-- machine.state finds open Works, live Workspaces and live primaries by search.
CREATE INDEX work_local_open ON work_local(open_at);
CREATE INDEX workspaces_live ON workspaces(ended_at, work_id);

INSERT INTO work_local(work_id,open_at,paused_at,paused_by,stopping_sessions,completion_request,completion_error)
SELECT ids.work_id,p.pinned_at,h.paused_at,h.paused_by,h.stopping_sessions,c.request,c.error
FROM (
    SELECT work_id FROM work_pins
    UNION SELECT task_id FROM task_pauses
    UNION SELECT task_id FROM task_completion_requests
) ids
LEFT JOIN work_pins p ON p.work_id=ids.work_id
LEFT JOIN task_pauses h ON h.task_id=ids.work_id
LEFT JOIN task_completion_requests c ON c.task_id=ids.work_id;

CREATE TRIGGER store_revision_work_local_insert AFTER INSERT ON work_local
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_local_update AFTER UPDATE ON work_local
WHEN NEW.work_id IS NOT OLD.work_id OR NEW.open_at IS NOT OLD.open_at
    OR NEW.paused_at IS NOT OLD.paused_at OR NEW.paused_by IS NOT OLD.paused_by
    OR NEW.stopping_sessions IS NOT OLD.stopping_sessions
    OR NEW.completion_request IS NOT OLD.completion_request OR NEW.completion_error IS NOT OLD.completion_error
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_local_delete AFTER DELETE ON work_local
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;

-- leaving: task_graphs LOO-1274
-- leaving: graph_processes LOO-1274
-- leaving: graph_process_steps LOO-1274

-- A Run owns the frozen definition and the primary cursor. A carrier may die
-- or exit at a checkpoint without relinquishing the Run's Workspace.
CREATE TABLE runs (
    run_id TEXT PRIMARY KEY DEFAULT ('run_' || lower(hex(randomblob(16)))),
    task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    workspace_id TEXT REFERENCES workspaces(id),
    is_primary INTEGER NOT NULL DEFAULT 1 CHECK (is_primary IN (0,1)),
    graph TEXT NOT NULL CHECK (json_valid(graph)),
    step TEXT NOT NULL,
    run_start TEXT CHECK (json_valid(run_start)),
    lf_process_id TEXT,
    updated_at INTEGER NOT NULL,
    run_pid INTEGER,
    run_os_started_at INTEGER,
    run_died_at INTEGER,
    restarts INTEGER NOT NULL DEFAULT 0,
    restarted_at INTEGER,
    continuing_from TEXT,
    replaced_at INTEGER,
    ended_at INTEGER GENERATED ALWAYS AS (
        CASE WHEN step='end' AND lf_process_id IS NULL THEN updated_at ELSE replaced_at END
    ) VIRTUAL,
    CHECK ((run_start IS NULL) = (lf_process_id IS NULL)),
    CHECK (is_primary=0 OR task_id IS NOT NULL)
) STRICT;
-- The last primary is still the Work's saved position when it reaches end.
CREATE UNIQUE INDEX runs_standing_work ON runs(task_id) WHERE is_primary=1 AND replaced_at IS NULL;
CREATE INDEX runs_work ON runs(task_id) WHERE task_id IS NOT NULL;
CREATE INDEX runs_workspace ON runs(workspace_id) WHERE workspace_id IS NOT NULL;
CREATE UNIQUE INDEX runs_live_primary_workspace ON runs(workspace_id)
    WHERE workspace_id IS NOT NULL AND is_primary=1 AND ended_at IS NULL;
CREATE UNIQUE INDEX runs_live_primary_unplaced ON runs(task_id)
    WHERE workspace_id IS NULL AND is_primary=1 AND ended_at IS NULL;
CREATE INDEX runs_carrier ON runs(lf_process_id) WHERE lf_process_id IS NOT NULL;
CREATE INDEX runs_live ON runs(ended_at, is_primary, task_id);

CREATE TABLE run_attempts (
    lf_process_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL DEFAULT ('run_' || lower(hex(randomblob(16)))) REFERENCES runs(run_id),
    graph TEXT NOT NULL,
    compiled TEXT NOT NULL CHECK (json_valid(compiled)),
    task_id TEXT REFERENCES tasks(id),
    started_at INTEGER,
    ended_at INTEGER,
    pid INTEGER,
    os_started_at INTEGER,
    exit_code INTEGER,
    error TEXT,
    repo TEXT,
    cwd TEXT,
    held_terminal_id TEXT,
    caller_session_id TEXT,
    task_carrier_id TEXT,
    parked TEXT CHECK (json_valid(parked)),
    continued_by TEXT
) STRICT;
CREATE INDEX run_attempts_run ON run_attempts(run_id);
CREATE INDEX run_attempts_task ON run_attempts(task_id) WHERE task_id IS NOT NULL;
CREATE INDEX run_attempts_unended ON run_attempts(held_terminal_id) WHERE ended_at IS NULL;
CREATE INDEX run_attempts_carrier ON run_attempts(task_carrier_id,task_id,started_at DESC,lf_process_id DESC)
    WHERE task_carrier_id IS NOT NULL;
CREATE INDEX run_attempts_waiting ON run_attempts(lf_process_id)
    WHERE parked IS NOT NULL AND continued_by IS NULL;

CREATE TABLE run_steps (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE DEFAULT ('step_' || lower(hex(randomblob(16)))),
    run_id TEXT NOT NULL REFERENCES runs(run_id) ON DELETE CASCADE,
    graph_lf_process_id TEXT REFERENCES run_attempts(lf_process_id),
    lf_process_id TEXT UNIQUE,
    node INTEGER,
    iterations TEXT CHECK (json_valid(iterations)),
    session_id TEXT,
    started_at INTEGER,
    ended_at INTEGER,
    pid INTEGER,
    os_started_at INTEGER,
    exit_code INTEGER,
    error TEXT,
    stop_kind TEXT CHECK (stop_kind IN ('checkpoint','external_wait')),
    stop_generation INTEGER CHECK (stop_generation>0),
    stop_payload TEXT CHECK (json_valid(stop_payload)),
    answered_at INTEGER,
    answered_value TEXT,
    answered_from TEXT,
    -- The Session that answered; NULL on an answered step is the person.
    answered_by_session TEXT,
    CHECK ((stop_kind IS NULL) = (stop_generation IS NULL)),
    CHECK ((stop_kind IS NULL) = (stop_payload IS NULL)),
    CHECK ((stop_kind IS NULL) = (lf_process_id IS NOT NULL)),
    CHECK ((lf_process_id IS NULL) = (graph_lf_process_id IS NULL)),
    CHECK (lf_process_id IS NULL OR (node IS NOT NULL AND iterations IS NOT NULL)),
    CHECK ((answered_at IS NULL) = (answered_value IS NULL)),
    CHECK ((answered_at IS NULL) = (answered_from IS NULL)),
    CHECK (answered_by_session IS NULL OR answered_at IS NOT NULL),
    CHECK (answered_at IS NULL OR (stop_kind IS NOT NULL AND ended_at IS NOT NULL))
) STRICT;
CREATE INDEX run_steps_run ON run_steps(run_id,seq);
CREATE INDEX run_steps_graph ON run_steps(graph_lf_process_id,seq);
CREATE INDEX run_steps_unended ON run_steps(lf_process_id)
    WHERE ended_at IS NULL AND lf_process_id IS NOT NULL;
CREATE UNIQUE INDEX run_steps_open_stops ON run_steps(run_id)
    WHERE stop_kind IS NOT NULL AND ended_at IS NULL;

INSERT INTO runs(run_id,task_id,workspace_id,graph,step,run_start,lf_process_id,updated_at,
                 run_pid,run_os_started_at,run_died_at,restarts,restarted_at,continuing_from)
SELECT g.run_id,g.task_id,w.id,g.graph,g.step,g.run_start,g.lf_process_id,g.updated_at,
       g.run_pid,g.run_os_started_at,g.run_died_at,g.restarts,g.restarted_at,g.continuing_from
FROM task_graphs g JOIN tasks t ON t.id=g.task_id
LEFT JOIN workspaces w ON w.work_id=t.id AND w.repo_id=t.repository_id AND w.ended_at IS NULL;

-- Only attach an old attempt to a primary when the released cursor names it,
-- or it names that cursor's carrier. A shared checkout proves no such link.
INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,task_id,started_at,ended_at,
                         pid,os_started_at,exit_code,error,repo,cwd,held_terminal_id,
                         caller_session_id,task_carrier_id,parked,continued_by)
SELECT a.lf_process_id,coalesce(r.run_id,'run_' || lower(hex(randomblob(16)))),
       a.graph,a.compiled,a.task_id,a.started_at,a.ended_at,a.pid,a.os_started_at,a.exit_code,
       a.error,a.repo,a.cwd,a.held_terminal_id,a.caller_session_id,a.task_carrier_id,a.parked,a.continued_by
FROM graph_processes a LEFT JOIN task_graphs r ON r.task_id=a.task_id
  AND (r.lf_process_id=a.task_carrier_id OR r.continuing_from=a.lf_process_id
       OR json_extract(r.breakpoint,'$.graph_process')=a.lf_process_id)
ORDER BY a.rowid;

INSERT INTO runs(run_id,task_id,is_primary,graph,step,updated_at)
SELECT a.run_id,a.task_id,0,a.compiled,
       CASE WHEN a.ended_at IS NOT NULL AND (a.parked IS NULL OR a.continued_by IS NOT NULL) THEN 'end' ELSE 'start' END,
       coalesce(a.ended_at,a.started_at,0)
FROM run_attempts a WHERE NOT EXISTS(SELECT 1 FROM runs r WHERE r.run_id=a.run_id);

INSERT INTO run_steps(seq,run_id,graph_lf_process_id,lf_process_id,node,iterations,started_at,
                      ended_at,pid,os_started_at,exit_code,error)
SELECT s.seq,a.run_id,s.graph_lf_process_id,s.lf_process_id,s.node,s.iterations,s.started_at,
       s.ended_at,s.pid,s.os_started_at,s.exit_code,s.error
FROM graph_process_steps s JOIN run_attempts a ON a.lf_process_id=s.graph_lf_process_id;
INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
SELECT run_id,updated_at,'checkpoint',1,breakpoint FROM task_graphs WHERE breakpoint IS NOT NULL;

-- Rows from the attempt ledger never compete with the primary cursor.
CREATE VIEW standing_runs AS
SELECT runs.*, (SELECT stop_payload FROM run_steps WHERE run_steps.run_id=runs.run_id
                 AND stop_kind IS NOT NULL AND run_steps.ended_at IS NULL) AS breakpoint
FROM runs WHERE is_primary=1 AND replaced_at IS NULL;

-- A new carrier claims the stop in the same write as the cursor. An
-- explicit jump or replacement closes it through the same step ledger.
CREATE TRIGGER run_consume_stop_on_start AFTER UPDATE OF lf_process_id ON runs
WHEN OLD.lf_process_id IS NULL AND NEW.lf_process_id IS NOT NULL
BEGIN
    UPDATE run_steps SET ended_at=NEW.updated_at
    WHERE run_id=NEW.run_id AND stop_kind IS NOT NULL AND ended_at IS NULL;
END;

CREATE TRIGGER attach_standing_run_to_workspace AFTER INSERT ON workspaces
WHEN NEW.ended_at IS NULL AND NEW.work_id IS NOT NULL
BEGIN
    UPDATE runs SET workspace_id=NEW.id
    WHERE task_id=NEW.work_id AND is_primary=1 AND replaced_at IS NULL AND ended_at IS NULL
      AND workspace_id IS NULL
      AND EXISTS(SELECT 1 FROM tasks WHERE id=NEW.work_id AND repository_id=NEW.repo_id);
END;
CREATE TRIGGER detach_standing_run_from_workspace AFTER UPDATE OF ended_at ON workspaces
WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL
BEGIN
    UPDATE runs SET workspace_id=NULL
    WHERE workspace_id=NEW.id AND is_primary=1 AND ended_at IS NULL;
END;

CREATE TABLE agent_limit_recoveries_on_run_steps (
    lf_process_id TEXT PRIMARY KEY REFERENCES run_steps(lf_process_id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    reason TEXT NOT NULL,
    retry_at INTEGER,
    agent TEXT,
    updated_at INTEGER NOT NULL
);
INSERT INTO agent_limit_recoveries_on_run_steps SELECT * FROM agent_limit_recoveries;
DROP TABLE agent_limit_recoveries;
ALTER TABLE agent_limit_recoveries_on_run_steps RENAME TO agent_limit_recoveries;

-- A standalone attempt supplies the definition of its own non-primary Run.
CREATE TRIGGER run_attempt_admit_standalone AFTER INSERT ON run_attempts
WHEN NOT EXISTS(SELECT 1 FROM runs WHERE run_id=NEW.run_id)
BEGIN
    INSERT INTO runs(run_id,task_id,is_primary,graph,step,updated_at)
    VALUES(NEW.run_id,NEW.task_id,0,NEW.compiled,'start',coalesce(NEW.started_at,0));
END;
CREATE TRIGGER run_attempt_settle_standalone AFTER UPDATE OF ended_at ON run_attempts
WHEN NEW.ended_at IS NOT NULL AND OLD.ended_at IS NULL AND NEW.parked IS NULL
BEGIN
    UPDATE runs SET step='end',updated_at=NEW.ended_at WHERE run_id=NEW.run_id AND is_primary=0;
END;
CREATE TRIGGER run_attempts_launch_is_immutable BEFORE UPDATE ON run_attempts
WHEN NEW.lf_process_id IS NOT OLD.lf_process_id OR NEW.run_id IS NOT OLD.run_id
    OR NEW.graph IS NOT OLD.graph OR NEW.compiled IS NOT OLD.compiled OR NEW.task_id IS NOT OLD.task_id
    OR NEW.caller_session_id IS NOT OLD.caller_session_id
BEGIN SELECT RAISE(ABORT,'A Graph record is append-only'); END;
CREATE TRIGGER run_steps_launch_is_immutable BEFORE UPDATE ON run_steps
WHEN NEW.seq IS NOT OLD.seq OR NEW.id IS NOT OLD.id OR NEW.run_id IS NOT OLD.run_id
    OR NEW.graph_lf_process_id IS NOT OLD.graph_lf_process_id OR NEW.lf_process_id IS NOT OLD.lf_process_id
    OR NEW.node IS NOT OLD.node OR NEW.iterations IS NOT OLD.iterations
    OR NEW.stop_kind IS NOT OLD.stop_kind OR NEW.stop_generation IS NOT OLD.stop_generation
    OR NEW.stop_payload IS NOT OLD.stop_payload
BEGIN SELECT RAISE(ABORT,'A Graph record is append-only'); END;

CREATE TABLE store_revisions_with_runs (
    domain TEXT PRIMARY KEY NOT NULL CHECK (domain IN ('planning','sessions','graphs','processes','usage','task_updates','runs')),
    revision INTEGER NOT NULL
) WITHOUT ROWID;
INSERT INTO store_revisions_with_runs SELECT * FROM store_revisions;
INSERT INTO store_revisions_with_runs VALUES('runs',0);
PRAGMA legacy_alter_table = ON;
DROP TABLE store_revisions;
ALTER TABLE store_revisions_with_runs RENAME TO store_revisions;
PRAGMA legacy_alter_table = OFF;
CREATE TRIGGER store_revision_runs_insert AFTER INSERT ON runs
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='runs';
    UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates') AND NEW.is_primary=1;
END;
CREATE TRIGGER store_revision_runs_update AFTER UPDATE ON runs
WHEN NEW.run_id IS NOT OLD.run_id OR NEW.task_id IS NOT OLD.task_id
    OR NEW.workspace_id IS NOT OLD.workspace_id OR NEW.is_primary IS NOT OLD.is_primary
    OR NEW.graph IS NOT OLD.graph OR NEW.step IS NOT OLD.step OR NEW.run_start IS NOT OLD.run_start
    OR NEW.lf_process_id IS NOT OLD.lf_process_id OR NEW.updated_at IS NOT OLD.updated_at
    OR NEW.run_pid IS NOT OLD.run_pid OR NEW.run_os_started_at IS NOT OLD.run_os_started_at
    OR NEW.run_died_at IS NOT OLD.run_died_at OR NEW.restarts IS NOT OLD.restarts
    OR NEW.restarted_at IS NOT OLD.restarted_at OR NEW.continuing_from IS NOT OLD.continuing_from
    OR NEW.replaced_at IS NOT OLD.replaced_at
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='runs';
    UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates') AND NEW.is_primary=1;
END;
CREATE TRIGGER store_revision_runs_delete AFTER DELETE ON runs
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='runs';
    UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('planning','task_updates') AND OLD.is_primary=1;
END;
CREATE TRIGGER store_revision_run_attempts_insert AFTER INSERT ON run_attempts
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('runs', 'graphs', 'task_updates');
END;
CREATE TRIGGER store_revision_run_attempts_update AFTER UPDATE ON run_attempts
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('runs', 'graphs', 'task_updates');
END;
CREATE TRIGGER store_revision_run_attempts_delete AFTER DELETE ON run_attempts
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('runs', 'graphs', 'task_updates');
END;
CREATE TRIGGER store_revision_run_steps_insert AFTER INSERT ON run_steps
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('runs', 'graphs', 'task_updates');
END;
CREATE TRIGGER store_revision_run_steps_update AFTER UPDATE ON run_steps
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('runs', 'graphs', 'task_updates');
END;
CREATE TRIGGER store_revision_run_steps_delete AFTER DELETE ON run_steps
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain IN ('runs', 'graphs', 'task_updates');
END;
CREATE TRIGGER store_revision_agent_limit_recoveries_insert AFTER INSERT ON agent_limit_recoveries
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain = 'processes';
END;
CREATE TRIGGER store_revision_agent_limit_recoveries_update AFTER UPDATE ON agent_limit_recoveries
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain = 'processes';
END;
CREATE TRIGGER store_revision_agent_limit_recoveries_delete AFTER DELETE ON agent_limit_recoveries
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain = 'processes';
END;

-- Legacy Process bridges still serve activations and ship events. The Run
-- branches settle the new owner rows only.
DROP TRIGGER graph_run_end_from_process_insert;
DROP TRIGGER graph_run_end_from_process_update;
CREATE TRIGGER run_attempt_start_from_process AFTER INSERT ON run_attempts
WHEN NEW.started_at IS NULL
BEGIN
    UPDATE run_attempts SET (started_at,ended_at,pid,os_started_at,exit_code,error,repo,cwd,held_terminal_id)=(
        SELECT started_at,completed_at,CASE WHEN completed_at IS NULL THEN pid END,
            CASE WHEN completed_at IS NULL THEN os_started_at END,exit_code,error,repo,cwd,held_terminal_id
        FROM processes WHERE id=NEW.lf_process_id)
    WHERE lf_process_id=NEW.lf_process_id;
END;
CREATE TRIGGER run_step_start_from_process AFTER INSERT ON run_steps
WHEN NEW.started_at IS NULL
BEGIN
    UPDATE run_steps SET (started_at,ended_at,pid,os_started_at,exit_code,error)=(
        SELECT started_at,completed_at,CASE WHEN completed_at IS NULL THEN pid END,
            CASE WHEN completed_at IS NULL THEN os_started_at END,exit_code,error
        FROM processes WHERE id=NEW.lf_process_id)
    WHERE lf_process_id=NEW.lf_process_id;
END;
CREATE TRIGGER graph_run_end_from_process_insert AFTER INSERT ON processes
WHEN NEW.completed_at IS NOT NULL
BEGIN
    UPDATE run_attempts SET ended_at=NEW.completed_at,exit_code=NEW.exit_code,error=NEW.error,
        pid=NULL,os_started_at=NULL
    WHERE lf_process_id=NEW.id AND ended_at IS NULL;
    UPDATE run_steps SET ended_at=NEW.completed_at,exit_code=NEW.exit_code,error=NEW.error,
        pid=NULL,os_started_at=NULL
    WHERE lf_process_id=NEW.id AND ended_at IS NULL;
    UPDATE waves SET project_activation_ended_at=NEW.completed_at,
        project_activation_exit_code=NEW.exit_code,project_activation_error=NEW.error,
        project_activation_pid=NULL,project_activation_os_started_at=NULL
    WHERE project_activation_lf_process_id=NEW.id AND project_activation_ended_at IS NULL;
    UPDATE runs SET run_pid=NULL,run_os_started_at=NULL
    WHERE lf_process_id=NEW.id AND run_pid IS NOT NULL;
    UPDATE task_ship_events SET ended_at=NEW.completed_at,exit_code=NEW.exit_code,error=NEW.error,
        pid=NULL,os_started_at=NULL
    WHERE lf_process_id=NEW.id AND kind IN ('approved','carried') AND ended_at IS NULL;
END;
CREATE TRIGGER graph_run_end_from_process_update AFTER UPDATE OF completed_at ON processes
WHEN OLD.completed_at IS NULL AND NEW.completed_at IS NOT NULL
BEGIN
    UPDATE run_attempts SET ended_at=NEW.completed_at,exit_code=NEW.exit_code,error=NEW.error,
        pid=NULL,os_started_at=NULL
    WHERE lf_process_id=NEW.id AND ended_at IS NULL;
    UPDATE run_steps SET ended_at=NEW.completed_at,exit_code=NEW.exit_code,error=NEW.error,
        pid=NULL,os_started_at=NULL
    WHERE lf_process_id=NEW.id AND ended_at IS NULL;
    UPDATE waves SET project_activation_ended_at=NEW.completed_at,
        project_activation_exit_code=NEW.exit_code,project_activation_error=NEW.error,
        project_activation_pid=NULL,project_activation_os_started_at=NULL
    WHERE project_activation_lf_process_id=NEW.id AND project_activation_ended_at IS NULL;
    UPDATE runs SET run_pid=NULL,run_os_started_at=NULL
    WHERE lf_process_id=NEW.id AND run_pid IS NOT NULL;
    UPDATE task_ship_events SET ended_at=NEW.completed_at,exit_code=NEW.exit_code,error=NEW.error,
        pid=NULL,os_started_at=NULL
    WHERE lf_process_id=NEW.id AND kind IN ('approved','carried') AND ended_at IS NULL;
END;
CREATE TRIGGER run_carrier_start_from_process AFTER UPDATE OF lf_process_id ON runs
WHEN NEW.lf_process_id IS NOT NULL AND NEW.lf_process_id IS NOT OLD.lf_process_id
    AND NEW.run_pid IS NULL
BEGIN
    UPDATE runs SET (run_pid,run_os_started_at)=(
        SELECT pid,os_started_at FROM processes WHERE id=NEW.lf_process_id AND completed_at IS NULL)
    WHERE run_id=NEW.run_id;
END;
DROP TRIGGER task_update_session_events_insert;
CREATE TRIGGER task_update_session_events_insert AFTER INSERT ON session_events
WHEN EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=NEW.lf_process_id)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

DROP TRIGGER task_update_session_events_update;
CREATE TRIGGER task_update_session_events_update AFTER UPDATE ON session_events
WHEN EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=OLD.lf_process_id)
    OR EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=NEW.lf_process_id)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

DROP TRIGGER task_update_session_events_delete;
CREATE TRIGGER task_update_session_events_delete AFTER DELETE ON session_events
WHEN EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=OLD.lf_process_id)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;

-- A provider thread belongs to exactly one Session; one Session may move across
-- many threads over time. The first Session to record a thread owns it.
CREATE TABLE session_threads (
    provider TEXT NOT NULL,
    provider_thread TEXT NOT NULL,
    session_id TEXT NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
    started_at INTEGER NOT NULL,
    PRIMARY KEY (provider, provider_thread)
) WITHOUT ROWID;
CREATE INDEX session_threads_by_session ON session_threads(session_id, started_at);
CREATE TRIGGER session_threads_never_reassigned BEFORE UPDATE ON session_threads
BEGIN SELECT RAISE(ABORT,'session thread ownership is permanent'); END;

INSERT OR IGNORE INTO session_threads(provider,provider_thread,session_id,started_at)
SELECT COALESCE(provider,''),provider_thread,id,COALESCE(opened_at,created_at)
FROM agent_sessions WHERE provider_thread IS NOT NULL ORDER BY COALESCE(opened_at,created_at),id;

CREATE TRIGGER session_thread_claim_insert BEFORE INSERT ON agent_sessions
WHEN NEW.provider_thread IS NOT NULL AND EXISTS(
    SELECT 1 FROM session_threads WHERE provider=COALESCE(NEW.provider,'')
      AND provider_thread=NEW.provider_thread AND session_id<>NEW.id)
BEGIN SELECT RAISE(ABORT,'provider thread belongs to another Session'); END;
CREATE TRIGGER session_thread_claim_update BEFORE UPDATE OF provider_thread,provider ON agent_sessions
WHEN NEW.provider_thread IS NOT NULL AND EXISTS(
    SELECT 1 FROM session_threads WHERE provider=COALESCE(NEW.provider,'')
      AND provider_thread=NEW.provider_thread AND session_id<>NEW.id)
BEGIN SELECT RAISE(ABORT,'provider thread belongs to another Session'); END;
CREATE TRIGGER session_thread_register_insert AFTER INSERT ON agent_sessions
WHEN NEW.provider_thread IS NOT NULL
BEGIN
    INSERT OR IGNORE INTO session_threads(provider,provider_thread,session_id,started_at)
    VALUES(COALESCE(NEW.provider,''),NEW.provider_thread,NEW.id,COALESCE(NEW.opened_at,NEW.created_at));
END;
CREATE TRIGGER session_thread_register_update AFTER UPDATE OF provider_thread,provider ON agent_sessions
WHEN NEW.provider_thread IS NOT NULL
BEGIN
    INSERT OR IGNORE INTO session_threads(provider,provider_thread,session_id,started_at)
    VALUES(COALESCE(NEW.provider,''),NEW.provider_thread,NEW.id,COALESCE(NEW.opened_at,NEW.created_at));
END;

-- Inputs a Session can resume from leave the event log for their own table.
-- Renaming first carries agent_sessions.current_capture onto the inputs; the
-- event log is then rebuilt without them.
DROP TRIGGER canonical_session_events_insert;
DROP TRIGGER canonical_session_events_update;
DROP TRIGGER session_event_export_insert;
DROP TRIGGER session_event_export_update;
DROP TRIGGER store_revision_session_events_insert;
DROP TRIGGER store_revision_session_events_update;
DROP TRIGGER store_revision_session_events_delete;
DROP TRIGGER task_update_session_events_insert;
DROP TRIGGER task_update_session_events_update;
DROP TRIGGER task_update_session_events_delete;
DROP TRIGGER preserve_capture_delete;
DROP TRIGGER preserve_capture_update;
DROP TRIGGER validate_session_capture;
DROP TRIGGER validate_session_capture_insert;
DROP INDEX session_event_input;
DROP INDEX session_event_receipt;
DROP INDEX session_events_captured_event;
DROP INDEX session_events_history;
DROP INDEX session_events_process;
DROP INDEX session_events_provider_session;
DROP INDEX session_events_task;
DROP INDEX session_events_turn;
DROP INDEX session_events_wave;
DROP INDEX session_input_membership;
DROP INDEX session_input_outcome_window;
DROP INDEX session_observation_receipt;
DROP INDEX session_process_membership;
DROP INDEX session_provider_transitions;
DROP INDEX session_turn_events;
DROP INDEX session_turn_window;
DROP INDEX session_capture_caller;
DROP INDEX session_capture_key;
DROP INDEX session_capture_provider_thread;
DROP INDEX session_capture_turn;
DROP INDEX session_capture_window;
-- Nothing reads which observation a Process's attachment exit was.
UPDATE processes SET attachment_exit_seq=NULL WHERE attachment_exit_seq IS NOT NULL;
ALTER TABLE session_events RENAME TO session_inputs;
CREATE TABLE session_events (
    seq INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES agent_sessions(id),
    provider_thread TEXT,
    provider_turn TEXT,
    kind TEXT NOT NULL CHECK(kind IN ('started','usage','completed','observed','output')),
    receipt_key TEXT NOT NULL,
    provider_generation INTEGER,
    lf_process_id TEXT,
    task_id TEXT REFERENCES tasks(id),
    wave_id TEXT REFERENCES waves(id),
    observed_at INTEGER NOT NULL,
    payload TEXT NOT NULL,
    captured_event INTEGER REFERENCES session_inputs(seq),
    agent_process_id TEXT,
    provider_account TEXT,
    independent INTEGER,
    provider_lineage TEXT,
    turn_thread TEXT,
    turn_id TEXT,
    turn_ended_at INTEGER,
    turn_status TEXT,
    turn_error TEXT
);
INSERT INTO session_events(seq,session_id,provider_thread,provider_turn,kind,receipt_key,provider_generation,lf_process_id,task_id,wave_id,observed_at,payload,captured_event,agent_process_id,provider_account,independent,provider_lineage,turn_thread,turn_id,turn_ended_at,turn_status,turn_error)
SELECT seq,session_id,provider_thread,provider_turn,kind,receipt_key,provider_generation,lf_process_id,task_id,wave_id,observed_at,payload,captured_event,agent_process_id,provider_account,independent,provider_lineage,turn_thread,turn_id,turn_ended_at,turn_status,turn_error FROM session_inputs WHERE kind<>'captured';
CREATE TABLE session_inputs_moved (
    seq INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES agent_sessions(id),
    receipt_key TEXT NOT NULL UNIQUE,
    lf_process_id TEXT,
    agent_process_id TEXT,
    task_id TEXT REFERENCES tasks(id),
    wave_id TEXT REFERENCES waves(id),
    observed_at INTEGER NOT NULL,
    payload TEXT NOT NULL,
    -- Where the provider conversation resumes from this input.
    provider_thread TEXT,
    provider_account TEXT,
    independent INTEGER,
    provider_lineage TEXT,
    -- The provider turn this input started and how it ended.
    turn_thread TEXT,
    turn_id TEXT,
    turn_ended_at INTEGER,
    turn_status TEXT,
    turn_error TEXT
);
INSERT INTO session_inputs_moved(seq,session_id,provider_thread,receipt_key,lf_process_id,task_id,wave_id,observed_at,payload,agent_process_id,provider_account,independent,provider_lineage,turn_thread,turn_id,turn_ended_at,turn_status,turn_error)
SELECT seq,session_id,provider_thread,receipt_key,lf_process_id,task_id,wave_id,observed_at,payload,agent_process_id,provider_account,independent,provider_lineage,turn_thread,turn_id,turn_ended_at,turn_status,turn_error FROM session_inputs WHERE kind='captured';
DROP TABLE session_inputs;
ALTER TABLE session_inputs_moved RENAME TO session_inputs;
CREATE INDEX session_event_input ON session_events(session_id,captured_event) WHERE kind='started';
CREATE UNIQUE INDEX session_event_receipt ON session_events(
    session_id, COALESCE(provider_thread,''), COALESCE(provider_turn,''), kind, receipt_key);
CREATE INDEX session_events_captured_event ON session_events(captured_event)
    WHERE captured_event IS NOT NULL;
CREATE INDEX session_events_history ON session_events(session_id,seq);
CREATE INDEX session_events_process ON session_events(lf_process_id, session_id) WHERE lf_process_id IS NOT NULL;
CREATE INDEX session_events_provider_session ON session_events(
    CASE WHEN json_valid(payload) THEN json_extract(payload,'$.evidence.provider_session_id') END)
    WHERE kind='observed' AND instr(receipt_key,':provider-session:')>0;
CREATE INDEX session_events_task ON session_events(task_id) WHERE task_id IS NOT NULL;
CREATE INDEX session_events_turn ON session_events(session_id,provider_thread,provider_turn,seq);
CREATE INDEX session_events_wave ON session_events(wave_id) WHERE wave_id IS NOT NULL;
CREATE INDEX session_input_membership ON session_events(
    session_id, captured_event, CASE WHEN json_valid(payload) THEN CASE WHEN json_extract(payload,'$.source')='manifest.json' AND json_extract(payload,'$.evidence.schema_version')=1 AND json_extract(payload,'$.evidence.artifact_key')=json_extract(payload,'$.input_id') AND receipt_key=json_extract(payload,'$.input_id')||':manifest.json' THEN json_extract(payload,'$.evidence.flow.kind') END END)
    WHERE kind='observed' AND substr(receipt_key,-14)=':manifest.json';
CREATE INDEX session_input_outcome_window ON session_events(observed_at)
    WHERE kind='observed' AND substr(receipt_key,-14) IN (':manifest.json',':terminal.json');
CREATE INDEX session_observation_receipt ON session_events(session_id,receipt_key) WHERE kind='observed';
CREATE INDEX session_process_membership ON session_events(session_id,lf_process_id) WHERE lf_process_id IS NOT NULL;
CREATE INDEX session_provider_transitions ON session_events(session_id, seq)
WHERE kind = 'observed'
    AND (receipt_key GLOB 'provider-transition:*' OR receipt_key GLOB 'agent-session:*');
CREATE INDEX session_turn_events ON session_events(
    session_id, provider_thread, provider_turn, kind, observed_at)
    WHERE kind IN ('started','usage','completed','output');
CREATE INDEX session_turn_window ON session_events(observed_at, kind, session_id, provider_thread, provider_turn)
    WHERE kind IN ('started','usage','completed','output');
CREATE INDEX session_input_caller ON session_inputs(
    CASE WHEN json_valid(payload) THEN json_extract(payload,'$.caller_key') END);
CREATE INDEX session_input_provider_thread ON session_inputs(provider_thread)
    WHERE provider_thread IS NOT NULL;
CREATE INDEX session_input_turn ON session_inputs(session_id,turn_thread,turn_id)
    WHERE turn_id IS NOT NULL;
CREATE INDEX session_input_window ON session_inputs(observed_at);
CREATE INDEX session_input_task ON session_inputs(task_id) WHERE task_id IS NOT NULL;
CREATE INDEX session_input_wave ON session_inputs(wave_id) WHERE wave_id IS NOT NULL;
CREATE INDEX session_input_session ON session_inputs(session_id,seq);
CREATE INDEX session_input_process ON session_inputs(lf_process_id,session_id) WHERE lf_process_id IS NOT NULL;
CREATE TRIGGER canonical_session_events_insert BEFORE INSERT ON session_events
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: session_events') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.lf_process_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.wave_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.agent_process_id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'session' AS domain,NEW.session_id AS original
UNION ALL
SELECT CASE WHEN path='$.flow_id' AND json_extract(doc,'$.type') IN ('legacy_flow','legacy_flow_review') THEN 'uuid' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.payload AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.payload) THEN NEW.payload END) WHERE type='text')
),decoded AS MATERIALIZED (
 SELECT domain,original,CASE
 WHEN domain IN ('uuid','label','session') THEN original
 WHEN domain='task_or_uuid' AND lower(substr(original,1,5))='task_' THEN substr(original,6)
 WHEN domain='project_or_uuid' AND lower(substr(original,1,5))='proj_' THEN substr(original,6)
 WHEN domain IN ('task_or_uuid','project_or_uuid') THEN original
 WHEN lower(substr(original,1,length(domain)))=domain THEN substr(original,length(domain)+1)
 END AS suffix FROM incoming
), uuids AS MATERIALIZED (
 SELECT *,CASE WHEN length(suffix)=38 AND substr(suffix,1,1)='{' AND substr(suffix,-1)='}' THEN substr(suffix,2,36)
 WHEN length(suffix)=45 AND lower(substr(suffix,1,9))='urn:uuid:' THEN substr(suffix,10) ELSE suffix END AS uuid FROM decoded
)
 SELECT original,CASE
 WHEN domain='session' THEN CASE WHEN (length(original)=32 AND original NOT GLOB '*[^0-9a-fA-F]*') OR
 (length(original)=40 AND lower(substr(original,1,8))='session_' AND substr(original,9) NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original) ELSE original END
 WHEN domain='label' THEN CASE WHEN lower(substr(original,1,3))='lf-' AND length(original)>3 AND substr(original,4) NOT GLOB '*[^0-9a-fA-F]*' THEN lower(original)
 WHEN instr(original,'-')>1 AND substr(original,1,instr(original,'-')-1) NOT GLOB '*[^a-zA-Z0-9]*' AND length(substr(original,instr(original,'-')+1))>0 AND substr(original,instr(original,'-')+1) NOT GLOB '*[^0-9]*' THEN upper(original) ELSE original END
 WHEN (length(suffix)=32 AND suffix NOT GLOB '*[^0-9a-fA-F]*') OR (length(uuid)=36 AND substr(uuid,9,1)='-' AND substr(uuid,14,1)='-' AND substr(uuid,19,1)='-' AND substr(uuid,24,1)='-' AND length(replace(uuid,'-',''))=32 AND replace(uuid,'-','') NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original)
 ELSE original END AS canonical FROM uuids WHERE domain IS NOT NULL
 ) WHERE original IS NOT canonical;
END;
CREATE TRIGGER canonical_session_events_update BEFORE UPDATE OF lf_process_id,wave_id,agent_process_id,task_id,session_id,payload ON session_events
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: session_events') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.lf_process_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.wave_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.agent_process_id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'session' AS domain,NEW.session_id AS original
UNION ALL
SELECT CASE WHEN path='$.flow_id' AND json_extract(doc,'$.type') IN ('legacy_flow','legacy_flow_review') THEN 'uuid' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.payload AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.payload) THEN NEW.payload END) WHERE type='text')
),decoded AS MATERIALIZED (
 SELECT domain,original,CASE
 WHEN domain IN ('uuid','label','session') THEN original
 WHEN domain='task_or_uuid' AND lower(substr(original,1,5))='task_' THEN substr(original,6)
 WHEN domain='project_or_uuid' AND lower(substr(original,1,5))='proj_' THEN substr(original,6)
 WHEN domain IN ('task_or_uuid','project_or_uuid') THEN original
 WHEN lower(substr(original,1,length(domain)))=domain THEN substr(original,length(domain)+1)
 END AS suffix FROM incoming
), uuids AS MATERIALIZED (
 SELECT *,CASE WHEN length(suffix)=38 AND substr(suffix,1,1)='{' AND substr(suffix,-1)='}' THEN substr(suffix,2,36)
 WHEN length(suffix)=45 AND lower(substr(suffix,1,9))='urn:uuid:' THEN substr(suffix,10) ELSE suffix END AS uuid FROM decoded
)
 SELECT original,CASE
 WHEN domain='session' THEN CASE WHEN (length(original)=32 AND original NOT GLOB '*[^0-9a-fA-F]*') OR
 (length(original)=40 AND lower(substr(original,1,8))='session_' AND substr(original,9) NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original) ELSE original END
 WHEN domain='label' THEN CASE WHEN lower(substr(original,1,3))='lf-' AND length(original)>3 AND substr(original,4) NOT GLOB '*[^0-9a-fA-F]*' THEN lower(original)
 WHEN instr(original,'-')>1 AND substr(original,1,instr(original,'-')-1) NOT GLOB '*[^a-zA-Z0-9]*' AND length(substr(original,instr(original,'-')+1))>0 AND substr(original,instr(original,'-')+1) NOT GLOB '*[^0-9]*' THEN upper(original) ELSE original END
 WHEN (length(suffix)=32 AND suffix NOT GLOB '*[^0-9a-fA-F]*') OR (length(uuid)=36 AND substr(uuid,9,1)='-' AND substr(uuid,14,1)='-' AND substr(uuid,19,1)='-' AND substr(uuid,24,1)='-' AND length(replace(uuid,'-',''))=32 AND replace(uuid,'-','') NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original)
 ELSE original END AS canonical FROM uuids WHERE domain IS NOT NULL
 ) WHERE original IS NOT canonical;
END;
CREATE TRIGGER session_event_export_insert AFTER INSERT ON session_events BEGIN
    INSERT INTO session_export_changes(session_id) VALUES(NEW.session_id)
        ON CONFLICT(session_id) DO UPDATE SET position=(SELECT MAX(position)+1 FROM session_export_changes);
END;
CREATE TRIGGER session_event_export_update AFTER UPDATE ON session_events BEGIN
    INSERT INTO session_export_changes(session_id) VALUES(NEW.session_id)
        ON CONFLICT(session_id) DO UPDATE SET position=(SELECT MAX(position)+1 FROM session_export_changes);
END;
CREATE TRIGGER store_revision_session_events_insert AFTER INSERT ON session_events
WHEN NEW.kind != 'usage'
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'sessions';
END;
CREATE TRIGGER store_revision_session_events_update AFTER UPDATE ON session_events
WHEN NEW.kind != 'usage' OR OLD.kind != 'usage'
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'sessions';
END;
CREATE TRIGGER store_revision_session_events_delete AFTER DELETE ON session_events
WHEN OLD.kind != 'usage'
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'sessions';
END;
CREATE TRIGGER task_update_session_events_insert AFTER INSERT ON session_events
WHEN EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=NEW.lf_process_id)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER task_update_session_events_update AFTER UPDATE ON session_events
WHEN EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=OLD.lf_process_id)
    OR EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=NEW.lf_process_id)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER task_update_session_events_delete AFTER DELETE ON session_events
WHEN EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=OLD.lf_process_id)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER canonical_session_inputs_insert BEFORE INSERT ON session_inputs
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: session_inputs') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.lf_process_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.wave_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.agent_process_id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'session' AS domain,NEW.session_id AS original
UNION ALL
SELECT CASE WHEN path='$.flow_id' AND json_extract(doc,'$.type') IN ('legacy_flow','legacy_flow_review') THEN 'uuid' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.payload AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.payload) THEN NEW.payload END) WHERE type='text')
),decoded AS MATERIALIZED (
 SELECT domain,original,CASE
 WHEN domain IN ('uuid','label','session') THEN original
 WHEN domain='task_or_uuid' AND lower(substr(original,1,5))='task_' THEN substr(original,6)
 WHEN domain='project_or_uuid' AND lower(substr(original,1,5))='proj_' THEN substr(original,6)
 WHEN domain IN ('task_or_uuid','project_or_uuid') THEN original
 WHEN lower(substr(original,1,length(domain)))=domain THEN substr(original,length(domain)+1)
 END AS suffix FROM incoming
), uuids AS MATERIALIZED (
 SELECT *,CASE WHEN length(suffix)=38 AND substr(suffix,1,1)='{' AND substr(suffix,-1)='}' THEN substr(suffix,2,36)
 WHEN length(suffix)=45 AND lower(substr(suffix,1,9))='urn:uuid:' THEN substr(suffix,10) ELSE suffix END AS uuid FROM decoded
)
 SELECT original,CASE
 WHEN domain='session' THEN CASE WHEN (length(original)=32 AND original NOT GLOB '*[^0-9a-fA-F]*') OR
 (length(original)=40 AND lower(substr(original,1,8))='session_' AND substr(original,9) NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original) ELSE original END
 WHEN domain='label' THEN CASE WHEN lower(substr(original,1,3))='lf-' AND length(original)>3 AND substr(original,4) NOT GLOB '*[^0-9a-fA-F]*' THEN lower(original)
 WHEN instr(original,'-')>1 AND substr(original,1,instr(original,'-')-1) NOT GLOB '*[^a-zA-Z0-9]*' AND length(substr(original,instr(original,'-')+1))>0 AND substr(original,instr(original,'-')+1) NOT GLOB '*[^0-9]*' THEN upper(original) ELSE original END
 WHEN (length(suffix)=32 AND suffix NOT GLOB '*[^0-9a-fA-F]*') OR (length(uuid)=36 AND substr(uuid,9,1)='-' AND substr(uuid,14,1)='-' AND substr(uuid,19,1)='-' AND substr(uuid,24,1)='-' AND length(replace(uuid,'-',''))=32 AND replace(uuid,'-','') NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original)
 ELSE original END AS canonical FROM uuids WHERE domain IS NOT NULL
 ) WHERE original IS NOT canonical;
END;
CREATE TRIGGER canonical_session_inputs_update BEFORE UPDATE OF lf_process_id,wave_id,agent_process_id,task_id,session_id,payload ON session_inputs
BEGIN
 SELECT RAISE(ABORT,'canonical identity required: session_inputs') FROM (
 WITH incoming AS (
SELECT 'uuid' AS domain,NEW.lf_process_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.wave_id AS original
UNION ALL
SELECT 'uuid' AS domain,NEW.agent_process_id AS original
UNION ALL
SELECT 'task_' AS domain,NEW.task_id AS original
UNION ALL
SELECT 'session' AS domain,NEW.session_id AS original
UNION ALL
SELECT CASE WHEN path='$.flow_id' AND json_extract(doc,'$.type') IN ('legacy_flow','legacy_flow_review') THEN 'uuid' END AS domain,atom AS original FROM (
 SELECT replace(fullkey,'"','') AS path,replace(path,'"','') AS parent,key,atom,NEW.payload AS doc
 FROM json_tree(CASE WHEN json_valid(NEW.payload) THEN NEW.payload END) WHERE type='text')
),decoded AS MATERIALIZED (
 SELECT domain,original,CASE
 WHEN domain IN ('uuid','label','session') THEN original
 WHEN domain='task_or_uuid' AND lower(substr(original,1,5))='task_' THEN substr(original,6)
 WHEN domain='project_or_uuid' AND lower(substr(original,1,5))='proj_' THEN substr(original,6)
 WHEN domain IN ('task_or_uuid','project_or_uuid') THEN original
 WHEN lower(substr(original,1,length(domain)))=domain THEN substr(original,length(domain)+1)
 END AS suffix FROM incoming
), uuids AS MATERIALIZED (
 SELECT *,CASE WHEN length(suffix)=38 AND substr(suffix,1,1)='{' AND substr(suffix,-1)='}' THEN substr(suffix,2,36)
 WHEN length(suffix)=45 AND lower(substr(suffix,1,9))='urn:uuid:' THEN substr(suffix,10) ELSE suffix END AS uuid FROM decoded
)
 SELECT original,CASE
 WHEN domain='session' THEN CASE WHEN (length(original)=32 AND original NOT GLOB '*[^0-9a-fA-F]*') OR
 (length(original)=40 AND lower(substr(original,1,8))='session_' AND substr(original,9) NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original) ELSE original END
 WHEN domain='label' THEN CASE WHEN lower(substr(original,1,3))='lf-' AND length(original)>3 AND substr(original,4) NOT GLOB '*[^0-9a-fA-F]*' THEN lower(original)
 WHEN instr(original,'-')>1 AND substr(original,1,instr(original,'-')-1) NOT GLOB '*[^a-zA-Z0-9]*' AND length(substr(original,instr(original,'-')+1))>0 AND substr(original,instr(original,'-')+1) NOT GLOB '*[^0-9]*' THEN upper(original) ELSE original END
 WHEN (length(suffix)=32 AND suffix NOT GLOB '*[^0-9a-fA-F]*') OR (length(uuid)=36 AND substr(uuid,9,1)='-' AND substr(uuid,14,1)='-' AND substr(uuid,19,1)='-' AND substr(uuid,24,1)='-' AND length(replace(uuid,'-',''))=32 AND replace(uuid,'-','') NOT GLOB '*[^0-9a-fA-F]*') THEN lower(original)
 ELSE original END AS canonical FROM uuids WHERE domain IS NOT NULL
 ) WHERE original IS NOT canonical;
END;
CREATE TRIGGER session_input_export_insert AFTER INSERT ON session_inputs BEGIN
    INSERT INTO session_export_changes(session_id) VALUES(NEW.session_id)
        ON CONFLICT(session_id) DO UPDATE SET position=(SELECT MAX(position)+1 FROM session_export_changes);
END;
CREATE TRIGGER session_input_export_update AFTER UPDATE ON session_inputs BEGIN
    INSERT INTO session_export_changes(session_id) VALUES(NEW.session_id)
        ON CONFLICT(session_id) DO UPDATE SET position=(SELECT MAX(position)+1 FROM session_export_changes);
END;
CREATE TRIGGER store_revision_session_inputs_insert AFTER INSERT ON session_inputs
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'sessions';
END;
CREATE TRIGGER store_revision_session_inputs_update AFTER UPDATE ON session_inputs
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'sessions';
END;
CREATE TRIGGER store_revision_session_inputs_delete AFTER DELETE ON session_inputs
BEGIN
    UPDATE store_revisions SET revision = revision + 1 WHERE domain = 'sessions';
END;
CREATE TRIGGER task_update_session_inputs_insert AFTER INSERT ON session_inputs
WHEN EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=NEW.lf_process_id)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER task_update_session_inputs_update AFTER UPDATE ON session_inputs
WHEN EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=OLD.lf_process_id)
    OR EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=NEW.lf_process_id)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
CREATE TRIGGER task_update_session_inputs_delete AFTER DELETE ON session_inputs
WHEN EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=OLD.lf_process_id)
BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='task_updates';
END;
-- What a Session was asked never changes; only where it resumed and how its turn ended.
CREATE TRIGGER preserve_input_delete BEFORE DELETE ON session_inputs
BEGIN SELECT RAISE(ABORT,'Session inputs must be retained'); END;
CREATE TRIGGER preserve_input_update BEFORE UPDATE ON session_inputs
WHEN NEW.seq IS NOT OLD.seq OR NEW.session_id IS NOT OLD.session_id
    OR NEW.receipt_key IS NOT OLD.receipt_key OR NEW.lf_process_id IS NOT OLD.lf_process_id
    OR NEW.task_id IS NOT OLD.task_id OR NEW.wave_id IS NOT OLD.wave_id
    OR NEW.observed_at IS NOT OLD.observed_at OR NEW.payload IS NOT OLD.payload
    OR NEW.agent_process_id IS NOT OLD.agent_process_id
BEGIN SELECT RAISE(ABORT,'Session inputs are immutable'); END;
CREATE TRIGGER validate_session_capture BEFORE UPDATE OF current_capture ON agent_sessions
WHEN NEW.current_capture IS NOT NULL AND NOT EXISTS(SELECT 1 FROM session_inputs WHERE seq=NEW.current_capture AND session_id=NEW.id)
BEGIN SELECT RAISE(ABORT,'Captured event belongs to another Session'); END;
CREATE TRIGGER validate_session_capture_insert BEFORE INSERT ON agent_sessions
WHEN NEW.current_capture IS NOT NULL AND NOT EXISTS(SELECT 1 FROM session_inputs WHERE seq=NEW.current_capture AND session_id=NEW.id)
BEGIN SELECT RAISE(ABORT,'Captured event belongs to another Session'); END;
-- Copies of another Machine's inputs keep their own key space.
UPDATE machine_records SET key='input:'||key
WHERE kind='session_event' AND json_extract(row,'$.kind')='captured';

-- A steer is retracted only before any Session claimed it, and an after-turn
-- steer waits for its reader's turn to end instead of a mid-turn hook.
ALTER TABLE steers ADD COLUMN retracted_at INTEGER;
ALTER TABLE steers ADD COLUMN delivery_mode TEXT NOT NULL DEFAULT 'immediate'
    CHECK(delivery_mode IN ('immediate','after_turn'));
CREATE TRIGGER steer_retracted_before_claim BEFORE UPDATE OF retracted_at ON steers
WHEN NEW.retracted_at IS NOT OLD.retracted_at
    AND (OLD.retracted_at IS NOT NULL
         OR EXISTS(SELECT 1 FROM steer_delivered WHERE steer_id=NEW.id))
BEGIN SELECT RAISE(ABORT,'Steer was already claimed or retracted'); END;
CREATE TRIGGER steer_claim_after_retraction BEFORE INSERT ON steer_delivered
WHEN EXISTS(SELECT 1 FROM steers WHERE id=NEW.steer_id AND retracted_at IS NOT NULL)
BEGIN SELECT RAISE(ABORT,'Steer was retracted'); END;

-- leaving: task_moves LOO-1274
-- A Work's move between Machines, named by its move ID. The source keeps the
-- packet it sent until the target's arrival receipt names that same move, so
-- a receipt for an older move never settles a newer one.
CREATE TABLE work_moves (
    id INTEGER PRIMARY KEY,
    move_id TEXT NOT NULL UNIQUE,
    work_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    from_machine_id TEXT NOT NULL,
    to_machine_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('checked', 'leaving', 'sent', 'arrived')),
    -- When the move was checked or began; when it arrived, once arrived.
    at INTEGER NOT NULL,
    -- The ownership entry claiming the Work for the target, until it arrives.
    claim_id TEXT,
    -- The Graph the move stopped, while leaving.
    stopped TEXT CHECK (stopped IS NULL OR json_valid(stopped)),
    -- The move as sent, while it has not arrived.
    packet_json TEXT CHECK (packet_json IS NULL OR json_valid(packet_json)),
    -- The target's receipt for this move. An arrived move ended by the Work
    -- arriving here under another move has none.
    arrival_receipt_json TEXT CHECK (arrival_receipt_json IS NULL OR json_valid(arrival_receipt_json)),
    CHECK ((state IN ('leaving', 'sent')) = (claim_id IS NOT NULL)),
    CHECK (state = 'leaving' OR stopped IS NULL),
    CHECK ((state = 'sent') = (packet_json IS NOT NULL)),
    CHECK (state = 'arrived' OR arrival_receipt_json IS NULL)
) STRICT;
CREATE INDEX work_moves_work ON work_moves(work_id, id);

INSERT INTO work_moves(id,move_id,work_id,from_machine_id,to_machine_id,state,at,claim_id,stopped,packet_json,arrival_receipt_json)
SELECT id,'move_'||lower(hex(randomblob(16))),task_id,from_machine_id,to_machine_id,state,at,claim_id,stopped,payload,NULL
FROM task_moves;
UPDATE work_moves SET packet_json=json_set(packet_json,'$.task.move_id',move_id)
WHERE packet_json IS NOT NULL AND json_type(packet_json,'$.task')='object';
UPDATE work_moves SET arrival_receipt_json=json_object(
    'move_id',move_id,'work_id',work_id,'from_machine_id',from_machine_id,
    'to_machine_id',to_machine_id,'at',at)
WHERE state='arrived';

CREATE TRIGGER store_revision_work_moves_insert AFTER INSERT ON work_moves
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_moves_update AFTER UPDATE ON work_moves
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
CREATE TRIGGER store_revision_work_moves_delete AFTER DELETE ON work_moves
BEGIN UPDATE store_revisions SET revision=revision+1 WHERE domain='planning'; END;
