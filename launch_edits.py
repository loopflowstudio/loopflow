from pathlib import Path
def edit(path,*changes):
    p=Path('rust')/path
    s=p.read_text()
    for old,new in changes:
        assert old in s, old
        s=s.replace(old,new,1)
    p.write_text(s)
h='loopflow-execution/src/harness/'
edit('loopflow-harness/src/antigravity.rs',('"ANTIGRAVITY_CONVERSATION_ID",','"ANTIGRAVITY_CONVERSATION_ID",\n            "ANTIGRAVITY_ROOT_CONVERSATION_ID",'))
edit('loopflow-storage/src/sqlite/steers.rs',('use loopflow_model::id::{SteerId','use loopflow_model::id::{AgentProcessId, SteerId'),('impl SqliteStore {','''const AGY_SERVER_ATTACHED: &str = "s.provider='agy' AND s.provider_thread IS NOT NULL
    AND CASE WHEN json_valid(s.agent_command) THEN json_extract(s.agent_command,'$[1]')='--server' ELSE 0 END";

impl SqliteStore {
    /// A daemon tool names only its root conversation. Never guess between
    /// two live launches attached to the same conversation.
    pub fn antigravity_server_agent(&self, thread: &str) -> StoreResult<Option<AgentProcessId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(&format!(
            "SELECT s.agent_process_id FROM agent_sessions s
             WHERE s.provider_thread=?1 AND s.agent_process_id IS NOT NULL
               AND s.agent_ended_at IS NULL AND {AGY_SERVER_ATTACHED} LIMIT 2"
        ))?;
        let mut rows = query.query([thread])?;
        let first = rows.next()?.map(|row| row.get(0)).transpose()?;
        Ok(first.filter(|_| false))
    }
'''.replace('Ok(first.filter(|_| false))','Ok(if rows.next()?.is_none() { first } else { None })')))
edit('loopflow-execution/src/journal/mod.rs',('/// Own the actual CLI return, without opening a store before command admission.', '/// Own the actual CLI return. A shared Antigravity tool needs a read-only\n/// caller lookup before command admission.'),('    let result = run();\n    crate::agent::wait_for_interrupt_cleanup();','''    if let Err(error) = crate::harness::antigravity::server::restore_tool_environment() {
        warn!(%error, "could not recover Antigravity tool caller");
    }
    let result = run();
    crate::agent::wait_for_interrupt_cleanup();'''))
edit(h+'antigravity.rs',('use std::io::Write;', 'pub(crate) mod server;\n\nuse std::io::Write;'),
('options(config, &cwd, thread, self.kind)?','options(config, &cwd, thread, self.kind, None)?'),
('    kind: LaunchKind,\n) -> Result<Vec<String>>','    kind: LaunchKind,\n    interactive: Option<&Recording>,\n) -> Result<Vec<String>>'),
('launch_folder(config, cwd, kind)?','launch_folder(config, cwd, kind, interactive)?'),
('fn launch_folder(config: &AgentConfig, cwd: &Path, kind: LaunchKind)', 'fn launch_folder(config: &AgentConfig, cwd: &Path, kind: LaunchKind, interactive: Option<&Recording>)'),
('''    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let folder = tempfile::Builder::new()
        .prefix(&format!("{stamp}-"))
        .suffix("-agy")
        .tempdir_in(&prompts)?
        .keep();''','''    // The server remembers every --add-dir on a conversation. Resuming
    // must replace the hooks there, or it will run both generations.
    let folder = if let Some(owner) = interactive {
        prompts.join(format!("session-{}-agy", owner.session))
    } else {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        tempfile::Builder::new()
            .prefix(&format!("{stamp}-"))
            .suffix("-agy")
            .tempdir_in(&prompts)?
            .keep()
    };'''),
('''    std::fs::create_dir(&agents)?;
    if let Some(instructions) = instructions {
        std::fs::write(agents.join("AGENTS.md"), instructions)?;
    }
    if let Some(context) = context {
        let script = folder.join("hook.sh");
        std::fs::write(&script, hook_script(context)?)?;
        let hooks = hooks(&script, kind);
        std::fs::write(agents.join("hooks.json"), serde_json::to_vec(&hooks)?)?;
    }''','''    std::fs::create_dir_all(&agents)?;
    let replace = |path: &Path, bytes: Option<&[u8]>| -> Result<()> {
        if let Some(bytes) = bytes {
            let mut file = tempfile::NamedTempFile::new_in(path.parent().expect("launch folder"))?;
            file.write_all(bytes)?;
            file.persist(path)?;
        } else if path.try_exists()? {
            std::fs::remove_file(path)?;
        }
        Ok(())
    };
    replace(&agents.join("AGENTS.md"), instructions.map(String::as_bytes))?;
    let script = folder.join("hook.sh");
    let declarations = if let Some(context) = context {
        let env = interactive.map(|owner| server::environment_path(&context.home, &owner.attachment.agent_process_id));
        replace(&script, Some(hook_script(context, env.as_deref())?.as_bytes()))?;
        Some(serde_json::to_vec(&hooks(&script, kind))?)
    } else {
        None
    };
    replace(&agents.join("hooks.json"), declarations.as_deref())?;'''.replace('instructions.map(String::as_bytes)','instructions.as_deref().map(str::as_bytes)')),
('fn hook_script(context: &crate::context_block::ContextDelivery) -> Result<String> {','''fn hook_script(context: &crate::context_block::ContextDelivery, env: Option<&Path>) -> Result<String> {
    let setup = env.map(|path| {
        let path = crate::os_process::shell_escape(&path.to_string_lossy());
        format!("if [ -r {path} ]; then . {path}; fi\\n")
    }).unwrap_or_default();'''),
('r#"payload=$(cat)','r#"{setup}payload=$(cat)'),
('            client.thread.as_ref(),\n            launch.kind,','            client.thread.as_ref(),\n            launch.kind,\n            Some(launch.recording),'),
('        client.launch.args(args);','''        if launch.kind.mode() == super::Mode::Interactive && server::start(&client.launch) {
            client.launch.argv.push("--server".into());
        }
        client.launch.args(args);'''),
('super::hook_script(&context).unwrap()', 'super::hook_script(&context, None).unwrap()'),
('fn a_terminal_starts_the_prompt_and_resumes_by_conversation() {\n        let ledger = crate::journal::TestLedgerGuard::new();','fn a_terminal_starts_the_prompt_and_resumes_by_conversation() {\n        let ledger = crate::journal::TestLedgerGuard::new();\n        let _path = stand_in(ledger.home());'),
('fn a_terminal_in_a_worktree_lf_created_is_trusted_for_that_session() {\n        let ledger = crate::journal::TestLedgerGuard::new();','fn a_terminal_in_a_worktree_lf_created_is_trusted_for_that_session() {\n        let ledger = crate::journal::TestLedgerGuard::new();\n        let _path = stand_in(ledger.home());'))
edit(h+'native_session.rs',('                self.launch.env(name, value);\n            }','''                self.launch.env(name, value);
            }
            if launch.harness.kind() == loopflow_harness::HarnessKind::Antigravity
                && self.launch.argv.get(1).is_some_and(|arg| arg == "--server")
            {
                super::antigravity::server::write_environment(home, launch, &self.launch)?;
            }'''),
('        client.configure_context(&launch, &context.home)?;\n        if client.launch.executable()', '        if client.launch.executable()'),
('        let (leave, detach) = crate::transport::return_lines', '        client.configure_context(&launch, &context.home)?;\n        let (leave, detach) = crate::transport::return_lines'),
('    pub(crate) fn failed(&self) {','''    pub(crate) fn failed(&self) {
        self.exit.remove_launch_environment();'''),
('    client.configure_context(launch, home)?;','''    client.configure_context(launch, home)?;
    // Direct launches own the child's lifetime here. A held launch hands
    // cleanup to its persisted exit receipt instead.
    let _environment = (launch.harness.kind() == loopflow_harness::HarnessKind::Antigravity)
        .then(|| tempfile::TempPath::try_from_path(super::antigravity::server::environment_path(
            home, &attachment.attachment.agent_process_id,
        ))).transpose()?;'''))
edit(h+'exit.rs', ('#[derive(Debug, Clone)]\npub struct Settled', '''impl ExitSettlement {
    pub(super) fn remove_launch_environment(&self) {
        if self.provider == "agy" {
            super::antigravity::server::remove_environment(
                &crate::store::lf_home_dir(), &self.attachment.agent_process_id,
            );
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settled'''),('    let owner: Option<Recording> = match open_store()', '    exit.remove_launch_environment();\n    let owner: Option<Recording> = match open_store()'),('    let Some(current) = store.session_attachment(&exit.session)?', '    exit.remove_launch_environment();\n    let Some(current) = store.session_attachment(&exit.session)?'))
edit('loopflow-execution/tests/support/agy_cli.py', ('def main():\n', '''def main():
    if sys.argv[1:3] == ["server", "start"]:
        if not (HOME / "agy-server-mode").exists():
            sys.exit(1)
        _write_atomic(HOME / "agy-server-env.json", json.dumps(sorted(os.environ)))
        sys.exit(0)
'''))
edit('loopflow/tests/transport_tests.rs',('''if [ "$1" = --version ]; then printf '1.5.13\\n'; exit; fi
printf''','''if [ "$1" = --version ]; then printf '1.5.13\\n'; exit; fi
if [ "$1" = server ]; then exec python3 "$HOME/bin/agy_fixture.py" "$@"; fi
printf'''))
