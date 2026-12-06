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
        let listed = command().args(["wt", "list", "--json"]).output().unwrap();
        assert!(listed.status.success(), "{listed:?}");
        let worktrees: Vec<Value> = serde_json::from_slice(&listed.stdout).unwrap();
        let workspace = worktrees
            .iter()
            .find(|row| row["path"] == cwd.to_str().unwrap())
            .unwrap();
        assert!(workspace["workspace_id"]
            .as_str()
            .unwrap()
            .starts_with("ws_"));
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
