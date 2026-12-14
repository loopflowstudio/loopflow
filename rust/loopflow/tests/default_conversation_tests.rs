use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use loopflow_test_support::TestRepo;
use serde_json::Value;

#[test]
fn bare_lf_launches_a_conversational_prompt_with_an_agent_option() {
    for batch in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let claude = bin.join("claude");
        fs::write(
            &claude,
            r#"#!/usr/bin/python3
import json, os, sys
if '--version' in sys.argv:
    print('fixture')
    sys.exit(0)
args = '\n'.join(sys.argv[1:]) + '\n'
open(os.environ['TEST_ARGS'], 'w').write(args)
context = open(sys.argv[sys.argv.index('--append-system-prompt-file') + 1]).read()

if '--input-format' in sys.argv:
    message = json.loads(sys.stdin.readline())
    context += '\n' + message['message']['content'][0]['text']
    open(os.environ['TEST_CONTEXT'], 'w').write(context)
    message['session_id'] = 'fixture'
    print(json.dumps(message), flush=True)
    print(json.dumps({'type': 'result', 'session_id': 'fixture', 'subtype': 'success', 'result': 'hello'}), flush=True)
else:
    context += '\n' + sys.stdin.read()
    open(os.environ['TEST_CONTEXT'], 'w').write(context)
    print('hello')
"#,
        )
        .unwrap();
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();

        let git = bin.join("git");
        fs::write(
            &git,
            r#"#!/usr/bin/python3
import os, sqlite3, sys
from pathlib import Path
args = sys.argv[1:]
if 'worktree' in args and args[args.index('worktree') + 1] == 'add':
    home = Path(os.environ['LF_HOME'])
    db = sqlite3.connect(home / 'loopflow.db')
    row = db.execute("SELECT id FROM workspaces WHERE path = ? AND ended_at IS NULL", (args[-2],)).fetchone()
    assert row and row[0].startswith('ws_'), 'Workspace was not reserved before git worktree add'
    if os.environ.get('REFUSE_WORKTREE') == '1':
        sys.exit('fixture refused worktree add')
os.execv('/usr/bin/git', ['/usr/bin/git', *args])
"#,
        )
        .unwrap();
        fs::set_permissions(git, fs::Permissions::from_mode(0o755)).unwrap();

        let repo = TestRepo::new();
        let upstream = repo.head_sha();
        repo.create_file("ahead.txt", "committed ahead\n");
        repo.stage_all();
        repo.commit("local commit");
        let ahead = repo.head_sha();
        repo.create_file("README.md", "tracked edit\n");
        repo.create_file("untracked.txt", "untracked edit\n");
        let home = temp.path().join("home");
        let managed = temp.path().canonicalize().unwrap().join("managed");
        fs::create_dir(&home).unwrap();
        fs::write(
            home.join("config.yaml"),
            format!("workspaces_dir: {}\n", managed.display()),
        )
        .unwrap();

        let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )))
        .unwrap();
        let command = || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
            command
                .current_dir(repo.path())
                .env_clear()
                .env("HOME", temp.path())
                .env("LF_HOME", &home)
                .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
                .env("TEST_ARGS", temp.path().join("received-args"))
                .env("TEST_CONTEXT", temp.path().join("received-context"))
                .env("PATH", &path);
            command
        };
        let launch = || {
            let mut command = command();
            if batch {
                command.arg("-b");
            }
            command.args(["-a", "claude:sonnet"]);
            command
        };
        let failed = launch().env("REFUSE_WORKTREE", "1").output().unwrap();
        assert!(!failed.status.success());
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(stderr.contains("fixture refused worktree add"), "{stderr}");
        assert_eq!(repo.head_sha(), ahead);
        assert_eq!(
            fs::read_to_string(repo.path().join("README.md")).unwrap(),
            "tracked edit\n"
        );
        assert_eq!(
            fs::read_to_string(repo.path().join("untracked.txt")).unwrap(),
            "untracked edit\n"
        );

        let output = launch().output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        let cwd = Path::new(
            stderr
                .lines()
                .find_map(|line| {
                    line.strip_prefix("moved to `")
                        .and_then(|path| path.strip_suffix('`'))
                })
                .unwrap(),
        );
        assert!(cwd.starts_with(&managed), "{cwd:?}");
        let listed = command().args(["wt", "ls", "--json"]).output().unwrap();
        assert!(listed.status.success(), "{listed:?}");
        let reply: Value = serde_json::from_slice(&listed.stdout).unwrap();
        let workspace = reply["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["path"] == cwd.to_str().unwrap())
            .unwrap();
        assert!(workspace["id"].as_str().unwrap().starts_with("ws_"));
        assert_eq!(repo.head_sha(), upstream);
        assert_eq!(
            fs::read_to_string(cwd.join("ahead.txt")).unwrap(),
            "committed ahead\n"
        );
        assert_eq!(
            fs::read_to_string(cwd.join("README.md")).unwrap(),
            "tracked edit\n"
        );
        assert_eq!(
            fs::read_to_string(cwd.join("untracked.txt")).unwrap(),
            "untracked edit\n"
        );
        assert!(!repo.path().join("untracked.txt").exists());

        let args = fs::read_to_string(temp.path().join("received-args")).unwrap();
        assert!(args.contains("--model\nsonnet\n"), "{args}");
        assert_eq!(
            args.lines().any(|arg| arg == "--input-format"),
            batch,
            "{args}"
        );
        let prompt = fs::read_to_string(temp.path().join("received-context")).unwrap();
        assert!(prompt.contains("<lf:skill:default>"), "{prompt}");
        assert!(!prompt.contains("<lf:skill:repo/operate>"), "{prompt}");
        assert!(!prompt.contains("lf session list --json"), "{prompt}");
    }
}

#[test]
fn bare_launch_skips_a_task_owned_agent_workspace_across_harnesses() {
    use loopflow_harness::HarnessKind;
    use std::collections::HashSet;
    use std::path::PathBuf;

    let repo = TestRepo::new();
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    crate::support::seed_store(&home);
    let bin = home.join("bin");
    fs::create_dir(&bin).unwrap();
    crate::support::install_native_codex(&home.join("native"));
    for harness in HarnessKind::ALL {
        let exe = bin.join(harness.as_str());
        fs::write(
            &exe,
            r#"#!/bin/sh
if [ "${0##*/}" = codex ]; then
    case " $* " in *" --remote "*) printf 'started codex in %s\n' "$(pwd -P)" ;; esac
    exec "$LF_HOME/native/codex" "$@"
fi
if [ "$1" = --version ]; then echo 1.5.13; exit; fi
printf 'started %s in %s\n' "${0##*/}" "$(pwd -P)"
"#,
        )
        .unwrap();
        fs::set_permissions(exe, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let command = |cwd: &Path, args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lf"));
        cmd.env_clear()
            .env("HOME", &home)
            .env("LF_HOME", &home)
            .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .current_dir(cwd)
            .args(args);
        cmd
    };
    let launch = |cwd: &Path, harness: &str, extra: &[&str]| {
        let output = command(cwd, &["-a", harness]).args(extra).output().unwrap();
        assert!(output.status.success(), "{harness}: {output:?}");
        let prefix = format!("started {harness} in ");
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.strip_prefix(&prefix).map(PathBuf::from))
            .unwrap_or_else(|| panic!("{harness} did not start: {output:?}"))
    };
    let main = repo.path();
    let agent = launch(main, "agy", &[]);
    assert!(agent.starts_with(home.join("workspaces")));
    assert_eq!(agent.file_name().unwrap(), "agent");
    assert_eq!(launch(main, "agy", &[]), agent);
    let branch = loopflow_execution::git::current_branch(&agent)
        .unwrap()
        .unwrap();
    let owner = crate::support::register_task_without_pr(&home, &agent, &branch, &repo.head_sha());
    let store = &owner.store.sqlite;
    let original = store.workspace_at(&agent).unwrap().unwrap();
    assert_eq!(original.work_id.as_ref(), Some(&owner.task.id));
    fs::write(agent.join("README.md"), b"tracked\0edit").unwrap();
    fs::write(agent.join("local.txt"), b"untracked\n").unwrap();

    let mut seen = HashSet::new();
    let mut check_fresh = |cwd: PathBuf| {
        assert_eq!(cwd.parent(), agent.parent());
        let name = cwd.file_name().unwrap().to_str().unwrap();
        let suffix = name.strip_prefix("agent-").unwrap();
        assert_eq!(suffix.len(), 8);
        assert!(suffix.bytes().all(|b| b.is_ascii_hexdigit()));
        let saved = store.workspace_at(&cwd).unwrap().unwrap();
        assert!(saved.work_id.is_none());
        assert_eq!(saved.branch, format!("{branch}-{suffix}"));
        assert_eq!(
            loopflow_execution::git::current_branch(&cwd).unwrap(),
            Some(saved.branch)
        );
        assert!(seen.insert(cwd));
    };
    for harness in HarnessKind::ALL {
        check_fresh(launch(main, harness.as_str(), &[]));
    }
    std::thread::scope(|s| {
        let first = s.spawn(|| launch(main, "agy", &[]));
        check_fresh(launch(main, "agy", &[]));
        check_fresh(first.join().unwrap());
    });

    let plan = command(main, &["wt", "create", "agent", "--plan", "--json"])
        .output()
        .unwrap();
    assert!(plan.status.success(), "{plan:?}");
    let plan: Value = serde_json::from_slice(&plan.stdout).unwrap();
    assert_eq!(plan["created"], false);
    assert_eq!(plan["strategy"], "use_existing_worktree");
    assert_eq!(plan["path"], agent.to_str().unwrap());
    let explicit = command(main, &["wt", "create", "agent"]).output().unwrap();
    assert!(!explicit.status.success());
    assert!(
        String::from_utf8_lossy(&explicit.stderr).contains("already reserved"),
        "{explicit:?}"
    );

    assert_eq!(launch(&agent, "agy", &[]), agent);
    assert_eq!(
        launch(main, "agy", &["--work", owner.task.id.as_str()]),
        agent
    );
    let after = store.workspace_at(&agent).unwrap().unwrap();
    assert_eq!(after.id, original.id);
    assert_eq!(after.work_id, original.work_id);
    assert_eq!(after.branch, branch);
    assert_eq!(
        loopflow_execution::git::current_branch(&agent).unwrap(),
        Some(branch)
    );
    assert_eq!(fs::read(agent.join("README.md")).unwrap(), b"tracked\0edit");
    assert_eq!(fs::read(agent.join("local.txt")).unwrap(), b"untracked\n");
}
