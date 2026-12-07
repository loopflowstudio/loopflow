use loopflow_harness::HarnessKind;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

const PROVIDER: &str = r#"#!/usr/bin/env python3
import json, os, pathlib, sys

assert os.getcwd() == os.environ["PWD"], (os.getcwd(), os.environ["PWD"])
for name in ("LF_RUN_DIR", "LF_EXECUTION_ID", "LF_AGENT_CALLER", "LF_AS", "LF_WAVE_ID"):
    assert name not in os.environ, name
args = sys.argv[1:]
program = pathlib.Path(sys.argv[0]).name
path = None
if program == "codex":
    settings = next(arg for arg in args if arg.startswith("developer_instructions="))
    system = json.loads(settings.split("=", 1)[1])
elif program == "opencode":
    settings = json.loads(os.environ["OPENCODE_CONFIG_CONTENT"])
    assert "plugin" not in settings, settings
    path = pathlib.Path(settings["instructions"][0])
elif program == "agy":
    path = pathlib.Path(args[args.index("--add-dir") + 1]) / ".agents" / "AGENTS.md"
    assert sorted(p.name for p in path.parent.iterdir()) == ["AGENTS.md"]
else:
    flag = "--append-system-prompt-file" if program == "claude" else "--append-system-prompt"
    path = pathlib.Path(args[args.index(flag) + 1])
if path:
    assert pathlib.Path(os.environ["TMPDIR"]) in path.resolve().parents, path
    system = path.read_text()
assert not any("context-block" in arg for arg in args)
print(json.dumps({"args": args, "system": system}))
sys.exit(int(os.environ.get("FIXTURE_EXIT", "0")))
"#;

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn lf(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
    command
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .env("HOME", root.join("home"))
        .env("LF_HOME", root.join("machine"))
        .env("TMPDIR", root.join("tmp"))
        .current_dir(root.join("scratch"))
        .args(args);
    command
}

#[test]
fn outside_git_launch_delivers_previewed_input_without_admitting_a_session() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    for dir in ["bin", "home", "tmp", "scratch", "machine"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    // A valid launch must not even need to read either database.
    for name in ["loopflow.db", "history.db"] {
        fs::write(root.join("machine").join(name), b"not a SQLite database").unwrap();
    }
    fs::write(root.join("machine/config.yaml"), "agent: codex\n").unwrap();
    for harness in HarnessKind::ALL {
        let name = harness.as_str();
        let fake = root.join("bin").join(name);
        fs::write(&fake, PROVIDER).unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        let invoke = |args: &[&str]| {
            let mut command = lf(&root, &["-a", name]);
            command
                .args(args)
                .env("LF_AGENT_CALLER", "not a caller")
                .env("LF_AS", "task:unrelated")
                .env("LF_EXECUTION_ID", "inherited")
                .env("LF_RUN_DIR", "/not/a/run")
                .env("LF_WAVE_ID", "unrelated");
            serde_json::from_str::<Value>(&success(command.output().unwrap())).unwrap()
        };

        let bare = invoke(&[]);
        assert!(bare["system"].as_str().unwrap().contains("git init"));
        let args = bare["args"].as_array().unwrap();
        assert!(!args.iter().any(
            |arg| ["-p", "-i", "--print", "--prompt", "exec", "run", "--"]
                .iter()
                .any(|flag| arg == *flag)
        ));

        for (mode, tail) in [
            ("-i", [":", "organize these notes"]),
            ("-b", ["debug", "investigate the fixture"]),
        ] {
            let preview = invoke(&[mode, "--context", "--json", tail[0], tail[1]]);
            let actual = invoke(&[mode, tail[0], tail[1]]);
            assert_eq!(actual["system"], preview["system_prompt"], "{name} {mode}");
            assert!(!preview["system_prompt"]
                .as_str()
                .unwrap()
                .contains(".lf/scratch"));
            assert!(
                actual["args"]
                    .as_array()
                    .unwrap()
                    .contains(&preview["task_prompt"]),
                "{name} {mode}: {actual}"
            );
            let task = preview["task_prompt"].as_str().unwrap();
            assert!(task.contains(tail[1]));
            if tail[0] == "debug" {
                assert!(task.contains("<lf:skill:debug>"));
            }
        }
    }
    // This is the headless acceptance command, with no provider override.
    let preview = success(
        lf(&root, &["--context", "--json", ":", "hello"])
            .output()
            .unwrap(),
    );
    let preview: Value = serde_json::from_str(&preview).unwrap();
    assert!(preview["system_prompt"]
        .as_str()
        .unwrap()
        .contains("git init"));

    let error = lf(&root, &["work", "list"]).output().unwrap();
    assert!(!error.status.success());
    let error = String::from_utf8_lossy(&error.stderr);
    for hint in ["git init", "cd <repo>", "bare `lf`"] {
        assert!(error.contains(hint), "{error}");
    }

    let output = lf(&root, &["-b", ":", "fail"])
        .env("FIXTURE_EXIT", "42")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42));
    assert!(root.join("scratch").read_dir().unwrap().next().is_none());
    assert!(root.join("tmp").read_dir().unwrap().next().is_none());
    let mut entries = root
        .join("machine")
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    entries.sort();
    assert_eq!(entries, ["config.yaml", "history.db", "loopflow.db"]);
    for name in ["loopflow.db", "history.db"] {
        assert_eq!(
            fs::read(root.join("machine").join(name)).unwrap(),
            b"not a SQLite database"
        );
    }
}
