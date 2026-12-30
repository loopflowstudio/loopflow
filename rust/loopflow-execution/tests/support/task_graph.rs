//! Running step and held provider fixtures shared by Graph and Task lifecycle checks.
use std::fs;
use std::path::Path;
use std::process::Command;

/// A live Codex step alongside the Task's Pi conversation. Both use the test
/// process as their agent. Returns its start time for liveness checks.
pub fn live_codex_step(
    store: &loopflow_storage::sqlite::SqliteStore,
    task: &loopflow_model::durable::TaskId,
    repo: &Path,
) -> i64 {
    use loopflow::task_graph::CapturedGraph;
    use loopflow_model::id::LfProcessId;

    let conn = rusqlite::Connection::open(store.path().unwrap()).unwrap();
    let graph = CapturedGraph::compile_inline("- implement", repo).unwrap();
    let cursor = graph.find("start").unwrap().cursor();
    let pid = std::process::id();
    let started = loopflow::process::os_process::process_started_at(pid)
        .unwrap()
        .unwrap();
    for id in ["conversation", "step"] {
        store.test_session(id, &loopflow_storage::session_record::new_artifact_key());
        loopflow_storage::test_fixture::attach_steer_session(store, id, id, started);
    }
    let carrier = LfProcessId::new();
    let attempt = LfProcessId::new();
    conn.execute_batch(&format!(
        "UPDATE agent_sessions SET task_id='{task}',provider='pi' WHERE id IN ('conversation','step');
         UPDATE agent_sessions SET provider='codex',model='gpt-6.2-sol' WHERE id='step';
         INSERT INTO task_primary_sessions(task_id,session_id) VALUES('{task}','conversation');
         INSERT INTO runs(task_id,graph,step,updated_at,run_start,lf_process_id,run_pid,run_os_started_at)
         VALUES('{task}','{}','implement',1,'{}','{carrier}',{pid},{started});
         INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,started_at)
         SELECT '{attempt}',run_id,'fixture','{{}}',1 FROM runs WHERE task_id='{task}';
         INSERT INTO run_steps(run_id,graph_lf_process_id,lf_process_id,node,iterations,session_id,started_at)
         SELECT run_id,'{attempt}','{}',0,'[]','step',1 FROM runs WHERE task_id='{task}';",
        serde_json::to_string(&graph).unwrap().replace('\'', "''"),
        serde_json::to_string(&cursor).unwrap(),
        LfProcessId::new(),
    )).unwrap();
    started
}

/// A Claude stand-in that announces `ready` in LF_HOME, then waits there for
/// `release` before it answers. While `hold-turn` is there it writes `holding`
/// and keeps its turn open.
pub fn holding_claude() -> String {
    super::claude_stand_in(HOLDING_CLAUDE)
}

const HOLDING_CLAUDE: &str = r#"#!/usr/bin/python3
import json, os, subprocess, sys, time
if '--version' in sys.argv:
    print('fixture')
    sys.exit(0)
home = os.environ['LF_HOME']
streamed = '--input-format' in sys.argv
message = json.loads(sys.stdin.readline()) if streamed else None
thread = message['uuid'] if streamed else 'stand-in'
with open(os.path.join(home, 'ready'), 'w') as ready:
    ready.write('ready')
if streamed:
    with open(os.path.join(home, 'stream-ready'), 'w') as ready:
        ready.write('ready')
# A fixture that left `tool_turn.py` gets the hooks lf declared, run around a tool.
turn = os.path.join(home, 'tool_turn.py')
if streamed and '--settings' in sys.argv and os.path.exists(turn):
    hooks = json.load(open(sys.argv[sys.argv.index('--settings') + 1]))['hooks']
    subprocess.run([sys.executable, turn, thread, json.dumps(hooks)], check=True)
# A fixture that left `hold-turn` holds a headless turn open until it is removed.
if streamed and os.path.exists(os.path.join(home, 'hold-turn')):
    # Claude echoes the request and names its conversation before it works.
    print(json.dumps(message | {'session_id': thread}), flush=True)
    print(json.dumps({'type': 'system', 'subtype': 'init', 'session_id': thread}), flush=True)
    with open(os.path.join(home, 'holding'), 'w') as holding:
        holding.write('stand-in')
    while os.path.exists(os.path.join(home, 'hold-turn')):
        time.sleep(0.02)
while not os.path.exists(os.path.join(home, 'release')):
    if not os.path.isdir(home):
        sys.exit(0)
    time.sleep(0.02)
if not streamed:
    sys.exit(0)
message['session_id'] = thread
print(json.dumps(message), flush=True)
print(json.dumps({'type': 'system', 'subtype': 'init', 'session_id': thread}), flush=True)
if os.path.exists(os.path.join(home, 'ask-question')):
    question = {'name': 'AskUserQuestion', 'type': 'tool_use', 'id': 'question',
                'input': {'questions': [{'question': 'Use the fixture?', 'header': 'Fixture', 'options': [
                    {'label': 'Yes', 'description': 'Use it'}, {'label': 'No', 'description': 'Skip it'}],
                    'multiSelect': False}]}}
    print(json.dumps({'type': 'assistant', 'message': {'content': [question]}}), flush=True)
    sys.stdin.read()
    sys.exit(0)
keep_claude_turn(message, 'Held.')
print(json.dumps({'type': 'assistant', 'message': {'content': [{'type': 'text', 'text': 'Held.'}]}}), flush=True)
print(json.dumps({'type': 'result', 'uuid': 'stand-in-result', 'session_id': thread, 'subtype': 'success', 'is_error': False, 'result': 'Held.'}), flush=True)
for line in sys.stdin:
    pass
"#;

/// Give the held worker a reparented build and a detached service. Dropping
/// the writer releases both, including after a failed assertion.
pub fn hold_build_jobs(home: &Path) -> fs::File {
    let pipe = home.join("build-input");
    assert!(Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap()
        .success());
    // Closing the test's writer releases the job even if an assertion fails.
    let writer = fs::File::options()
        .read(true)
        .write(true)
        .open(&pipe)
        .unwrap();
    fs::write(home.join("release"), "").unwrap();
    fs::write(home.join("hold-turn"), "").unwrap();
    fs::write(
        home.join("tool_turn.py"),
        r#"import os, signal, subprocess
from pathlib import Path
home = Path(os.environ['LF_HOME'])
# Both processes ignore TERM and stay alive until the test closes its writer.
signal.signal(signal.SIGTERM, signal.SIG_IGN)
with (home / 'build-input').open('rb') as pipe:
    def start(**group):
        return subprocess.Popen(['/bin/cat'], stdin=pipe, stdout=subprocess.DEVNULL,
                                stderr=subprocess.DEVNULL, **group).pid
    (home / 'build').write_text(str(start(preexec_fn=os.setpgrp)))
    (home / 'daemon').write_text(str(start(start_new_session=True)))
"#,
    )
    .unwrap();

    writer
}

/// Read the identity the tool recorded before the provider announced its held turn.
pub fn worker_job(home: &Path, name: &str) -> crate::process::OsProcess {
    let pid = fs::read_to_string(home.join(name))
        .unwrap()
        .parse()
        .unwrap();
    crate::process::OsProcess::read(pid).unwrap().unwrap()
}
