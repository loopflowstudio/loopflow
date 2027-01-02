//! Stable provider hook declarations and separately saved launch context. No user files
//! or host hook trust decisions are replaced; Claude folder trust is granted only by
//! `claude_trust`, for lf-created worktrees. Saved sources survive driver replacement.
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::context_block::ContextDelivery;
use crate::harness::LaunchKind;
use crate::prompt::write_prompt_log;

/// Chats and managed launches accept messages through Claude's inbox so the Machine
/// server can wake idle conversations.
pub(crate) fn claude_args(context: &ContextDelivery, kind: LaunchKind) -> Result<Vec<String>> {
    claude_args_in(context, kind, || {
        crate::transcript::native_home(crate::provider_auth::Provider::Claude)
    })
}

pub(crate) fn claude_args_in(
    context: &ContextDelivery,
    kind: LaunchKind,
    home: impl FnOnce() -> PathBuf,
) -> Result<Vec<String>> {
    let mut hooks = context.hook_settings(kind)?;
    hooks["PostToolUseFailure"] = hooks["PostToolUse"].clone();
    let mut settings = json!({"hooks": hooks});
    if kind.reports_turns() {
        // The Machine server wakes an idle conversation with steers and Task
        // updates through Claude's cross-session inbox. lf runs in no
        // permission mode it could attest, and a session that bypasses
        // prompts holds such a message for review unless it accepts peers.
        settings["crossSessionInbound"] = json!("accept");
    }
    if kind == LaunchKind::WorkSession {
        settings["statusLine"] = step_status_line(&context.repo, &home());
    }
    let bytes = serde_json::to_vec(&settings)?;
    let path = save_hook(&context.home, "claude", "json", &bytes)?;
    Ok(vec!["--settings".into(), path.display().to_string()])
}

/// A work session's status line: the person's own, unchanged, then the Task's
/// newest step line from the file the Machine server keeps for this provider
/// process. A missing file adds nothing; Claude reruns it every 10 s.
fn step_status_line(repo: &Path, home: &Path) -> Value {
    let own = person_status_line(repo, home);
    let step = format!(
        "f=\"${}\"; [ -s \"$f\" ] && cat \"$f\"; true",
        crate::steer::STEP_LINE_ENV
    );
    // Trailing newlines go so the step line starts the next row, never a blank one.
    let command = match own.as_ref().and_then(|own| own["command"].as_str()) {
        Some(command) => {
            format!("o=$(\n{command}\n); [ -n \"$o\" ] && printf '%s\\n' \"$o\"; {step}")
        }
        None => step,
    };
    let mut line = json!({"type": "command", "command": command, "refreshInterval": 10});
    if let Some(padding) = own.as_ref().and_then(|own| own.get("padding")) {
        line["padding"] = padding.clone();
    }
    line
}

/// The `statusLine` Claude would run here without lf: local project settings
/// over shared project settings over the person's own.
fn person_status_line(repo: &Path, home: &Path) -> Option<Value> {
    [
        repo.join(".claude/settings.local.json"),
        repo.join(".claude/settings.json"),
        home.join("settings.json"),
    ]
    .iter()
    .find_map(|path| {
        let settings: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        settings
            .get("statusLine")
            .filter(|line| line["type"] == "command")
            .cloned()
    })
}

/// The app-server's session-flags `hooks`: a wrapper's declarations, then lf's,
/// each of lf's trusted so Codex runs it without review. Wrapper declarations keep
/// their indices so their trust IDs survive; host entries and persisted decisions
/// stay as found. Hash protocol: codex-rs/hooks/src/engine/discovery.rs (0.164.0).
pub(crate) fn codex_hooks(
    context: &ContextDelivery,
    session_hooks: Option<&Value>,
    kind: LaunchKind,
) -> Result<Value> {
    let mut hooks = session_hooks.cloned().unwrap_or_else(|| json!({}));
    let additions = context.hook_settings(kind)?;
    let mut states = hooks
        .get("state")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (event, event_name) in [
        ("SessionStart", "session_start"),
        ("Stop", "stop"),
        ("PostToolUse", "post_tool_use"),
        ("UserPromptSubmit", "user_prompt_submit"),
    ] {
        let Some(groups) = additions[event].as_array() else {
            continue;
        };
        let mut combined = hooks
            .get(event)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for group in groups {
            // Codex trusts each handler on its own, with its defaults filled in
            // (verified with `hooks/list` on 0.166.0).
            let handlers = group["hooks"].as_array().into_iter().flatten();
            for (index, handler) in handlers.enumerate() {
                let mut handler = handler.clone();
                for (field, default) in [("async", json!(false)), ("timeout", json!(600))] {
                    if handler.get(field).is_none() {
                        handler[field] = default;
                    }
                }
                let mut identity = json!({"event_name":event_name, "hooks":[handler]});
                if let Some(matcher) = group.get("matcher") {
                    identity["matcher"] = matcher.clone();
                }
                identity.sort_all_objects();
                let hash = hex::encode(Sha256::digest(serde_json::to_vec(&identity)?));
                states.insert(
                    format!(
                        "/<session-flags>/config.toml:{event_name}:{}:{index}",
                        combined.len()
                    ),
                    json!({"trusted_hash":format!("sha256:{hash}")}),
                );
            }
            combined.push(group.clone());
        }
        hooks[event] = json!(combined);
    }
    hooks["state"] = Value::Object(states);
    Ok(hooks)
}

pub(crate) fn add_opencode_context(
    config: &mut Value,
    context: &ContextDelivery,
    instructions: &str,
    kind: LaunchKind,
    thread: &str,
) -> Result<()> {
    // A native conversation listens for the server on the thread lf named.
    let wake = (kind.mode() == crate::harness::Mode::Interactive).then_some(thread);
    // The configuration's model picks a new conversation's; the plugin sets it
    // on a reopened one.
    let model = config.get("model").cloned();
    let spec = json!({"executable":crate::os_process::resolve_lf_binary()?, "home":context.home, "repo":context.repo, "instructions":instructions, "turns":kind.reports_turns(), "wake":wake, "model":model,
        "steers":loopflow_storage::steer_markers::latest_marker(&context.home), "server":server_spec("lf opencode plugin")});
    let delivery = context.save_for_launch()?;
    let source = format!(
        "const spec = {};\nconst delivery = {};\n{}\n{}",
        spec,
        serde_json::to_string(&delivery)?,
        include_str!("server_connection.js"),
        include_str!("context_opencode.js")
    );
    let path = write_prompt_log(&context.repo, &source, "opencode-plugin", None)?;
    let plugin = path.with_extension("plugin");
    std::fs::create_dir(&plugin)?;
    std::fs::rename(path, plugin.join("index.js"))?;
    std::fs::write(
        plugin.join("package.json"),
        r#"{"name":"loopflow-context","type":"module","exports":{"./server":"./index.js"}}"#,
    )?;
    config
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("OpenCode configuration must be an object"))?
        .entry("plugins")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| anyhow::anyhow!("OpenCode plugin config must be an array"))?
        .push(json!(format!("file://{}", plugin.display())));
    Ok(())
}

pub(crate) fn pi_args(
    context: Option<&ContextDelivery>,
    native: bool,
    kind: LaunchKind,
) -> Result<Vec<String>> {
    let home = context
        .map(|c| c.home.clone())
        .unwrap_or_else(crate::store::lf_home_dir);
    let source = format!(
        "const spec = {};\n{}\n{}",
        json!({"native":native, "turns":kind.reports_turns(), "wake":native && kind.mode() == crate::harness::Mode::Interactive, "executable":crate::os_process::resolve_lf_binary()?,
            "home":home, "repo":context.map(|context| &context.repo), "log":home.join("logs").join("pi-extension.log"), "server":server_spec("lf pi extension"),
            "steers":loopflow_storage::steer_markers::latest_marker(&home),
            "bashGuard":pi_bash_guard()}),
        include_str!("context_pi.mjs"),
        include_str!("server_connection.js")
    );
    let extension = save_hook(&home, "pi", "mjs", source.as_bytes())?;
    Ok(vec!["--extension".into(), extension.display().to_string()])
}

/// Pi's bash guard, which the extension runs with `/bin/sh -c` ahead of each
/// bash command, passing the command's FIFO and Pi's PID. When the shell leads
/// a detached group whose leader Pi started, it hands the group to the watchdog
/// that ends it with Pi. Any other group starts nothing, and the command runs
/// either way. No `lf` process starts.
fn pi_bash_guard() -> String {
    let watchdog = crate::os_process::WATCHDOG
        .to_str()
        .expect("the watchdog script is ASCII");
    // No backslashes: fish keeps them special inside single quotes. Opening
    // the FIFO read-write first keeps the read-only open from waiting: a
    // provider that already closed its writer leaves EOF, so the watchdog ends
    // the group at once. The watchdog holds the reader before this script
    // exits, and its output is not the tool's, or Pi would wait on it.
    format!(
        r#"read -r group _ <<EOF
$(ps -o pgid=,ppid= -p $$ 2>/dev/null)
EOF
read -r _ parent <<EOF
$(ps -o pgid=,ppid= -p "${{group:-0}}" 2>/dev/null)
EOF
read -r provider_group _ <<EOF
$(ps -o pgid=,ppid= -p "$2" 2>/dev/null)
EOF
[ "$parent" = "$2" ] && [ "$group" != "$provider_group" ] && [ -p "$1" ] || exit 0
exec 4<>"$1" 3<"$1" 4>&-
set -- "$group"
(
{watchdog}
) <&3 >/dev/null 2>&1 3<&- &"#
    )
}

/// What a plugin needs to open its `machine.sock` connection: the `hello` a
/// hook sends, under the plugin's own name. Null when the socket has no
/// address, so every boundary is a recording gap rather than a failed launch.
fn server_spec(name: &str) -> Value {
    match crate::machine::socket_path() {
        Ok(socket) => json!({"socket":socket, "revision":crate::machine::wire::REVISION,
            "min_revision":crate::machine::wire::MIN_REVISION, "platform":std::env::consts::OS,
            "name":name, "version":crate::build_identity::version()}),
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "plugin starts without a server address");
            Value::Null
        }
    }
}

fn save_hook(home: &Path, provider: &str, extension: &str, bytes: &[u8]) -> Result<PathBuf> {
    let directory = home.join("hook-settings");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join(format!(
        "{provider}-{}.{extension}",
        hex::encode(Sha256::digest(bytes))
    ));
    if !path.exists() {
        let file = tempfile::NamedTempFile::new_in(&directory)?;
        std::fs::write(file.path(), bytes)?;
        file.persist(&path)?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::add_opencode_context;
    use crate::context_block::ContextDelivery;
    use crate::harness::LaunchKind;

    #[test]
    fn hook_identity_is_shared_across_tasks_and_sessions() {
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        std::env::set_var("LF_BIN", std::env::current_exe().unwrap());
        let repos = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let contexts: Vec<_> = repos
            .iter()
            .enumerate()
            .map(|(index, repo)| ContextDelivery {
                capture_key: None,
                identity: None,
                repository: None,
                repo: repo.path().to_owned(),
                home: home.path().to_owned(),
                wave: Some(format!("wave-{index}")),
                skill_file: Some(repo.path().join("saved-skill.md")),
                submitted_docs: None,
                references: vec![repo.path().join("task-reference.md")],
            })
            .collect();
        let first = super::codex_hooks(&contexts[0], None, LaunchKind::WorkSession).unwrap();
        assert_eq!(
            first,
            super::codex_hooks(&contexts[1], None, LaunchKind::WorkSession).unwrap()
        );
        assert_eq!(
            super::claude_args(&contexts[0], LaunchKind::WorkSession).unwrap(),
            super::claude_args(&contexts[1], LaunchKind::WorkSession).unwrap()
        );
        let mut saved = Vec::new();
        for context in &contexts {
            let path = context.save_for_launch().unwrap();
            let restored: ContextDelivery =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(&restored, context);
            saved.push(path);
        }
        assert_ne!(saved[0], saved[1]);
        // Later launches never overwrite a retained native resume's sources.
        let restored: ContextDelivery =
            serde_json::from_slice(&std::fs::read(&saved[0]).unwrap()).unwrap();
        assert_eq!(restored, contexts[0]);
    }

    /// A work session's status line prints the person's own line, then the
    /// Task's newest step line; a chat keeps the person's status line alone.
    #[test]
    fn a_claude_work_session_shows_the_step_line_under_the_persons_status_line() {
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let _env =
            crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN", "CLAUDE_CONFIG_DIR"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        std::env::set_var("LF_BIN", std::env::current_exe().unwrap());
        let claude = home.path().join("claude");
        std::fs::create_dir(&claude).unwrap();
        std::env::set_var("CLAUDE_CONFIG_DIR", &claude);
        std::fs::write(
            claude.join("settings.json"),
            r#"{"statusLine":{"type":"command","command":"read -r input; printf 'mine %s\\n\\n' \"$input\"","padding":1}}"#,
        )
        .unwrap();
        let context = ContextDelivery {
            capture_key: None,
            identity: None,
            repository: None,
            repo: home.path().to_owned(),
            home: home.path().to_owned(),
            wave: None,
            skill_file: None,
            submitted_docs: None,
            references: Vec::new(),
        };
        let settings = |kind: LaunchKind| -> serde_json::Value {
            let args = super::claude_args(&context, kind).unwrap();
            serde_json::from_slice(&std::fs::read(&args[1]).unwrap()).unwrap()
        };
        assert!(settings(LaunchKind::Chat).get("statusLine").is_none());
        let line = settings(LaunchKind::WorkSession)["statusLine"].clone();
        assert_eq!(line["padding"], 1);
        assert_eq!(line["refreshInterval"], 10);
        let step = home.path().join("step");
        let show = || {
            let mut child = std::process::Command::new("sh")
                .arg("-c")
                .arg(line["command"].as_str().unwrap())
                .env("LF_STEP_LINE", &step)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            use std::io::Write;
            child.stdin.take().unwrap().write_all(b"{}\n").unwrap();
            String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
        };
        assert_eq!(show(), "mine {}\n", "no run yet: the person's line alone");
        std::fs::write(&step, "LOO-7 · build (lfp_1) · implement started").unwrap();
        assert_eq!(show(), "mine {}\nLOO-7 · build (lfp_1) · implement started");
    }

    #[test]
    fn claude_chats_and_work_launches_accept_inbox_messages() {
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        std::env::set_var("LF_BIN", std::env::current_exe().unwrap());
        let context = ContextDelivery {
            capture_key: None,
            identity: None,
            repository: None,
            repo: home.path().to_owned(),
            home: home.path().to_owned(),
            wave: None,
            skill_file: None,
            submitted_docs: None,
            references: Vec::new(),
        };
        let settings = |kind: LaunchKind| -> serde_json::Value {
            let args = super::claude_args(&context, kind).unwrap();
            assert_eq!(args[0], "--settings");
            serde_json::from_slice(&std::fs::read(&args[1]).unwrap()).unwrap()
        };
        // A bare launch reports no turns; its tool hook reads steers from the store.
        let bare = settings(LaunchKind::Batch);
        assert!(bare["hooks"]["SessionStart"].is_array());
        assert!(bare["hooks"].get("Stop").is_none());
        for event in ["PostToolUse", "PostToolUseFailure", "UserPromptSubmit"] {
            let command = bare["hooks"][event][0]["hooks"][0]["command"]
                .as_str()
                .unwrap();
            assert!(command.ends_with("--moment steer"), "{event}: {command}");
        }
        assert!(bare.get("crossSessionInbound").is_none());
        for kind in [
            LaunchKind::Chat,
            LaunchKind::WorkSession,
            LaunchKind::Worker,
        ] {
            let managed = settings(kind);
            assert!(managed["hooks"]["Stop"].is_array(), "{kind:?}");
            let prompt = managed["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"]
                .as_str()
                .unwrap();
            assert!(prompt.ends_with("--moment tool"), "{kind:?}: {prompt}");
            assert_eq!(managed["crossSessionInbound"], "accept");
        }
    }

    #[test]
    fn codex_trusts_only_loopflow_declarations_after_host_hooks() {
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        std::env::set_var("LF_BIN", std::env::current_exe().unwrap());
        let context = ContextDelivery {
            capture_key: None,
            identity: None,
            repository: None,
            repo: home.path().to_owned(),
            home: home.path().to_owned(),
            wave: None,
            skill_file: None,
            submitted_docs: None,
            references: Vec::new(),
        };
        let host = serde_json::json!({
            "SessionStart": [{"hooks": [{"type": "command", "command": "host-hook"}]}],
            "state": {
                "host-trust": {"trusted_hash": "unchanged"},
                "/<session-flags>/config.toml:session_start:0:0": {"trusted_hash": "host"},
            },
        });
        let hooks = &super::codex_hooks(&context, Some(&host), LaunchKind::WorkSession).unwrap();
        assert_eq!(hooks["SessionStart"][0]["hooks"][0]["command"], "host-hook");
        let state = hooks["state"].as_object().unwrap();
        assert_eq!(state["host-trust"]["trusted_hash"], "unchanged");
        assert_eq!(
            state["/<session-flags>/config.toml:session_start:0:0"]["trusted_hash"],
            "host"
        );
        let mut trusted: Vec<_> = state
            .keys()
            .filter(|key| *key != "host-trust")
            .map(String::as_str)
            .collect();
        trusted.sort_unstable();
        assert_eq!(
            trusted,
            [
                "/<session-flags>/config.toml:post_tool_use:0:0",
                "/<session-flags>/config.toml:session_start:0:0",
                "/<session-flags>/config.toml:session_start:1:0",
                "/<session-flags>/config.toml:session_start:2:0",
                "/<session-flags>/config.toml:stop:0:0",
                "/<session-flags>/config.toml:user_prompt_submit:0:0",
            ]
        );
        // Each Loopflow entry trusts the exact declaration at its own index.
        assert_ne!(
            state["/<session-flags>/config.toml:session_start:1:0"],
            state["/<session-flags>/config.toml:session_start:2:0"]
        );
    }

    /// A stand-in `lf` that logs its arguments and answers a context block,
    /// or for a steer check marks the check and answers a steer.
    fn recording_lf(directory: &std::path::Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let lf = directory.join("lf");
        std::fs::write(
            &lf,
            format!(
                "#!/bin/sh\n[ . -ef \"$LF_HOME\" ] || exit 1\nif [ \"$2\" = --delivery ]; then [ -f \"$3\" ] || exit 2; fi\nif [ ! -d \"$LF_HOME/checkout\" ]; then touch \"$LF_STEER_SEEN.checkout-missing\"; fi\necho \"$*\" >> '{}'\ncat > /dev/null\ntext=BLOCK\ncase \"$*\" in *steer) touch \"$LF_STEER_SEEN\"; text='STEER ';; esac\necho \"{{\\\"hookSpecificOutput\\\":{{\\\"additionalContext\\\":\\\"$text\\\"}}}}\"\n",
                directory.join("calls").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&lf, std::fs::Permissions::from_mode(0o755)).unwrap();
        lf
    }

    /// A stand-in Machine server on the plugin's socket: it welcomes every
    /// `hello` (a frozen one never does), answers each boundary, and keeps
    /// each hello and request in `server.json`.
    const STAND_IN_SERVER: &str = r#"import { createServer } from 'node:net';
import { writeFileSync } from 'node:fs';
const seen = { hellos: [], requests: [] };
const keep = () => writeFileSync(SEEN, JSON.stringify(seen));
const server = createServer((socket) => {
  let buffer = '';
  socket.setEncoding('utf8');
  socket.on('data', (chunk) => {
    buffer += chunk;
    for (let end = buffer.indexOf('\n'); end >= 0; end = buffer.indexOf('\n')) {
      const message = JSON.parse(buffer.slice(0, end));
      buffer = buffer.slice(end + 1);
      if (message.type === 'hello') {
        seen.hellos.push(message);
        keep();
        if (FROZEN) continue;
        socket.write(JSON.stringify({ type: 'welcome' }) + '\n');
        continue;
      }
      const operation = message.operation;
      seen.requests.push(operation);
      keep();
      socket.write(JSON.stringify({ type: 'response', id: message.id, trace_id: 't',
        result: { steers: null, update: null, waiting: false } }) + '\n');
    }
  });
});
await new Promise((resolve) => server.listen(SOCKET, resolve));
"#;

    /// What the Machine server does at a work session's socket: one line
    /// naming the conversation and the message, then whatever comes back.
    const WAKE: &str = r#"import { connect as connectWake } from 'node:net';
const send = (path, request) => new Promise((resolve, reject) => {
  const socket = connectWake(path);
  let answer = '';
  socket.setEncoding('utf8');
  socket.on('data', (chunk) => { answer += chunk; });
  socket.on('close', () => resolve(answer));
  socket.on('error', reject);
  socket.end(JSON.stringify(request) + '\n');
});
const wake = (path, thread, text) => send(path, { thread, text });
const selectModel = (thread, model) => send(process.env.TEST_MODEL_SOCKET, { thread, model });
"#;

    struct Probe {
        /// Each `lf` the plugin started, one line of arguments per process.
        calls: String,
        /// What the stand-in server saw: `hellos` and `requests`.
        server: serde_json::Value,
    }

    /// Run `source` under Node beside a stand-in server.
    fn run_probe(directory: &std::path::Path, turns: bool, frozen: bool, source: &str) -> Probe {
        let socket = crate::machine::socket_path().unwrap();
        let seen = directory.join("server.json");
        let server = STAND_IN_SERVER
            .replace("SEEN", &serde_json::to_string(&seen).unwrap())
            .replace("SOCKET", &serde_json::to_string(&socket).unwrap())
            .replace("FROZEN", &frozen.to_string());
        let probe = directory.join("probe.mjs");
        std::fs::write(
            &probe,
            format!("{server}\n{WAKE}\n{source}\nprocess.exit(0);\n"),
        )
        .unwrap();
        let mut node = std::process::Command::new("node");
        node.arg(&probe)
            .env("LF_CONTEXT_DELIVERY", directory.join("delivery.json"))
            .env_remove(crate::steer::PROVIDER_CONTEXT_ENV)
            .env_remove(crate::steer::BARE_STEER_ENV)
            .env_remove(crate::steer::STEER_SESSION_ENV)
            .env_remove(crate::steer::STEER_TASK_ENV)
            .env(crate::steer::STEER_SEEN_ENV, directory.join("seen"));
        let process = loopflow_model::id::AgentProcessId::new();
        let capability = serde_json::json!({
            "session": "session", "agent_process_id": process, "capability": "capability"
        })
        .to_string();
        node.env(
            "TEST_MODEL_SOCKET",
            socket.with_file_name(format!("model-{process}.sock")),
        );
        if turns {
            node.env(crate::steer::PROVIDER_CONTEXT_ENV, capability);
        } else {
            node.env(crate::steer::BARE_STEER_ENV, capability);
        }
        let output = node.output().unwrap();
        let _ = std::fs::remove_file(&socket);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Probe {
            calls: std::fs::read_to_string(directory.join("calls")).unwrap_or_default(),
            server: std::fs::read(&seen)
                .map(|bytes| serde_json::from_slice(&bytes).unwrap())
                .unwrap_or_else(|_| serde_json::json!({"hellos":[],"requests":[]})),
        }
    }

    fn moments(probe: &Probe) -> Vec<&str> {
        probe.server["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|request| request["moment"].as_str().unwrap())
            .collect()
    }

    fn probe_delivery(home: &std::path::Path) -> ContextDelivery {
        std::fs::create_dir(home.join("checkout")).unwrap();
        ContextDelivery {
            capture_key: None,
            identity: None,
            repository: None,
            repo: home.join("checkout"),
            home: home.to_owned(),
            wave: None,
            skill_file: None,
            submitted_docs: None,
            references: Vec::new(),
        }
    }

    /// One conversation through the OpenCode plugin: a prompt, three model
    /// requests with a compaction before the third, then the turn's end.
    fn opencode_turn(kind: LaunchKind) -> Probe {
        let turns = kind.reports_turns();
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join("machine")).unwrap();
        std::env::set_var("LF_HOME", repo.path().join("machine"));
        std::env::set_var("LF_BIN", recording_lf(repo.path()));
        let context = probe_delivery(&repo.path().join("machine"));
        let mut config = serde_json::json!({"model":"opencode/gemini-4-carbon"});
        add_opencode_context(&mut config, &context, "Fixed instructions", kind, "native").unwrap();
        let plugin = config["plugins"][0].as_str().unwrap();
        run_probe(
            repo.path(),
            turns,
            false,
            &format!(
                r#"import assert from 'node:assert/strict';
import plugin from {plugin};
const hooks = {{}};
let end;
const ended = new Promise((resolve) => {{ end = resolve; }});
const woken = [];
const switched = [];
const close = await plugin.setup({{
  session: {{ hook: async (name, callback) => {{ hooks[name] = callback; }},
    synthetic: async (message) => {{ woken.push(message); }},
    switchModel: async (request) => {{ switched.push(request); }} }},
  event: {{ subscribe: async function* () {{
    await ended;
    yield {{ type: 'session.execution.succeeded', data: {{ sessionID: 'child' }} }};
    yield {{ type: 'session.execution.succeeded', data: {{ sessionID: 'native' }} }};
  }} }},
}});
// A reopened work session's first turn may be a wake, before anyone types.
if ({wakes}) {{
  while (!seen.requests[0]?.inbox) await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(await wake(seen.requests[0].inbox.socket, 'native', 'saved while closed'), 'started\n');
  assert.equal(switched.length, 1, 'the woken turn ran on the earlier model');
}}
await hooks.prompt({{ sessionID: 'native' }});
await hooks.prompt({{ sessionID: 'native' }});
// The launch's model is set once, before its first turn, typed or woken: a
// reopened conversation answers on it, and a later pick in the TUI holds.
assert.deepEqual(switched, [{{ sessionID: 'native',
  model: {{ providerID: 'opencode', id: 'gemini-4-carbon' }} }}]);
for (const sessionID of ['child', undefined]) {{
  await hooks.prompt({{ sessionID }});
  await hooks.compaction({{ sessionID }});
  const request = {{ sessionID, system: [] }};
  await hooks.context(request);
  assert.deepEqual(request.system, []);
}}
const texts = [];
for (const compact of [false, false, true]) {{
  if (compact) await hooks.compaction({{ sessionID: 'native' }});
  const request = {{ sessionID: 'native', system: [] }};
  await hooks.context(request);
  texts.push(request.system.map((part) => part.text));
}}
if ({wakes}) {{
  assert.match(await selectModel('another', 'opencode/other'), /^error:/);
  assert.equal(await selectModel('native', 'opencode/other'), 'switched\n');
  await hooks.prompt({{ sessionID: 'native' }});
  assert.equal(switched.length, 2);
  assert.deepEqual(switched[1], {{ sessionID: 'native',
    model: {{ providerID: 'opencode', id: 'other' }} }});
  assert.equal(woken.length, 1);
}}
// The first request finds the launch has never checked for steers; the
// second finds nothing newer and still carries the steer it heard.
assert.deepEqual(texts.map((text) => text[1]), ['STEER BLOCK', 'STEER BLOCK', 'STEER BLOCK']);
end();
await new Promise((resolve) => setTimeout(resolve, 200));
// The interactive conversation listens for the server while it is idle. A message
// for its conversation starts a turn; one for another is not taken.
const inbox = seen.requests.at(-1)?.inbox?.socket ?? null;
assert.equal(inbox !== null, {wakes});
if (inbox) {{
  assert.equal(await wake(inbox, 'native', 'use the other table'), 'started\n');
  assert.equal(await wake(inbox, 'another', 'not for this one'), '');
  assert.deepEqual(woken, [{{ sessionID: 'native', text: 'saved while closed' }},
    {{ sessionID: 'native', text: 'use the other table' }}]);
}}
if (!{turns}) {{
  const {{ rmSync }} = await import('node:fs');
  rmSync({checkout}, {{ recursive: true }});
  for (let i = 0; i < 2; i++) {{
    const request = {{ sessionID: 'native', system: [] }};
    await hooks.context(request);
    assert.equal(request.system[1].text, 'STEER BLOCK');
  }}
}}
await close();
"#,
                checkout = serde_json::to_string(&context.repo).unwrap(),
                wakes = kind.mode() == crate::harness::Mode::Interactive,
                plugin = serde_json::to_string(&format!("{plugin}/index.js")).unwrap(),
            ),
        )
    }

    #[test]
    fn a_managed_opencode_turn_reports_to_the_server_and_starts_lf_only_for_context_and_steers() {
        let managed = opencode_turn(LaunchKind::WorkSession);
        let calls: Vec<_> = managed
            .calls
            .lines()
            .map(|call| call.rsplit(' ').next().unwrap())
            .collect();
        assert_eq!(calls, ["start", "steer", "compact"], "{}", managed.calls);
        // Before any prompt it names its conversation and socket, so one
        // reopened idle can be woken. The turn's first request also says a
        // turn began, and its end names the conversation, so the server knows
        // when the work session is idle.
        assert_eq!(
            moments(&managed),
            ["tool", "start", "tool", "tool", "compact", "stop"]
        );
        let requests = managed.server["requests"].as_array().unwrap();
        assert_eq!(requests[0]["callback"]["session_id"], "native");
        assert!(
            requests[0]["inbox"]["socket"].is_string(),
            "{}",
            requests[0]
        );
        assert_eq!(
            requests[2]["callback"],
            serde_json::json!({"session_id":"native","hook_event_name":"UserPromptSubmit"})
        );
        assert_eq!(
            requests[5]["callback"],
            serde_json::json!({"session_id":"native","hook_event_name":"Stop"})
        );
        // One connection per boundary, each opened with a hook's hello.
        let hellos = managed.server["hellos"].as_array().unwrap();
        assert_eq!(hellos.len(), 6, "{}", managed.server);
        assert!(hellos
            .iter()
            .all(|hello| hello["client"]["kind"] == "plugin"));
        assert_eq!(
            managed.server["requests"][1]["adapter"]["session"],
            "session"
        );
    }

    #[test]
    fn an_opencode_worker_reports_its_turn_end_unnamed_and_listens_for_no_wake() {
        // lf reads a worker's turns from the stream it owns.
        let worker = opencode_turn(LaunchKind::Worker);
        assert_eq!(moments(&worker), ["start", "tool", "compact", "stop"]);
        assert_eq!(
            worker.server["requests"][3]["callback"],
            serde_json::json!({})
        );
    }

    #[test]
    fn an_opencode_chat_reports_an_idle_wake_socket() {
        let chat = opencode_turn(LaunchKind::Chat);
        assert_eq!(moments(&chat).last(), Some(&"stop"));
    }

    #[test]
    fn a_bare_opencode_run_reads_its_own_steers_and_opens_no_connection() {
        let bare = opencode_turn(LaunchKind::Batch);
        // One steer check, at the first request; later ones find nothing newer.
        let calls: Vec<_> = bare
            .calls
            .lines()
            .map(|call| call.rsplit(' ').next().unwrap())
            .collect();
        assert_eq!(
            calls,
            ["start", "steer", "compact", "start"],
            "{}",
            bare.calls
        );
        assert!(moments(&bare).is_empty(), "{}", bare.server);
        assert!(bare.server["hellos"].as_array().unwrap().is_empty());
    }

    /// One headless Pi turn with two tool calls through the extension, with
    /// Pi's package stood in.
    fn pi_turn(native: bool, kind: LaunchKind, frozen: bool) -> Probe {
        let turns = kind.reports_turns();
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        std::env::set_var("LF_BIN", recording_lf(home.path()));
        let context = probe_delivery(home.path());
        let args = super::pi_args(Some(&context), native, kind).unwrap();
        let package = home
            .path()
            .join("hook-settings/node_modules/@earendil-works/pi-coding-agent");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@earendil-works/pi-coding-agent","type":"module","exports":"./index.js"}"#,
        )
        .unwrap();
        std::fs::write(
            package.join("index.js"),
            "import { execFileSync } from 'node:child_process';
export const createBashToolDefinition = () => ({});
export const createLocalBashOperations = () => ({
  exec: async (command) => {
    execFileSync('/bin/sh', ['-c', command]);
    return { exitCode: 0 };
  },
});
",
        )
        .unwrap();
        run_probe(
            home.path(),
            turns,
            frozen,
            &format!(
                r#"import assert from 'node:assert/strict';
import {{ readFileSync }} from 'node:fs';
import extension from {extension};
const handlers = {{}};
const steers = [];
const entries = [];
const switched = [];
const fire = async (name, event) => {{
  let result;
  for (const handler of handlers[name] ?? []) result = await handler(event, ctx);
  return result;
}};
const pi = {{
  on: (name, handler) => {{ (handlers[name] ??= []).push(handler); }},
  getSettings: () => ({{}}), getAllTools: () => [], getActiveTools: () => [],
  appendEntry: (customType, data) => entries.push({{ type: 'custom', customType, data }}),
  registerEntryRenderer: () => {{}},
  sendMessage: (message, options) => {{ steers.push([message.content, options]); }},
  setModel: async (model) => {{
    if (model.id === 'no-auth') return false;
    switched.push(model);
    return true;
  }},
}};
let file = '/pi/session.jsonl';
const ctx = {{ cwd: '/', sessionManager: {{ getEntries: () => entries, getSessionFile: () => file }},
  modelRegistry: {{ find: (provider, id) => id !== 'missing' ? {{ provider, id }} : undefined }},
  abort() {{}}, shutdown() {{}} }};
extension(pi);
await fire('session_start', {{ type: 'session_start' }});
const {{ operations }} = await fire('user_bash', {{}});
await operations.exec('printf ran > ' + {ran}, '/', {{}});
assert.equal(readFileSync({ran}, 'utf8'), 'ran');
for (file of ['/pi/child.jsonl', undefined, '']) {{
  await fire('session_compact', {{}});
  assert.equal(await fire('context_with_system', {{ messages: [{{ role: 'system' }}] }}), undefined);
  await fire('agent_start', {{ type: 'agent_start' }});
  await fire('tool_execution_start', {{ type: 'tool_execution_start', toolCallId: 'child' }});
  await fire('agent_settled', {{ type: 'agent_settled' }});
}}
file = '/pi/session.jsonl';
await fire('before_agent_start', {{}});
const request = await fire('context_with_system', {{ messages: [{{ role: 'system', sections: {{}} }}] }});
assert.equal(request.messages[0].sections.loopflow, 'BLOCK');
await fire('agent_start', {{ type: 'agent_start' }});
if ({wakes}) {{
  const thread = '/pi/session.jsonl';
  assert.match(await selectModel(thread, 'openai/missing'), /^error:Pi has no model/);
  assert.match(await selectModel(thread, 'openai/no-auth'), /^error:Pi cannot authenticate/);
  assert.equal(await selectModel(thread, 'openai/other/model'), 'switched\n');
  assert.deepEqual(switched, [{{ provider: 'openai', id: 'other/model' }}]);
}}
for (const tool of ['one', 'two']) {{
  await fire('tool_execution_start', {{ type: 'tool_execution_start', toolCallId: tool }});
  await fire('tool_execution_end', {{ type: 'tool_execution_end', toolCallId: tool }});
}}
await fire('agent_settled', {{ type: 'agent_settled' }});
// One steer check finds the launch has never checked; later ones find nothing newer.
assert.deepEqual(steers, [["STEER ", {{ deliverAs: "steer" }}]]);
// The interactive conversation listens for the server while it is idle. A message
// for its conversation starts a turn; one for another is not taken.
const inbox = seen.requests.at(-1)?.inbox?.socket ?? null;
assert.equal(inbox !== null, {wakes});
if (inbox) {{
  const thread = '/pi/session.jsonl';
  const start = {{ key: 'old/step/started', text: 'decide started' }};
  const end = {{ key: 'old/ended', text: 'unknown at decide' }};
  const retry = {{ key: 'new/step/started', text: 'decide started' }};
  for (const steps of [[start], [start, end, end, retry], [start, end, retry]]) {{
    assert.equal(await send(inbox, {{ thread, steps }}), 'posted\n');
  }}
  assert.deepEqual(entries, [start, end, retry].map(data => ({{ type: 'custom', customType: 'loopflow-step', data }})));
  assert.equal(steers.length, 1);
  assert.deepEqual(await fire('context_with_system', {{ messages: [{{ role: 'system', sections: {{}} }}] }}), request);
  assert.equal(await wake(inbox, '/pi/session.jsonl', 'use the other table'), 'started\n');
  assert.equal(await wake(inbox, '/pi/another.jsonl', 'not for this one'), '');
  assert.deepEqual(steers[1], ["use the other table", {{ triggerTurn: true }}]);
  assert.equal(steers.length, 2);
}}
if (!{turns}) {{
  const {{ rmSync }} = await import('node:fs');
  await fire('agent_start', {{ type: 'agent_start' }});
  rmSync({checkout}, {{ recursive: true }});
  await fire('tool_execution_start', {{ type: 'tool_execution_start', toolCallId: 'lost' }});
  await fire('tool_execution_end', {{ type: 'tool_execution_end', toolCallId: 'lost' }});
  assert.equal(steers.length, 2);
  await fire('session_compact', {{}});
  await fire('context_with_system', {{ messages: [{{ role: 'system', sections: {{}} }}] }});
}}
if ({switch_file}) {{
  file = '/pi/new.jsonl';
  await fire('session_start', {{ type: 'session_start' }});
  file = '/pi/session.jsonl';
  await fire('agent_start', {{ type: 'agent_start' }});
  file = '/pi/new.jsonl';
  await fire('agent_start', {{ type: 'agent_start' }});
  await fire('agent_settled', {{ type: 'agent_settled' }});
}}
await fire('session_shutdown', {{}});
"#,
                checkout = serde_json::to_string(&context.repo).unwrap(),
                switch_file = kind == LaunchKind::Chat,
                wakes = native && kind.mode() == crate::harness::Mode::Interactive && !frozen,
                extension = serde_json::to_string(&args[1]).unwrap(),
                ran =
                    serde_json::to_string(&home.path().join("ran").display().to_string()).unwrap(),
            ),
        )
    }

    #[test]
    fn a_managed_native_pi_turn_reports_events_and_starts_lf_only_for_context_and_steers() {
        let native = pi_turn(true, LaunchKind::WorkSession, false);
        // One render at start and one steer check; no lf per event, tool or
        // bash command.
        assert_eq!(
            native.calls,
            "__context-block --moment start\n__context-block --moment steer\n"
        );
        assert_eq!(
            moments(&native),
            ["event", "start", "event", "event", "event", "event", "event", "event", "stop"]
        );
        let requests = native.server["requests"].as_array().unwrap();
        let types: Vec<_> = requests
            .iter()
            .filter(|request| request["moment"] == "event")
            .map(|request| request["callback"]["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            types,
            [
                "session_start",
                "agent_start",
                "tool_execution_start",
                "tool_execution_end",
                "tool_execution_start",
                "tool_execution_end",
                "agent_settled"
            ]
        );
        assert_eq!(requests[2]["callback"]["sessionFile"], "/pi/session.jsonl");
    }

    #[test]
    fn a_driven_pi_turn_reports_only_its_ends_and_a_bare_one_opens_no_connection() {
        let checks = "__context-block --moment start\n__context-block --moment steer\n";
        // Pi's RPC driver records the events; the extension reports the
        // render and the turn end.
        let driven = pi_turn(false, LaunchKind::Worker, false);
        assert_eq!(driven.calls, checks);
        assert_eq!(moments(&driven), ["start", "stop"]);
        let bare = pi_turn(false, LaunchKind::Batch, false);
        assert_eq!(
            bare.calls,
            format!("{checks}__context-block --moment steer\n__context-block --moment compact\n")
        );
        assert!(moments(&bare).is_empty(), "{}", bare.server);
    }

    #[test]
    fn a_pi_chat_follows_the_file_named_by_each_session_start() {
        let chat = pi_turn(true, LaunchKind::Chat, false);
        let requests = chat.server["requests"].as_array().unwrap();
        let after_switch = &requests[requests.len() - 4..];
        for (request, kind) in
            after_switch
                .iter()
                .zip(["session_start", "agent_start", "agent_settled"])
        {
            assert_eq!(request["callback"]["type"], kind);
            assert_eq!(request["callback"]["sessionFile"], "/pi/new.jsonl");
        }
        assert_eq!(after_switch[3]["moment"], "stop");
    }

    #[test]
    fn a_native_pi_turn_against_a_frozen_server_waits_only_at_its_kept_events() {
        let frozen = pi_turn(true, LaunchKind::WorkSession, true);
        // Nine boundaries reach a live server. With no answer, only session
        // start, the start render, each tool start, the turn end and `stop`
        // wait their two seconds; the rest fall into the open gap.
        assert_eq!(frozen.server["hellos"].as_array().unwrap().len(), 6);
        assert!(moments(&frozen).is_empty(), "{}", frozen.server);
    }

    /// Run `guard; <rest>` as Pi's local bash does: a shell leading its own
    /// group, started by this process, with `provider` as Pi's PID.
    fn guarded_tool(fifo: &std::path::Path, provider: &str, rest: &str) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!(
                "/bin/sh -c \"$1\" lf-tool-lifeline \"$2\" {provider}\n{rest}"
            ))
            .arg("tool")
            .arg(super::pi_bash_guard())
            .arg(fifo)
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap()
    }

    fn tool_fifo(directory: &std::path::Path) -> std::path::PathBuf {
        let fifo = directory.join("lifeline");
        assert!(std::process::Command::new("/usr/bin/mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        fifo
    }

    #[test]
    fn pi_bash_guard_ends_a_detached_tool_group_with_its_provider() {
        use std::io::Read;
        use std::os::unix::process::ExitStatusExt;
        let directory = tempfile::tempdir().unwrap();
        let fifo = tool_fifo(directory.path());
        // Pi holds the writer, read-write so opening it never waits.
        let writer = std::fs::File::options()
            .read(true)
            .write(true)
            .open(&fifo)
            .unwrap();
        let mut tool = guarded_tool(
            &fifo,
            &std::process::id().to_string(),
            "printf ran; exec sleep 30 >&-",
        );
        // The watchdog keeps none of the tool's output, so Pi sees it end.
        let mut output = String::new();
        tool.stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert_eq!(output, "ran");
        drop(writer);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let status = loop {
            if let Some(status) = tool.try_wait().unwrap() {
                break status;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the tool outlived its provider"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert_eq!(status.signal(), Some(libc::SIGTERM));
    }

    #[test]
    fn pi_bash_guard_refuses_the_providers_own_group_and_the_command_runs() {
        let directory = tempfile::tempdir().unwrap();
        let fifo = tool_fifo(directory.path());
        // No writer: a watchdog would end the group at once.
        for provider in ["$$", "1"] {
            let tool = guarded_tool(&fifo, provider, "sleep 0.5; printf ran");
            let output = tool.wait_with_output().unwrap();
            assert!(output.status.success(), "{provider}: {:?}", output.status);
            assert_eq!(output.stdout, b"ran", "{provider}");
        }
    }

    #[test]
    fn pi_extension_names_lf_without_an_inherited_lf_bin() {
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let executable = std::env::current_exe().unwrap();
        std::env::set_var("LF_BIN", &executable);

        let args = super::pi_args(None, true, LaunchKind::WorkSession).unwrap();

        // A fresh machine's Pi process inherits no LF_BIN; the source carries it.
        let source = std::fs::read_to_string(&args[1]).unwrap();
        assert!(source.contains(&serde_json::to_string(&executable).unwrap()));
        assert!(!source.contains("process.env.LF_BIN"));
    }

    #[test]
    fn opencode_context_preserves_settings_and_existing_plugins() {
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        let repo = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", repo.path().join("machine"));
        std::env::set_var("LF_BIN", std::env::current_exe().unwrap());
        let context = ContextDelivery {
            capture_key: None,
            identity: None,
            repository: None,
            repo: repo.path().to_owned(),
            home: repo.path().join("machine"),
            wave: None,
            skill_file: None,
            submitted_docs: None,
            references: Vec::new(),
        };
        let original = serde_json::json!({
            "plugins": ["existing-plugin"],
            "permissions": [{"action":"edit","resource":"*","effect":"deny"}],
            "model": "fixture/model"
        });
        let mut config = original.clone();
        add_opencode_context(
            &mut config,
            &context,
            "Fixed instructions",
            LaunchKind::WorkSession,
            "native",
        )
        .unwrap();
        assert_eq!(config["permissions"], original["permissions"]);
        assert_eq!(config["model"], original["model"]);
        let plugins = config["plugins"].as_array().unwrap();
        assert_eq!(plugins.len(), 2);
        assert_eq!(plugins[0], "existing-plugin");
        let path = plugins[1]
            .as_str()
            .unwrap()
            .strip_prefix("file://")
            .unwrap();
        assert!(
            std::fs::read_to_string(std::path::Path::new(path).join("index.js"))
                .unwrap()
                .contains("Fixed instructions")
        );
    }
}
