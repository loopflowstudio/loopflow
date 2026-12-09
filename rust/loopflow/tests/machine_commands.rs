//! Public commands with isolated stores and a simulated SSH endpoint.
use crate::support;
#[allow(dead_code)] // The transport suite also drives the daemon's failure controls.
#[path = "support/tailscale.rs"]
mod tailscale;
use std::fs;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

struct Machines {
    root: tempfile::TempDir,
    _person: support::ambient::EnvGuard,
    _env: support::EnvGuard,
}

impl Machines {
    fn new() -> Self {
        let fixture = Self::uninitialized();
        support::seed_store(&fixture.root.path().join("local"));
        fixture
    }

    fn uninitialized() -> Self {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let home = root.path().join("local");
        let remote = root.path().join("remote");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(remote.join("bin")).unwrap();
        fs::create_dir_all(remote.join(".local/bin")).unwrap();
        fs::create_dir_all(remote.join("project's checkout")).unwrap();
        fs::create_dir_all(root.path().join("bin")).unwrap();
        // Put transport doubles on the incoming PATH. The remote preamble
        // appends .local/bin to find lf, after the system tools.
        executable(
            &root.path().join("bin/ssh"),
            &format!(
                r#"#!/bin/sh
[ -e "$0.offline" ] && exit 255
for arg in "$@"; do remote_command="$arg"; done
cd '{remote}' || exit 1
exec env -i HOME='{remote}' PATH='{remote}/bin:/usr/bin:/bin' bash -c "$remote_command"
"#,
                remote = remote.display(),
            ),
        );
        // Credential side effects stay inside the fixture even on macOS.
        for program in ["gh", "security", "doppler"] {
            executable(
                &root.path().join("bin").join(program),
                "#!/bin/sh\nexit 1\n",
            );
        }
        let env = support::EnvGuard::with_home(&[], Some(&home));
        let person = support::ambient::EnvGuard::clear(&["LF_USER_NAME"]);
        std::env::set_var("LF_HOME", &home);
        std::env::set_var("LF_USER_NAME", "Jack");
        let fixture = Self {
            root,
            _person: person,
            _env: env,
        };
        fixture.remote(
            loopflow::build_info::BUILD_VERSION,
            "home_11111111111111111111111111111111",
        );
        fixture
    }

    fn remote(&self, version: &str, id: &str) {
        executable(
            &self.root.path().join("remote/.local/bin/lf"),
            &format!(
                r#"#!/bin/sh
case "$1" in
--version) echo 'lf {version}';;
machine) if [ "$2" = id ]; then echo '{id}'; else printf 'argument: %s\n' "$@"; fi;;
fail) exit 42;;
*) printf 'remote cwd: %s\n' "$PWD"; printf 'argument: %s\n' "$@";;
esac
"#
            ),
        );
    }

    fn command(&self, args: &[&str]) -> Command {
        let home = self.root.path().join("local");
        let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
        command
            .env_clear()
            .env("HOME", &home)
            .env("LF_HOME", &home)
            .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.path().join("bin").display()),
            )
            .current_dir(&home)
            .args(args);
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn terminal(&self, args: &[&str], answer: &str) -> Output {
        let mut master = -1;
        let mut slave = -1;
        // SAFETY: valid output pointers; null selects default terminal settings.
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0);
        // SAFETY: openpty returned two fresh owned descriptors.
        let mut master = unsafe { fs::File::from_raw_fd(master) };
        // SAFETY: slave is the other fresh owned descriptor from openpty.
        let slave = unsafe { fs::File::from_raw_fd(slave) };
        // No echo: what the terminal shows is lf's own output, not the answer.
        // SAFETY: slave is an open terminal descriptor; termios is written by tcgetattr.
        unsafe {
            let mut termios = std::mem::zeroed::<libc::termios>();
            assert_eq!(libc::tcgetattr(slave.as_raw_fd(), &mut termios), 0);
            termios.c_lflag &= !libc::ECHO;
            assert_eq!(
                libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &termios),
                0
            );
        }
        master.write_all(answer.as_bytes()).unwrap();
        let mut screen = master.try_clone().unwrap();
        let reader = std::thread::spawn(move || {
            let mut shown = Vec::new();
            // Reading ends with EIO once lf and its children close the terminal.
            let _ = io::Read::read_to_end(&mut screen, &mut shown);
            shown
        });
        let mut command = self.command(args);
        // SAFETY: setsid and TIOCSCTTY are async-signal-safe; stdin is the pty
        // slave, which becomes the controlling terminal with lf in its foreground.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut command, || {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut output = command
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave))
            .output()
            .unwrap();
        drop(command);
        output.stderr = reader.join().unwrap();
        output
    }

    fn missing_remote(&self) {
        let bin = self.root.path().join("remote/.local/bin");
        fs::rename(bin.join("lf"), bin.join("lf-published")).unwrap();
        // The download side effect is replaced, not the add/install/probe workflow.
        executable(
            &self.root.path().join("remote/bin/curl"),
            &format!(
                r#"#!/bin/sh
cat <<'INSTALLER'
cp '{}' '{}'
echo installed > '{}'
INSTALLER
"#,
                bin.join("lf-published").display(),
                bin.join("lf").display(),
                self.root.path().join("installed").display()
            ),
        );
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert_success(&output);
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn executable(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A stand-in `codex` that behaves as `codex login --device-auth` does: it
/// prints the page and its code, then polls until someone approves.
fn fake_codex(path: &Path) {
    executable(
        path,
        r#"#!/bin/sh
case "$1 $2" in
"login --device-auth")
  [ "$BROWSER" = true ] || exit 3
  printf '\nFollow these steps to sign in with ChatGPT using device code authorization:\n\n'
  printf '1. Open this link in your browser and sign in to your account\n   \033[94mhttps://auth.openai.com/codex/device\033[0m\n\n'
  printf '2. Enter this one-time code \033[90m(expires in 15 minutes)\033[0m\n   \033[94mABCD-1234\033[0m\n\n'
  i=0
  while [ ! -f "$HOME/codex-approved" ]; do
    i=$((i+1)); [ $i -gt 300 ] && { echo 'Error: device code expired' >&2; exit 1; }
    sleep 0.1
  done
  echo 'Logged in using ChatGPT' > "$HOME/codex-auth"
  echo 'Successfully logged in';;
"login status")
  [ -f "$HOME/codex-auth" ] && exec cat "$HOME/codex-auth"
  echo 'Not logged in' >&2; exit 1;;
"logout ")
  rm -f "$HOME/codex-auth"; echo 'Successfully logged out';;
*) exit 2;;
esac
"#,
    );
}

/// The remote runs this build of `lf` over its own store.
fn remote_lf(fixture: &Machines) {
    let remote = fixture.root.path().join("remote");
    support::seed_store(&remote.join("store"));
    executable(
        &remote.join(".local/bin/lf"),
        &format!(
            "#!/bin/sh\nexport LF_HOME='{}' LF_BIN='{}'\nexec '{}' \"$@\"\n",
            remote.join("store").display(),
            env!("CARGO_BIN_EXE_lf"),
            env!("CARGO_BIN_EXE_lf"),
        ),
    );
}

fn login_states(fixture: &Machines, args: &[&str]) -> Vec<(String, String, Value)> {
    fixture
        .json(args)
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["provider"].as_str().unwrap().to_string(),
                row["state"].as_str().unwrap().to_string(),
                row["account"].clone(),
            )
        })
        .collect()
}

#[test]
fn a_command_approver_signs_machines_in_to_codex_without_a_terminal() {
    let fixture = Machines::new();
    let root = fixture.root.path();
    let remote = root.join("remote");
    remote_lf(&fixture);
    fake_codex(&remote.join(".local/bin/codex"));
    fake_codex(&root.join("bin/codex"));
    // The approver sees the page in `LF_APPROVE_*` and approves on every Machine.
    let approve = root.join("approve");
    executable(
        &approve,
        &format!(
            r#"#!/bin/sh
printf '%s|%s|%s|%s\n' "$LF_APPROVE_PROVIDER" "$LF_APPROVE_MACHINE" "$LF_APPROVE_URL" "${{LF_APPROVE_CODE-none}}" >> '{seen}'
touch '{remote}/codex-approved' '{local}/codex-approved'
"#,
            seen = root.join("approvals").display(),
            remote = remote.display(),
            local = root.join("local").display(),
        ),
    );
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    assert_success(&fixture.run(&[
        "set",
        "--global",
        "approvers.codex.command",
        approve.to_str().unwrap(),
    ]));

    let before = login_states(&fixture, &["machine", "logins", "mini", "--json"]);
    assert_eq!(before[0].0, "claude");
    assert_ne!(before[0].1, "forwarded");
    assert_eq!(
        before[1],
        ("codex".into(), "signed_out".into(), Value::Null)
    );
    assert!(before[2..]
        .iter()
        .all(|(_, state, _)| state == "signed_out"));

    let codex = fixture.run(&["machine", "login", "codex", "mini"]);
    assert_success(&codex);
    assert_eq!(
        String::from_utf8_lossy(&codex.stdout).trim(),
        "mini: Codex signed in (ChatGPT)"
    );
    assert_eq!(
        fs::read_to_string(root.join("approvals")).unwrap().trim(),
        "codex|mini|https://auth.openai.com/codex/device|ABCD-1234"
    );

    // Claude arrives with each launch as the token `forward.env` names.
    assert_success(&fixture.run(&[
        "set",
        "--global",
        "forward.env",
        "[CLAUDE_CODE_OAUTH_TOKEN]",
    ]));
    // Named without a value here, nothing would reach a launch.
    let unset = login_states(&fixture, &["machine", "logins", "mini", "--json"]);
    assert_eq!(unset[0].1, before[0].1);
    assert_eq!(
        unset[0].2,
        Value::from("CLAUDE_CODE_OAUTH_TOKEN has no value here")
    );
    let output = fixture
        .command(&["machine", "logins", "mini", "--json"])
        .env("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat01-fixture")
        .output()
        .unwrap();
    assert_success(&output);
    let after: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(after[0]["state"], "forwarded");
    assert_eq!(after[0]["account"], "CLAUDE_CODE_OAUTH_TOKEN");
    assert_eq!(after[1]["state"], "signed_in");
    assert_eq!(after[1]["account"], "ChatGPT");

    // With no Machine named, the same login runs here.
    assert_eq!(
        login_states(&fixture, &["machine", "logins", "--json"])[1].1,
        "signed_out"
    );
    let here = fixture.run(&["machine", "login", "codex"]);
    assert_success(&here);
    assert!(String::from_utf8_lossy(&here.stdout)
        .trim()
        .ends_with(": Codex signed in (ChatGPT)"));
    assert_eq!(
        login_states(&fixture, &["machine", "logins", "--json"])[1].1,
        "signed_in"
    );
}

#[test]
fn refused_signs_in_again_only_the_machines_that_signed_out_or_refused_a_launch() {
    let fixture = Machines::new();
    let remote = fixture.root.path().join("remote");
    remote_lf(&fixture);
    fake_codex(&remote.join(".local/bin/codex"));
    fs::write(remote.join("codex-auth"), "Logged in using ChatGPT\n").unwrap();
    fs::write(remote.join("codex-approved"), "").unwrap();
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    assert_success(&fixture.run(&["set", "--global", "approvers.codex.command", "exit 0"]));
    let refused = |fixture: &Machines| {
        let output = fixture.run(&["machine", "login", "codex", "--refused"]);
        assert_success(&output);
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    assert_eq!(refused(&fixture), "No Machine needs a Codex login");

    let logout = fixture.run(&["machine", "logout", "codex", "mini"]);
    assert_success(&logout);
    assert_eq!(
        String::from_utf8_lossy(&logout.stdout).trim(),
        "mini: Codex signed out"
    );
    assert!(!remote.join("codex-auth").exists());
    assert_eq!(refused(&fixture), "mini: Codex signed in (ChatGPT)");

    // Signed in, but the last Codex launch there was refused with none since.
    // The refusal alone is what `logins` reads; its Graph step is left out.
    rusqlite::Connection::open(remote.join("store/loopflow.db"))
        .unwrap()
        .execute_batch(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO agent_limit_recoveries(lf_process_id,provider,reason,updated_at)
             VALUES('step','codex','mini has no Codex login',1);",
        )
        .unwrap();
    let rows = fixture.json(&["machine", "logins", "mini", "--json"]);
    let codex = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["provider"] == "codex")
        .unwrap();
    assert_eq!(codex["state"], "signed_in");
    assert_eq!(codex["refused"]["reason"], "mini has no Codex login");
    assert_eq!(refused(&fixture), "mini: Codex signed in (ChatGPT)");
}

#[test]
fn services_that_sign_in_here_only_never_reach_another_machine() {
    let fixture = Machines::new();
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    let reached = fixture.root.path().join("ssh-reached");
    executable(
        &fixture.root.path().join("bin/ssh"),
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", reached.display()),
    );
    let output = fixture.run(&["machine", "login", "asana", "mini"]);
    assert!(!output.status.success());
    let shown = String::from_utf8_lossy(&output.stderr);
    assert!(
        shown.contains("Asana signs in on each Machine itself; run `lf machine login asana` there"),
        "{shown}"
    );
    assert!(!reached.exists());

    // Claude reaches other Machines only as a forwarded token.
    let output = fixture.run(&["machine", "login", "claude", "mini"]);
    assert!(!output.status.success());
    let shown = String::from_utf8_lossy(&output.stderr);
    assert!(
        shown.contains(
            "Claude reaches mini as a forwarded token: run `claude setup-token`, store it with \
             `doppler secrets set CLAUDE_CODE_OAUTH_TOKEN`, and add CLAUDE_CODE_OAUTH_TOKEN to `forward.env`"
        ),
        "{shown}"
    );
    let output = fixture.run(&["machine", "login", "claude", "--refused"]);
    assert!(!output.status.success());
    assert!(!reached.exists());

    let output = fixture.run(&[
        "ondemand",
        "add",
        "quote",
        "--provider",
        "daytona",
        "--vcpus",
        "4",
        "--memory-gb",
        "8",
        "--max",
        "1",
        "--max-usd-per-hour",
        "1",
        "--logins",
        "codex,doppler",
    ]);
    assert!(!output.status.success());
    let shown = String::from_utf8_lossy(&output.stderr);
    assert!(
        shown.contains("Doppler signs in on each Machine itself"),
        "{shown}"
    );
    let listed = fixture.run(&["ondemand", "list"]);
    assert!(
        !String::from_utf8_lossy(&listed.stdout).contains("quote"),
        "{listed:?}"
    );
}

#[test]
fn a_refusing_approver_leaves_the_machine_signed_out() {
    let fixture = Machines::new();
    fake_codex(&fixture.root.path().join("remote/.local/bin/codex"));
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    assert_success(&fixture.run(&["set", "--global", "approvers.codex.command", "exit 7"]));
    let output = fixture.run(&["machine", "login", "codex", "mini"]);
    assert!(!output.status.success());
    let shown = String::from_utf8_lossy(&output.stderr);
    assert!(
        shown.contains("the approver for Codex exited with exit status: 7; mini was not signed in"),
        "{shown}"
    );
    assert!(!fixture.root.path().join("remote/codex-auth").exists());
}

#[test]
fn modal_ondemand_list_records_the_sizing_mode_before_any_rental() {
    let fixture = Machines::new();
    for (name, flags) in [("burst", &[][..]), ("reserved", &["--reserved"][..])] {
        let mut args = vec![
            "ondemand",
            "add",
            name,
            "--provider",
            "modal",
            "--vcpus",
            "8",
            "--memory-gb",
            "16",
            "--max",
            "1",
            "--max-usd-per-hour",
            "1.00",
        ];
        args.extend_from_slice(flags);
        assert_success(&fixture.run(&args));
    }

    let listings = fixture.json(&["ondemand", "list", "--json"]);
    let listings = listings.as_array().unwrap();
    assert_eq!(listings.len(), 2);
    for listing in listings {
        assert_eq!(listing["hardware"]["modal_sizing"], listing["name"]);
        assert!(listing["rentals"].as_array().unwrap().is_empty());
    }
}

#[test]
fn remote_file_input_reaches_the_command_without_replacing_the_transport_script() {
    let fixture = Machines::new();
    fixture.json(&["machine", "add", "mini", "--json"]);
    executable(
        &fixture.root.path().join("remote/.local/bin/lf"),
        "#!/bin/sh\ncat\n",
    );
    let mut child = fixture
        .command(&[
            "--machine",
            "mini",
            "task",
            "save",
            "task_00000000000000000000000000000001",
            "draft.txt",
            "--revision",
            "observed",
            "--json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let draft = "Unicode λ; literal $(not-a-command)\nsecond line\n";
    child
        .stdin
        .take()
        .unwrap()
        .write_all(draft.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_success(&output);
    assert_eq!(String::from_utf8(output.stdout).unwrap(), draft);
}

#[test]
fn remote_session_open_returns_a_local_viewer_of_the_owners_session() {
    let fixture = Machines::new();
    let machine = fixture.json(&["machine", "add", "mini", "--json"]);
    let mut record: Value = serde_json::from_str::<Vec<Value>>(include_str!(
        "../../../tests/fixtures/dto/sessions.json"
    ))
    .unwrap()
    .remove(0);
    record["workspace"]["machine_id"] = machine["id"].clone();
    record["open_argv"] = serde_json::json!([
        "/usr/bin/env",
        "LF_HOME=/remote/private home",
        "/bin/sh",
        "-c",
        "stty -echo; printf '%s\\n' \"$LF_HOME\" \"$1\"; read -r line; printf '%s\\n' \"$line\"",
        "fixture",
        "literal ' quote"
    ]);
    let id = record["id"].as_str().unwrap().to_string();
    executable(
        &fixture.root.path().join("remote/.local/bin/lf"),
        &format!("#!/bin/sh\ncat <<'RECORD'\n{record}\nRECORD\n"),
    );
    let opened = fixture.json(&[
        "--machine",
        "mini",
        "session",
        "resume",
        &id,
        "--unfocused",
        "--prepare",
        "--json",
    ]);
    let argv = opened["open_argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect::<Vec<_>>();
    // The viewer opens here; this Machine's server attaches it on mini.
    assert_eq!(
        argv,
        [
            env!("CARGO_BIN_EXE_lf"),
            "open",
            "--machine",
            machine["id"].as_str().unwrap(),
            "--session",
            id.as_str(),
            "--here",
        ]
    );
    for target in [
        vec!["session", "resume", id.as_str()],
        vec!["session", "resume"],
        vec!["resume", id.as_str()],
        vec!["resume"],
    ] {
        let mut arguments = vec!["--machine", "mini"];
        arguments.extend(target);
        arguments.push("--prepare");
        let output = fixture.command(&arguments).output().unwrap();
        assert_success(&output);
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(shlex::split(text.trim()).unwrap(), argv);
        arguments.push("--json");
        assert_eq!(fixture.json(&arguments)["open_argv"], opened["open_argv"]);
    }
    assert_eq!(opened["workspace"], record["workspace"]);
}

#[test]
fn bare_connect_in_the_repository_opens_its_session_on_your_session_machine() {
    let fixture = Machines::new();
    let machine = fixture.json(&["machine", "add", "mini", "--json"]);
    let repo = loopflow_test_support::TestRepo::new();
    let path = repo.path().canonicalize().unwrap();
    let identity = fixture
        .command(&["config", "repository"])
        .current_dir(&path)
        .output()
        .unwrap();
    assert_success(&identity);
    let repository = String::from_utf8(identity.stdout)
        .unwrap()
        .trim()
        .to_string();
    let set = fixture
        .command(&[
            "--repo",
            path.to_str().unwrap(),
            "set",
            "machine.session",
            "mini",
        ])
        .current_dir(&path)
        .output()
        .unwrap();
    assert_success(&set);
    let name = path.file_name().unwrap().to_str().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&set.stdout).trim(),
        format!("{name}: machine.session saved")
    );

    let mut record: Value = serde_json::from_str::<Vec<Value>>(include_str!(
        "../../../tests/fixtures/dto/sessions.json"
    ))
    .unwrap()
    .remove(0);
    record["workspace"]["machine_id"] = machine["id"].clone();
    let log = fixture.root.path().join("remote/arguments");
    executable(
        &fixture.root.path().join("remote/.local/bin/lf"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\ncat <<'RECORD'\n{record}\nRECORD\n",
            log.display()
        ),
    );
    let opened = fixture
        .command(&["resume", "--prepare", "--json"])
        .current_dir(&path)
        .output()
        .unwrap();
    assert_success(&opened);
    let arguments = fs::read_to_string(&log).unwrap();
    let arguments = arguments.lines().collect::<Vec<_>>();
    let at = arguments
        .iter()
        .position(|arg| *arg == "--repo-id")
        .unwrap();
    assert_eq!(arguments[at + 1], repository);
    assert_eq!(
        arguments.iter().filter(|arg| **arg == "--repo-id").count(),
        1
    );
    assert!(
        arguments
            .windows(2)
            .any(|pair| pair == ["session", "attach"]),
        "{arguments:?}"
    );
}

#[test]
fn add_alias_rename_connect_and_remove_preserve_identity() {
    let fixture = Machines::new();
    let added = fixture.json(&["machine", "add", "mini", "--json"]);
    assert_eq!(added["label"], "mini");
    assert_eq!(added["route"], "mini");
    // A Machine is the person's, across repositories: it names no checkout.
    assert!(added.get("repo").is_none());
    assert_eq!(
        fixture.json(&["machine", "list", "mini", "--json"])[0]["id"],
        added["id"]
    );
    let repeated = fixture.json(&["machine", "add", "mini", "--json"]);
    assert_eq!(added["id"], repeated["id"]);
    assert_eq!(added["created_at"], repeated["created_at"]);
    let statuses = fixture.json(&["machine", "status", "mini", "--json"]);
    assert_eq!(
        statuses[0]["remote_version"],
        loopflow::build_info::BUILD_VERSION
    );
    assert_eq!(
        statuses[0]["local_version"],
        loopflow::build_info::BUILD_VERSION
    );
    assert!(statuses[0]["error"].is_null());
    assert_success(&fixture.run(&["machine", "rename", "mini", "builder"]));
    let connected = fixture.run(&["--machine", "builder", "session", "list"]);
    assert_success(&connected);
    assert!(!String::from_utf8_lossy(&connected.stderr).contains("versions differ"));
    let text = String::from_utf8_lossy(&connected.stdout);
    assert!(text.contains("argument: session"), "{text}");
    assert_eq!(
        fixture.run(&["--machine", "builder", "fail"]).status.code(),
        Some(42)
    );
    assert_success(&fixture.run(&["machine", "remove", "builder"]));
    let listed = fixture.json(&["machine", "list", "--json"]);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["route"], "local");
    assert_eq!(listed[0]["hub"], true);
    assert!(!fixture
        .run(&["--machine", "builder", "session", "list"])
        .status
        .success());
    let db = rusqlite::Connection::open(fixture.root.path().join("local/loopflow.db")).unwrap();
    let retained: String = db
        .query_row(
            "SELECT id FROM machines WHERE id=?1",
            [added["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(retained, added["id"].as_str().unwrap());
    // A replacement at the same destination can be explicitly added after removal.
    fixture.remote(
        loopflow::build_info::BUILD_VERSION,
        "home_22222222222222222222222222222222",
    );
    assert_success(&fixture.run(&["machine", "add", "mini"]));
}

#[test]
fn status_reads_the_same_build_as_the_same_version() {
    let fixture = Machines::new();
    // `lf --version` prints the build version with its label.
    fixture.remote(
        loopflow::build_info::VERSION_LINE,
        "home_11111111111111111111111111111111",
    );
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    let output = fixture.run(&["machine", "status", "mini"]);
    assert_success(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("versions differ"), "{stderr}");
    let statuses = fixture.json(&["machine", "status", "mini", "--json"]);
    assert_eq!(
        statuses[0]["remote_version"],
        loopflow::build_info::BUILD_VERSION
    );
}

#[test]
fn status_reports_version_mismatch_and_unreachable_without_prompting() {
    let fixture = Machines::new();
    fixture.remote("0.0.1", "home_11111111111111111111111111111111");
    let output = fixture.run(&["machine", "add", "ssh://jack@mini:2222"]);
    assert_success(&output);
    assert!(String::from_utf8_lossy(&output.stderr).contains("versions differ"));
    let statuses = fixture.json(&["machine", "status", "mini", "--json"]);
    assert_eq!(statuses[0]["remote_version"], "0.0.1");
    assert!(statuses[0]["update_command"]
        .as_str()
        .unwrap()
        .contains("lf install"));
    executable(&fixture.root.path().join("remote/.local/bin/lf"), "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'lf 0.0.1'; else echo 'unknown machine command' >&2; exit 2; fi\n");
    let statuses = fixture.json(&["machine", "status", "mini", "--json"]);
    assert_eq!(statuses[0]["remote_version"], "0.0.1");
    assert!(statuses[0]["error"]
        .as_str()
        .unwrap()
        .contains("identity probe failed"));
    let connect = fixture.run(&["--machine", "mini", "session", "list"]);
    assert!(!connect.status.success());
    assert!(String::from_utf8_lossy(&connect.stderr).contains("unknown machine command"));
    executable(
        &fixture.root.path().join("bin/ssh"),
        "#!/bin/sh\necho 'key unavailable' >&2\nexit 255\n",
    );
    let statuses = fixture.json(&["machine", "status", "--json"]);
    assert!(statuses[0]["error"]
        .as_str()
        .unwrap()
        .contains("key unavailable"));
    assert!(statuses[0]["remote_version"].is_null());
}

#[test]
fn explicit_machine_dispatch_requires_registration_but_does_not_preflight_identity() {
    let fixture = Machines::uninitialized();
    let unregistered = fixture.run(&["--machine", "mini", "session", "list"]);
    assert!(!unregistered.status.success());
    let error = String::from_utf8_lossy(&unregistered.stderr);
    assert!(error.contains("not added"), "{error}");
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    fixture.remote(
        loopflow::build_info::BUILD_VERSION,
        "home_22222222222222222222222222222222",
    );
    let output = fixture.run(&["--machine", "mini", "session", "list"]);
    assert_success(&output);
    assert!(String::from_utf8_lossy(&output.stdout).contains("remote cwd"));
    assert!(!fixture
        .run(&["machine", "observe", "anything", "mini"])
        .status
        .success());
}

#[test]
fn failures_name_the_recovery_without_prompting_or_registering() {
    // Each diagnostic's recovery is a row in `ssh::dispatch_tests`.
    let fixture = Machines::new();
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    executable(
        &fixture.root.path().join("bin/ssh"),
        "#!/bin/sh\necho 'Permission denied (publickey).' >&2\nexit 255\n",
    );
    let status = fixture.json(&["machine", "status", "--json"]);
    let error = status[0]["error"].as_str().unwrap();
    assert!(error.contains("needs-sign-in"), "{error}");
    assert!(error.contains("Permission denied (publickey)."), "{error}");
    let add = fixture.run(&["machine", "add", "other"]);
    assert!(!add.status.success());
    assert!(String::from_utf8_lossy(&add.stderr).contains("needs-sign-in"));
    assert_eq!(
        fixture
            .json(&["machine", "list", "--json"])
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn missing_lf_never_installs_from_status_batch_json_or_nonterminal() {
    let fixture = Machines::new();
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    fixture.missing_remote();
    let status = fixture.json(&["machine", "status", "--json"]);
    let error = status[0]["error"].as_str().unwrap();
    assert!(error.contains("no lf on the remote"), "{error}");
    assert!(error.contains("install.sh"), "{error}");
    assert!(!fixture.run(&["machine", "add", "mini"]).status.success());
    assert!(!fixture
        .terminal(&["-b", "machine", "add", "mini"], "\n")
        .status
        .success());
    assert!(!fixture
        .terminal(&["machine", "add", "mini", "--json"], "\n")
        .status
        .success());
    assert!(!fixture.root.path().join("installed").exists());
}

#[test]
fn interactive_add_offers_install_defaults_yes_and_records_the_new_identity() {
    let fixture = Machines::new();
    fixture.missing_remote();
    assert!(!fixture
        .terminal(&["machine", "add", "mini"], "n\n")
        .status
        .success());
    assert!(!fixture.root.path().join("installed").exists());
    let listed = fixture.json(&["machine", "list", "--json"]);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["route"], "local");
    assert_success(&fixture.terminal(&["machine", "add", "mini"], "\n"));
    assert!(fixture.root.path().join("installed").exists());
    let machines = fixture.json(&["machine", "list", "--json"]);
    assert_eq!(machines[0]["id"], "home_11111111111111111111111111111111");
    fs::remove_file(fixture.root.path().join("installed")).unwrap();
    assert_success(&fixture.terminal(&["machine", "add", "mini"], "\n"));
    assert!(!fixture.root.path().join("installed").exists());
}

#[test]
fn broken_existing_lf_and_failed_installer_do_not_register_a_machine() {
    let fixture = Machines::new();
    fixture.missing_remote();
    let bin = fixture.root.path().join("remote/.local/bin");
    executable(&bin.join("lf"), "#!/bin/sh\nexit 127\n");
    assert!(!fixture
        .terminal(&["machine", "add", "mini"], "\n")
        .status
        .success());
    assert!(!fixture.root.path().join("installed").exists());
    fs::remove_file(bin.join("lf")).unwrap();
    let attempted = fixture.root.path().join("installer-attempted");
    executable(
        &fixture.root.path().join("remote/bin/curl"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"touch '{}'\" 'exit 1'\n",
            attempted.display()
        ),
    );
    assert!(!fixture
        .terminal(&["machine", "add", "mini"], "y\n")
        .status
        .success());
    assert!(attempted.exists());
    let listed = fixture.json(&["machine", "list", "--json"]);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["route"], "local");
}

#[test]
fn selecting_the_current_machine_executes_locally() {
    let fixture = Machines::new();
    let local = fixture.json(&["machine", "id", "--json"]);
    let output = fixture.run(&[
        "--machine",
        local["id"].as_str().unwrap(),
        "config",
        "catalog",
        "--json",
    ]);
    assert_success(&output);
    let definitions: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(definitions
        .as_array()
        .unwrap()
        .iter()
        .any(|definition| definition["key"] == "machine"));
}

#[test]
fn remote_task_promotion_needs_no_provider_account() {
    let fixture = Machines::new();
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    let prefix = ["--machine", "mini"];
    for operation in [
        vec![
            "task",
            "create",
            "--title",
            "Prototype",
            "--session",
            "remote-session",
        ],
        vec!["session", "bind", "remote-session", "--task", "LOO-12"],
    ] {
        let args = [prefix.as_slice(), operation.as_slice()].concat();
        let output = fixture.run(&args);
        assert_success(&output);
        let stdout = String::from_utf8_lossy(&output.stdout);
        for arg in operation {
            assert!(stdout.contains(&format!("argument: {arg}\n")), "{stdout}");
        }
    }
}

#[test]
fn remote_command_exit_reaches_the_local_caller() {
    let fixture = Machines::new();
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    let output = fixture
        .command(&["--machine", "mini", "fail"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("Error:"));
}

#[test]
fn machine_add_on_the_remote_updates_only_its_registry() {
    let fixture = Machines::new();
    let remote = fixture.root.path().join("remote");
    support::seed_store(&remote.join("store"));
    executable(
        &remote.join(".local/bin/lf"),
        &format!(
            "#!/bin/sh\nexport LF_HOME='{}' LF_BIN='{}'\nexec '{}' \"$@\"\n",
            remote.join("store").display(),
            env!("CARGO_BIN_EXE_lf"),
            env!("CARGO_BIN_EXE_lf"),
        ),
    );
    executable(
        &remote.join("bin/ssh"),
        &format!(
            "#!/bin/sh\nprintf 'lf {}\\nhome_33333333333333333333333333333333\\n'\n",
            loopflow::build_info::BUILD_VERSION
        ),
    );
    let mini = fixture.json(&["machine", "add", "mini", "--json"]);
    let added = fixture.json(&["--machine", "mini", "machine", "add", "third", "--json"]);
    // The new alias belongs to the executor's saved profile. Direct remote work
    // sees it; a forwarded request continues using the origin's declarations.
    let output = fixture
        .command(&["machine", "list", "--json"])
        .env("HOME", &remote)
        .env("LF_HOME", remote.join("store"))
        .output()
        .unwrap();
    assert_success(&output);
    let remote_machines: Value = serde_json::from_slice(&output.stdout).unwrap();
    let remote_machines = remote_machines.as_array().unwrap();
    assert_eq!(remote_machines.len(), 3);
    for (label, id) in [("mini", &mini["id"]), ("third", &added["id"])] {
        assert!(remote_machines
            .iter()
            .any(|machine| machine["label"] == label && &machine["id"] == id));
    }
    let local = fixture.json(&["machine", "list", "--json"]);
    assert_eq!(local.as_array().unwrap().len(), 2);
    assert_eq!(local[0]["label"], "mini");
}

/// Two actual CLIs joined by the fixture's local-only SSH substitute.
fn preview_machines() -> Machines {
    use loopflow_execution::store::{machines, open_sqlite};

    let fixture = Machines::new();
    let remote = fixture.root.path().join("remote");
    support::seed_store(&remote.join("store"));
    let remote_store = open_sqlite(&remote.join("store/loopflow.db")).unwrap();
    let local_store = open_sqlite(&fixture.root.path().join("local/loopflow.db")).unwrap();
    let mini = machines::local_machine(&remote_store).unwrap();
    machines::add_machine(&local_store, &mini.id, "mini", "mini").unwrap();
    executable(
        &remote.join(".local/bin/lf"),
        &format!(
            "#!/bin/sh\nexport LF_HOME='{}' LF_BIN='{}'\nexec '{}' \"$@\"\n",
            remote.join("store").display(),
            env!("CARGO_BIN_EXE_lf"),
            env!("CARGO_BIN_EXE_lf"),
        ),
    );
    assert_success(&fixture.run(&["set", "--global", "default_agent", "codex"]));
    for bin in [fixture.root.path().join("bin"), remote.join(".local/bin")] {
        for program in ["gh", "security", "doppler", "claude", "codex", "opencode"] {
            executable(
                &bin.join(program),
                &format!(
                    "#!/bin/sh\necho '{program}' >> '{}'\nexit 91\n",
                    fixture.root.path().join("forbidden-effect").display()
                ),
            );
        }
    }
    fixture
}

fn checkpoint_bytes(path: &Path) -> Vec<u8> {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    fs::read(path).unwrap()
}

#[test]
fn remote_preview_resolves_repository_on_selected_machine_without_launch_effects() {
    let fixture = preview_machines();
    let remote = fixture.root.path().join("remote");
    let repo = remote.join("projects/project's checkout");
    fs::create_dir_all(repo.join(".lf/skills")).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .arg(&repo)
        .status()
        .unwrap()
        .success());
    fs::write(
        repo.join(".lf/skills/probe.md"),
        "Read the remote-only marker.",
    )
    .unwrap();
    fs::write(
        repo.join(".lf/config.yaml"),
        "diff: false\ndiff_files: false\npaste: false\n",
    )
    .unwrap();
    fs::write(remote.join("store/config.yaml"), "repo_root: ~/projects\n").unwrap();
    // A conflicting caller preference must not resolve the destination path.
    loopflow_execution::config::files::update(
        &fixture.root.path().join("local/config.yaml"),
        |value| {
            value["repo_root"] = "/not-the-remote-root".into();
            Ok(())
        },
    )
    .unwrap();
    let local_db = fixture.root.path().join("local/loopflow.db");
    let remote_db = remote.join("store/loopflow.db");
    let local_before = checkpoint_bytes(&local_db);
    let remote_before = checkpoint_bytes(&remote_db);
    let expected_id: String = rusqlite::Connection::open(&remote_db)
        .unwrap()
        .query_row("SELECT id FROM machines WHERE is_local=1", [], |row| {
            row.get(0)
        })
        .unwrap();
    let selected_path = repo.canonicalize().unwrap();
    for selector in [
        "project's checkout",
        "~/projects/project's checkout",
        "./projects/project's checkout",
        repo.to_str().unwrap(),
    ] {
        let output = fixture
            .command(&[
                "--machine",
                "mini",
                "--repo",
                selector,
                "skill",
                "probe",
                "literal 'draft'; $(false)",
                "--context",
                "--explain",
                "--json",
            ])
            .output()
            .unwrap();
        assert_success(&output);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["resolution"]["machine"]["value"], expected_id);
        assert_eq!(
            report["resolution"]["repository_path"]["value"],
            selected_path.to_str().unwrap()
        );
        assert_eq!(report["resolution"]["task"]["state"], "unbound");
        assert_eq!(report["input"]["checkout"], selected_path.to_str().unwrap());
        assert!(report["input"]["task_prompt"]
            .as_str()
            .unwrap()
            .contains("remote-only marker"));
        assert!(report["input"]["task_prompt"]
            .as_str()
            .unwrap()
            .contains("literal 'draft'; $(false)"));
    }
    let missing = fixture.json(&[
        "--machine",
        "mini",
        "--repo",
        "project's checkout",
        "--task",
        "UNKNOWN-427",
        "--explain",
        "--json",
    ]);
    assert_eq!(missing["machine"]["value"], expected_id);
    assert_eq!(missing["task"]["state"], "unavailable");
    assert!(missing["task"]["reason"]
        .as_str()
        .unwrap()
        .contains("UNKNOWN-427"));
    let text = fixture.run(&[
        "--machine",
        "mini",
        "--repo",
        "project's checkout",
        "--task",
        "UNKNOWN-427",
        "--explain",
    ]);
    assert_success(&text);
    assert!(String::from_utf8_lossy(&text.stdout).contains("Task: unavailable:"));
    assert_eq!(
        checkpoint_bytes(&local_db),
        local_before,
        "preview mutated caller registry"
    );
    assert_eq!(
        checkpoint_bytes(&remote_db),
        remote_before,
        "preview mutated destination registry"
    );
    assert!(!fixture.root.path().join("forbidden-effect").exists());
    assert!(!repo.join(".lf/tmp").exists());
    assert!(!remote.join(".codex").exists());
    assert!(!remote.join(".claude").exists());
}

#[test]
fn remote_preview_preserves_absent_corrupt_and_changed_machine_evidence() {
    let fixture = preview_machines();
    let local_db = fixture.root.path().join("local/loopflow.db");
    let remote_db = fixture.root.path().join("remote/store/loopflow.db");
    let local_before = checkpoint_bytes(&local_db);
    let remote_before = checkpoint_bytes(&remote_db);
    fs::remove_file(&remote_db).unwrap();
    let absent = fixture.run(&["--machine", "mini", "--explain", "--json"]);
    assert!(!absent.status.success());
    assert!(String::from_utf8_lossy(&absent.stderr).contains("Machine identity unavailable"));
    assert!(
        !remote_db.exists(),
        "preview initialized the missing Machine"
    );
    fs::write(&remote_db, b"not a database").unwrap();
    let corrupt = fixture.run(&["--machine", "mini", "--explain"]);
    assert!(!corrupt.status.success());
    assert_eq!(fs::read(&remote_db).unwrap(), b"not a database");
    fs::write(&remote_db, &remote_before).unwrap();
    {
        let db = rusqlite::Connection::open(&remote_db).unwrap();
        db.execute(
            "UPDATE machines SET id='home_99999999999999999999999999999999' WHERE is_local=1",
            [],
        )
        .unwrap();
    }
    let changed_before = checkpoint_bytes(&remote_db);
    let changed = fixture.run(&["--machine", "mini", "--explain"]);
    assert!(!changed.status.success());
    assert!(String::from_utf8_lossy(&changed.stderr).contains("expected Machine"));
    assert_eq!(checkpoint_bytes(&remote_db), changed_before);
    assert_eq!(checkpoint_bytes(&local_db), local_before);
    assert!(!fixture.root.path().join("forbidden-effect").exists());
}

#[test]
fn addressed_commands_validate_identity_before_reads_writes_and_forwarding() {
    let fixture = preview_machines();
    let local_db = fixture.root.path().join("local/loopflow.db");
    let remote_db = fixture.root.path().join("remote/store/loopflow.db");
    let local_before = checkpoint_bytes(&local_db);
    let remote_before = checkpoint_bytes(&remote_db);
    for args in [
        vec!["--help"],
        vec!["--version"],
        vec!["work", "list", "--named", "--json"],
        vec!["--repo", "/unavailable", "--explain"],
        vec!["machine", "rename", "mini", "changed"],
        vec!["self", "doctor", "--json"],
        vec!["task", "run", "UNKNOWN-427"],
        vec!["--machine", "mini", "machine", "list", "--json"],
    ] {
        let output = fixture
            .command(&args)
            .env(
                "LF_EXPECTED_MACHINE_ID",
                "home_99999999999999999999999999999999",
            )
            .output()
            .unwrap();
        assert!(!output.status.success(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("expected Machine"),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stdout.is_empty(), "{args:?}");
    }
    assert_eq!(checkpoint_bytes(&local_db), local_before);
    assert_eq!(checkpoint_bytes(&remote_db), remote_before);
    assert!(!fixture.root.path().join("forbidden-effect").exists());
}

#[test]
fn remote_preview_connection_failure_never_falls_back_to_local_execution() {
    let fixture = preview_machines();
    let local_db = fixture.root.path().join("local/loopflow.db");
    let before = checkpoint_bytes(&local_db);
    executable(
        &fixture.root.path().join("bin/ssh"),
        "#!/bin/sh\nexit 255\n",
    );
    let output = fixture.run(&["--machine", "mini", "--context", "skill", "debug"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unreachable"));
    assert!(output.stdout.is_empty());
    assert_eq!(checkpoint_bytes(&local_db), before);
    assert!(!fixture.root.path().join("forbidden-effect").exists());
}

#[test]
fn remote_preview_uses_the_same_work_for_explicit_and_inferred_task_selection() {
    let fixture = preview_machines();
    let repo = loopflow_test_support::TestRepo::new();
    support::bind_task_planning(&repo);
    repo.create_branch("remote-preview");
    let remote_store = fixture.root.path().join("remote/store");
    let registered = support::register_task_with_pr(
        &remote_store,
        &repo.path().canonicalize().unwrap(),
        "remote-preview",
        &repo.head_sha(),
    );
    support::record_graph(
        &remote_store,
        repo.path(),
        "prior",
        "prior-step",
        "succeeded",
    );
    let local_db = fixture.root.path().join("local/loopflow.db");
    let remote_db = remote_store.join("loopflow.db");
    let local_before = checkpoint_bytes(&local_db);
    let remote_before = checkpoint_bytes(&remote_db);
    let read = |args: &[&str]| {
        let mut command = vec!["--machine", "mini", "--repo", repo.path().to_str().unwrap()];
        command.extend(args);
        fixture.json(&command)
    };
    let explicit = read(&["task", "run", "INF-123", "--explain", "--json"]);
    let inferred = read(&["task", "run", "--explain", "--json"]);
    for report in [&explicit, &inferred] {
        assert_eq!(
            report["resolution"]["task"]["value"],
            registered.task.id.as_str()
        );
        assert_eq!(
            report["resolution"]["checkout"]["value"],
            repo.path().canonicalize().unwrap().to_str().unwrap()
        );
    }
    assert_eq!(explicit["action"], inferred["action"]);
    assert_eq!(explicit["impediments"], inferred["impediments"]);
    assert_eq!(checkpoint_bytes(&local_db), local_before);
    assert_eq!(checkpoint_bytes(&remote_db), remote_before);
    assert!(!fixture.root.path().join("forbidden-effect").exists());
}

#[test]
fn task_run_open_resolves_remote_selectors_before_opening_locally() {
    let fixture = Machines::new();
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    let home = fixture.root.path().join("local");
    let here = loopflow_test_support::TestRepo::new();
    let selected = loopflow_test_support::TestRepo::new();
    for repo in [&here, &selected] {
        support::bind_task_planning(repo);
        repo.create_branch("opening");
    }
    loopflow_execution::git::scratch::ensure(here.path()).unwrap();
    here.create_file(".lf/scratch/plan.md", "Notes from the other Task");
    let local = support::register_task_without_pr(
        &home,
        &here.path().canonicalize().unwrap(),
        "opening",
        &here.head_sha(),
    );
    let target = support::register_task_without_pr(
        &home,
        &selected.path().canonicalize().unwrap(),
        "opening",
        &selected.head_sha(),
    );
    assert_ne!(local.task.id, target.task.id);
    // Both repositories call their Task INF-123. The local cwd selects the
    // other Task; the remote response must carry the exact identity back.
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    db.execute(
        "INSERT INTO agent_sessions(
            id,title,title_source,created_at,input_published,interactive,task_id,wave_id,cwd,provider
         ) VALUES('remote-selected-primary','Task conversation','generated',unixepoch(),1,1,?1,?2,?3,'claude')",
        rusqlite::params![
            target.task.id.as_str(),
            target.task.wave_id.as_ref().unwrap().as_str(),
            selected.path().to_str().unwrap(),
        ],
    )
    .unwrap();
    db.execute(
        "INSERT OR REPLACE INTO task_primary_sessions(task_id,session_id) VALUES(?1,'remote-selected-primary')",
        [target.task.id.as_str()],
    )
    .unwrap();
    db.execute(
        "UPDATE agent_sessions SET task_id=?1,wave_id=(SELECT p.wave_id FROM tasks t LEFT JOIN projects p ON p.id=t.project_id WHERE t.id=?1) WHERE id='remote-selected-primary'",
        [target.task.id.as_str()],
    )
    .unwrap();
    let resolution = fixture
        .command(&["--task", target.task.id.as_str(), "--explain", "--json"])
        .current_dir(selected.path())
        .output()
        .unwrap();
    assert_success(&resolution);
    let resolution: Value = serde_json::from_slice(&resolution.stdout).unwrap();
    assert_eq!(resolution["task"]["value"], target.task.id.as_str());
    let remote = fixture.root.path().join("remote");
    fs::write(
        remote.join("selection.json"),
        serde_json::to_vec(&serde_json::json!({
            "resolution": resolution, "action": null, "impediments": [], "unavailable": []
        }))
        .unwrap(),
    )
    .unwrap();
    // Simulate the remote command at the SSH boundary. These paths and
    // worktree names deliberately do not exist on the presentation Machine.
    executable(
        &remote.join(".local/bin/lf"),
        &format!(
            r#"#!/bin/sh
case "$1 $2" in
  '--version ') echo 'lf {version}'; exit 0;;
  'machine id') echo 'home_11111111111111111111111111111111'; exit 0;;
esac
case " $* " in
  *' --explain '*)
    test -e "$HOME/launched" || exit 91
    test ! -e "$HOME/read-fails" || exit 93
    cat "$HOME/selection.json";;
  *' task run '*)
    test -z "$LF_TASK_SCRATCH" || exit 94
    touch "$HOME/launched"
    echo 'Task INF-123 waits at review';;
  *) exit 92;;
esac
"#,
            version = loopflow::build_info::BUILD_VERSION
        ),
    );
    let attach = home.join("lf-attach");
    executable(
        &attach,
        &format!(
            r#"#!/bin/sh
if [ "$1 $2" = 'session resume' ]; then
  printf '%s\n' "$3" > "$LF_HOME/opened"
  pwd -P > "$LF_HOME/opened-cwd"
  exit 0
fi
exec '{}' "$@"
"#,
            env!("CARGO_BIN_EXE_lf")
        ),
    );
    for selection in [
        vec!["task", "run", "INF-123", "--open"],
        vec!["task", "run", "--open"],
        vec!["task", "run", "--open", "--json"],
        vec!["task", "run", "--open", "--", "INF-123"],
        vec!["--cwd", "/remote-only/checkout", "task", "run", "--open"],
        vec!["--wt", "remote-worktree", "task", "run", "--open"],
    ] {
        let mut args = vec!["--machine", "mini", "--repo", "/remote-only/repo"];
        args.extend(selection);
        let output = fixture
            .command(&args)
            .current_dir(here.path())
            .env("LF_BIN", &attach)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&output);
        assert_eq!(
            fs::read_to_string(home.join("opened"))
                .unwrap_or_else(|error| panic!("{args:?}: {error}; {output:?}"))
                .trim(),
            "remote-selected-primary"
        );
        assert_eq!(
            fs::read_to_string(home.join("opened-cwd")).unwrap().trim(),
            selected.path().canonicalize().unwrap().to_str().unwrap()
        );
        fs::remove_file(home.join("opened")).unwrap();
        fs::remove_file(remote.join("launched")).unwrap();
    }
    fs::write(remote.join("read-fails"), "").unwrap();
    let output = fixture
        .command(&[
            "--machine",
            "mini",
            "--repo",
            "/remote-only/repo",
            "task",
            "run",
            "--open",
        ])
        .current_dir(here.path())
        .env("LF_BIN", &attach)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(remote.join("launched").exists());
    assert!(!home.join("opened").exists());
    assert!(String::from_utf8_lossy(&output.stderr).contains("selection could not be read"));
}

#[test]
fn graph_context_preview_reads_selected_machine_graph_without_executing_steps() {
    let fixture = preview_machines();
    let remote = fixture.root.path().join("remote");
    let repo = remote.join("projects/preview");
    fs::create_dir_all(repo.join(".lf/skills")).unwrap();
    fs::create_dir_all(repo.join(".lf/graphs")).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .arg(&repo)
        .status()
        .unwrap()
        .success());
    fs::write(remote.join("store/config.yaml"), "repo_root: ~/projects\n").unwrap();
    loopflow_execution::config::files::update(
        &fixture.root.path().join("local/config.yaml"),
        |value| {
            value["repo_root"] = "/caller-only".into();
            Ok(())
        },
    )
    .unwrap();
    fs::write(
        repo.join(".lf/config.yaml"),
        "diff: false\ndiff_files: false\npaste: false\n",
    )
    .unwrap();
    for (skill, body) in [
        ("route", "Remote router input."),
        ("work", "Future work input must not be assembled."),
        ("decide", "Future decision input."),
    ] {
        fs::write(repo.join(format!(".lf/skills/{skill}.md")), body).unwrap();
    }
    fs::write(
        repo.join(".lf/graphs/repair.yaml"),
        "- loop:\n    - work\n    - decide\n",
    )
    .unwrap();
    fs::write(repo.join(".lf/graphs/probe.yaml"), "- xor:\n    router: route\n    paths:\n      repair:\n        description: Repair the work\n        graph: repair\n      skip:\n        description: Skip repairs\n- cmd: config set repo_root /must-not-write\n- work\n").unwrap();
    fs::write(
        repo.join(".lf/graphs/command-first.yaml"),
        "- cmd: config set repo_root /must-not-write\n- work\n",
    )
    .unwrap();
    fs::write(repo.join(".lf/graphs/invalid.yaml"), "- absent-skill\n").unwrap();
    let local_db = fixture.root.path().join("local/loopflow.db");
    let remote_db = remote.join("store/loopflow.db");
    let before = [checkpoint_bytes(&local_db), checkpoint_bytes(&remote_db)];
    let args = [
        "--machine",
        "mini",
        "--repo",
        "preview",
        "graph",
        "probe",
        "literal 'input'; $(false)",
        "--context",
    ];
    let mut json_args = args.to_vec();
    json_args.extend(["--explain", "--json"]);
    let report = fixture.json(&json_args);
    let input = &report["input"];
    assert_eq!(
        input["checkout"],
        repo.canonicalize().unwrap().to_str().unwrap()
    );
    let compiled = &input["compiled"];
    assert_eq!(compiled["steps"][0]["kind"], "xor");
    assert_eq!(compiled["steps"][0]["paths"][0]["name"], "repair");
    assert_eq!(compiled["steps"][0]["paths"][1]["name"], "skip");
    let nested = &compiled["steps"][0]["paths"][0]["steps"];
    assert_eq!(nested[1]["returns_to"], nested[0]["key"]);
    let inputs = input["inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 5);
    assert_eq!(inputs[0]["state"], "current");
    let prompt = inputs[0]["input"]["task_prompt"].as_str().unwrap();
    assert!(prompt.contains("Remote router input."));
    assert!(prompt.contains("literal 'input'; $(false)"));
    assert!(prompt.contains("Repair the work"));
    assert!(prompt.contains("Skip repairs"));
    assert!(prompt.contains("declared JSON value"));
    assert!(!prompt.contains("Future work input must not be assembled."));
    for index in [1, 2, 4] {
        assert_eq!(inputs[index]["state"], "unavailable");
        assert!(inputs[index]["reason"]
            .as_str()
            .unwrap()
            .contains("repeat-pass"));
        assert!(inputs[index].get("input").is_none());
    }
    assert_eq!(inputs[3]["state"], "not_agent");
    let text = fixture.run(&args);
    assert_success(&text);
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("path repair"));
    assert!(text.contains("returns to"));
    assert!(text.contains("unavailable"));
    let command = fixture.json(&[
        "--machine",
        "mini",
        "--repo",
        "preview",
        "graph",
        "command-first",
        "--context",
        "--json",
    ]);
    assert_eq!(command["inputs"][0]["state"], "not_agent");
    assert_eq!(command["inputs"][1]["state"], "unavailable");
    let invalid = fixture.run(&[
        "--machine",
        "mini",
        "--repo",
        "preview",
        "graph",
        "invalid",
        "--context",
    ]);
    assert!(!invalid.status.success());
    assert_eq!(
        [checkpoint_bytes(&local_db), checkpoint_bytes(&remote_db)],
        before
    );
    assert_eq!(
        fs::read_to_string(remote.join("store/config.yaml")).unwrap(),
        "repo_root: ~/projects\n"
    );
    assert!(!fixture.root.path().join("forbidden-effect").exists());
    assert!(!repo.join(".lf/tmp").exists());
}

/// Two Homes share one repository plan, the remote one as the hub; ownership
/// entries travel as marked comments and every append runs on the Task's writer.
struct SharedPlan {
    repository: loopflow_execution::durable::RepositoryId,
    local: loopflow_execution::store::sqlite::SqliteStore,
    remote: loopflow_execution::store::sqlite::SqliteStore,
    local_path: std::path::PathBuf,
    remote_path: std::path::PathBuf,
    _repos: Vec<loopflow_test_support::TestRepo>,
}

impl SharedPlan {
    fn new(fixture: &Machines) -> Self {
        let repos = vec![
            loopflow_test_support::TestRepo::new(),
            loopflow_test_support::TestRepo::new(),
        ];
        let local_path = repos[0].path().canonicalize().unwrap();
        let remote_path = repos[1].path().canonicalize().unwrap();
        Self::with(fixture, repos, local_path, remote_path)
    }

    /// Mini's checkout is a clone of the laptop's origin, so a branch pushed
    /// from one checks out on the other.
    fn cloned(fixture: &Machines) -> Self {
        let repo = loopflow_test_support::TestRepo::new();
        let local_path = repo.path().canonicalize().unwrap();
        let remote_path = fixture.root.path().join("remote/checkout");
        git(
            fixture.root.path(),
            &[
                "clone",
                "-q",
                repo.bare_path().to_str().unwrap(),
                remote_path.to_str().unwrap(),
            ],
        );
        git(&remote_path, &["config", "user.email", "test@test.com"]);
        git(&remote_path, &["config", "user.name", "Jack"]);
        let remote_path = remote_path.canonicalize().unwrap();
        Self::with(fixture, vec![repo], local_path, remote_path)
    }

    fn with(
        fixture: &Machines,
        repos: Vec<loopflow_test_support::TestRepo>,
        local_path: std::path::PathBuf,
        remote_path: std::path::PathBuf,
    ) -> Self {
        use loopflow_execution::durable::RepositoryId;

        let local =
            loopflow_execution::store::open_sqlite(&fixture.root.path().join("local/loopflow.db"))
                .unwrap();
        let remote = loopflow_execution::store::open_sqlite(
            &fixture.root.path().join("remote/store/loopflow.db"),
        )
        .unwrap();
        let repository = RepositoryId::new();
        loopflow_execution::repository::location::bind_repository(
            &local,
            local_path.to_str().unwrap(),
            &repository,
        )
        .unwrap();
        loopflow_execution::repository::location::bind_repository(
            &remote,
            remote_path.to_str().unwrap(),
            &repository,
        )
        .unwrap();
        Self {
            repository,
            local,
            remote,
            local_path,
            remote_path,
            _repos: repos,
        }
    }

    /// One exchange as the local Machine makes it with the remote, its hub.
    fn exchange(&self) {
        loopflow_storage::test_fixture::exchange(
            &self.local,
            self.local_path.to_str().unwrap(),
            &self.remote,
            self.remote_path.to_str().unwrap(),
        );
    }

    // The owner can be reached by Task ID before it learns the tracker link.
    fn link_tracker_on_laptop(&self, task: &loopflow_execution::durable::TaskId) {
        loopflow_storage::test_fixture::edit(
            &self.local,
            task.as_str(),
            &[loopflow_model::plan::WorkValue::TaskLinearId(Some(
                "1200000000000042".into(), // Asana assigns its own GID.
            ))],
        )
        .unwrap();
    }

    fn task(&self) -> loopflow_execution::durable::TaskId {
        Self::create_task(
            &self.remote,
            &self.remote_path,
            loopflow_execution::durable::TaskId::new(),
        )
    }

    /// A Task only the laptop knows: mini never synced its planning.
    fn local_task(&self) -> loopflow_execution::durable::TaskId {
        Self::create_task(
            &self.local,
            &self.local_path,
            loopflow_execution::durable::TaskId::new(),
        )
    }

    fn create_task(
        store: &loopflow_execution::store::sqlite::SqliteStore,
        path: &Path,
        id: loopflow_execution::durable::TaskId,
    ) -> loopflow_execution::durable::TaskId {
        let project = loopflow_execution::test_support::seed_wave_project(
            store,
            path.to_str().unwrap(),
            "owners",
        )
        .unwrap();
        store
            .create_task(&loopflow_execution::work::task::NewTask {
                parent_task_id: None,
                repository_id: loopflow_execution::repository::location::ensure_repository(
                    store,
                    path.to_str().unwrap(),
                )
                .unwrap(),
                id,
                project_id: Some(project.id),
                title: "Ownership demo".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap()
            .id
    }
}

/// Replace the fixture's `ssh` with a relay to mini's `lf server connect`
/// that `flags/down` makes unreachable and `flags/drop-apply` makes lose the
/// answer to the `plan.apply` that carries the named memory text.
fn hub_ssh(fixture: &Machines, flags: &Path) {
    fs::create_dir_all(flags).unwrap();
    let remote = fixture.root.path().join("remote");
    executable(
        &fixture.root.path().join("bin/ssh"),
        &format!(
            r#"#!/usr/bin/python3
import json, os, subprocess, sys, threading, time
flags, remote = {flags:?}, {remote:?}
destination = sys.argv[sys.argv.index("--") + 1]
if destination.startswith("lf-rental-"):
    config = open(sys.argv[sys.argv.index("-F") + 1]).read()
    assert "ProxyJump mini\n" in config and "StrictHostKeyChecking yes\n" in config
    assert "HostName placed.invalid\n" in config and "Port 2222\n" in config
    pins = next(line.strip().split()[1] for line in config.splitlines()
                if line.strip().startswith("UserKnownHostsFile ")).strip('"')
    assert open(pins).read() == destination + " ssh-ed25519 RklYVFVSRV9IT1NUX0tFWQ==\n"
    with open(os.path.join(flags, "jump-home")) as f:
        home = f.read()
    assert "ssh-ed25519 RklYVFVSRV9MQVBUT1BfS0VZ" in open(os.path.join(home, ".ssh/authorized_keys")).read()
    open(os.path.join(flags, "jumped"), "a").close()
    os.chdir(home)
    os.execve("/bin/bash", ["bash", "-c", sys.argv[-1]], {{"HOME": home, "LF_HOME": home, "PATH": "/usr/bin:/bin"}})
open(os.path.join(flags, "dialed"), "a").close()
if any(os.path.exists(os.path.join(flags, flag)) for flag in ("down", "drop-apply.lost")):
    sys.stderr.write("ssh: connect to host mini port 22: Operation timed out\n")
    sys.exit(255)
if "'server' 'connect'" not in sys.argv[-1]:
    os.chdir(remote)
    os.execve("/bin/bash", ["bash", "-c", sys.argv[-1]], {{"HOME": remote, "PATH": "/usr/bin:/bin"}})
child = subprocess.Popen(["bash", "-c", sys.argv[-1]], cwd=remote,
    env={{"HOME": remote, "PATH": "/usr/bin:/bin"}},
    stdin=subprocess.PIPE, stdout=subprocess.PIPE)
drops = {{"plan.apply": "drop-apply", "task.steer": "drop-steer",
          "session.steer": "drop-session-steer"}}
dropping = {{}}
def up():
    hold_tracker = False
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            break
        message = json.loads(line)
        operation = message.get("operation", {{}})
        kind = operation.get("kind")
        hold = os.path.join(flags, "hold-tracker")
        if kind == "plan.apply" and os.path.exists(hold):
            with open(hold) as f:
                title = f.read()
            hold_tracker = any(field == {{"field": "title", "value": title}}
                               for record in operation["records"] for field in record["fields"])
        if kind == "plan.tracker" and hold_tracker:
            open(hold + ".waiting", "a").close()
            deadline = time.monotonic() + 4
            while os.path.exists(hold) and time.monotonic() < deadline:
                time.sleep(.02)
            hold_tracker = False
        if kind in ("plan.apply", "plan.changes", "plan.tracker", "plan.watch", "repo.checkout", "rental.rent", "rental.place", "rental.route", "rental.end"):
            assert message.get("sender") is None, "Machine operation sent a launch profile"
        if kind in drops:
            flag = os.path.join(flags, drops[kind])
            if os.path.exists(flag):
                if kind == "plan.apply":
                    with open(flag) as f:
                        text = f.read()
                    if any(field == {{"field": "memory_text", "value": text}}
                           for record in operation["records"] for field in record["fields"]):
                        dropping[message["id"]] = flag
                else:
                    dropping[message["id"]] = flag
        child.stdin.write(line)
        child.stdin.flush()
    child.stdin.close()
threading.Thread(target=up, daemon=True).start()
while True:
    line = child.stdout.readline()
    if not line:
        break
    flag = dropping.get(json.loads(line).get("id")) if dropping else None
    if flag:
        if flag.endswith("drop-apply"):
            os.rename(flag, flag + ".lost")
        elif not flag.endswith("drop-session-steer"):
            os.remove(flag)
        child.kill()
        os._exit(255)
    sys.stdout.buffer.write(line)
    sys.stdout.buffer.flush()
# The upstream thread may still be blocked on stdin after the peer exits.
os._exit(child.wait())
"#,
            flags = flags.to_str().unwrap(),
            remote = remote.to_str().unwrap(),
        ),
    );
}

#[test]
fn tracker_status_reads_retirements_locally_while_task_sync_uses_the_hub() {
    use loopflow_model::durable::TaskId;
    use loopflow_model::plan::WorkValue;
    use loopflow_storage::planning::TrackerItem;
    use loopflow_storage::planning_sync::TrackerKind;
    use loopflow_storage::sqlite::tracker_actions::{ActionPhase, Resolution};
    use loopflow_test_support::MachineServer;
    use std::time::Duration;

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let root = fixture.root.path();
    let flags = root.join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let local_config = plan.local_path.join(".lf/config.yaml");
    fs::create_dir_all(local_config.parent().unwrap()).unwrap();
    let tracker_config = "tracker: {linear: {team: fixture-team}}\n";
    fs::write(&local_config, tracker_config).unwrap();
    let remote_config = plan.remote_path.join(".lf/config.yaml");
    assert_success(&fixture.run(&["machine", "hub", "mini"]));

    let laptop = |args: &[&str]| {
        let output = fixture
            .command(args)
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&output);
        String::from_utf8(output.stdout).unwrap()
    };
    let read = || serde_json::from_str::<Value>(&laptop(&["repo", "tracker", "--json"])).unwrap();
    let created: Value =
        serde_json::from_str(&laptop(&["task", "create", "A new Task", "--json"])).unwrap();
    let task = TaskId::parse(created["task"]["id"].as_str().unwrap()).unwrap();
    let temporary = created["task"]["identifier"].as_str().unwrap();
    let first = read();
    assert!(first["tracker"].is_null(), "{first}");
    assert_eq!(first["hub"]["records"], serde_json::json!([temporary]));
    assert!(first["hub"]["line"]
        .as_str()
        .unwrap()
        .contains("Waiting for the hub's tracker queue"));

    let start_mini = || MachineServer::start(env!("CARGO_BIN_EXE_lf"), &root.join("remote/store"));
    let mini = start_mini();
    let _spoke = MachineServer::start_with_path(
        env!("CARGO_BIN_EXE_lf"),
        &root.join("local"),
        &format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    laptop(&["task", "sync"]);
    let mismatch = laptop(&["repo", "tracker"]);
    assert!(
        mismatch.contains("This checkout uses Linear, and mini reports no tracker."),
        "{mismatch}"
    );
    assert!(mismatch.contains("On mini, run `git pull`"), "{mismatch}");

    fs::create_dir_all(remote_config.parent().unwrap()).unwrap();
    fs::write(&remote_config, tracker_config).unwrap();
    laptop(&["task", "sync"]);
    let connected = read();
    assert_eq!(connected["tracker"], "linear", "{connected}");
    assert!(connected["hub"]["line"]
        .as_str()
        .unwrap()
        .starts_with("Hub mini needs a sign-in for Linear"));
    assert!(!connected["hub"]["line"]
        .as_str()
        .unwrap()
        .contains("Tracker queue read"));
    assert!(connected["hub"]["error"]
        .as_str()
        .unwrap()
        .contains("On mini, run `doppler run -- lf machine login linear`"));

    let revision = "2026-11-20T11:00:00Z";
    let issue = TrackerItem {
        revision: Some(revision.into()),
        id: uuid::Uuid::parse_str(task.as_str().trim_start_matches("task_"))
            .unwrap()
            .to_string(),
        identifier: "LOO-42".into(),
        branch_name: None,
        url: None,
        name: "A new Task".into(),
        description: String::new(),
        rank: 0,
        completed: false,
        completed_at: None,
        due_date: None,
        state: Some("unstarted".into()),
        project_id: None,
        team_id: Some("fixture-team".into()),
        assignee: None,
        parent_id: None,
        parent_observed: true,
    };
    loopflow_storage::sqlite::linear_events::accept_linear_issue_in(
        &plan.remote,
        plan.remote_path.to_str().unwrap(),
        &issue,
        None,
        1,
        TrackerKind::Linear,
    )
    .unwrap();
    let retire = |field: &str, local: WorkValue| {
        // Seed the receipt of a retired send without an OAuth account.
        let id = uuid::Uuid::new_v4().to_string();
        let conn = rusqlite::Connection::open(root.join("remote/store/loopflow.db")).unwrap();
        conn.execute(
            "INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,phase,tracker)
             VALUES(?1,?2,?3,'field',?4,'sent','linear')",
            rusqlite::params![
                id,
                task.as_str(),
                field,
                serde_json::to_string(&local).unwrap()
            ],
        )
        .unwrap();
        assert!(plan
            .remote
            .resolve_tracker_action(
                &id,
                &Resolution::Retire {
                    reason: "the tracker kept a different value".into(),
                },
            )
            .unwrap());
        id
    };
    let description = retire(
        "task_description",
        WorkValue::TaskDescription(Some("Re-rendered description".into())),
    );
    laptop(&["task", "sync"]);
    let reading = read();
    assert_eq!(reading["actions"][0]["id"], description);
    assert_eq!(reading["actions"][0]["phase"], "retired");
    assert!(plan.local.tracker_action(&description).unwrap().is_none());

    fs::write(flags.join("down"), "").unwrap();
    drop(mini);
    let local_db = rusqlite::Connection::open(root.join("local/loopflow.db")).unwrap();
    local_db
        .execute(
            "UPDATE plan_carriers SET tracker_read_at=unixepoch()-600
             WHERE carrier='hub' AND tracker_read_at IS NOT NULL",
            [],
        )
        .unwrap();

    let start = std::time::Instant::now();
    let offline = laptop(&["repo", "tracker"]);
    assert!(start.elapsed() < Duration::from_secs(3), "{offline}");
    assert!(
        offline.contains("Tracker queue read 10 min ago."),
        "{offline}"
    );
    assert!(
        offline.contains("description · retired · the tracker kept a different value"),
        "{offline}"
    );
    assert_eq!(read()["actions"][0]["id"], description);

    // Desktop's subscription reads the same queue while mini is stopped.
    let mut subscription = fixture
        .command(&["repo", "tracker", "--json", "--subscribe"])
        .current_dir(&plan.local_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = subscription.stdin.take().unwrap();
    let stdout = subscription.stdout.take().unwrap();
    let (send, recv) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let frame = std::io::BufRead::lines(std::io::BufReader::new(stdout)).next();
        send.send(frame).unwrap();
    });
    let frame = recv.recv_timeout(Duration::from_secs(10));
    drop(stdin);
    let output = subscription.wait().unwrap();
    reader.join().unwrap();
    assert!(output.success());
    let frame: Value = serde_json::from_str(&frame.unwrap().unwrap().unwrap()).unwrap();
    assert_eq!(frame["body"]["actions"][0]["id"], description);

    let _mini = start_mini();
    fs::remove_file(flags.join("down")).unwrap();
    // A previously printed temporary identifier may already have changed by
    // the time the command starts; address the saved Task in that case.
    let status = laptop(&["task", "sync", task.as_str()]);
    assert!(status.contains("description · retired"), "{status}");
    assert_eq!(
        plan.remote
            .tracker_action(&description)
            .unwrap()
            .unwrap()
            .phase,
        ActionPhase::Retired
    );
    assert_eq!(
        plan.local.task(&task).unwrap().unwrap().identifier,
        "LOO-42"
    );
    assert_eq!(read()["actions"][0]["id"], description);

    let hold = flags.join("hold-tracker");
    fs::write(&hold, "Leave on mini").unwrap();
    let queued: Value =
        serde_json::from_str(&laptop(&["task", "create", "Leave on mini", "--json"])).unwrap();
    let queued_id = queued["task"]["id"].as_str().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !flags.join("hold-tracker.waiting").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "mini did not receive the Task"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let delivery = plan.local.plan_unsent(
        plan.local_path.to_str().unwrap(),
        connected["hub"]["machine_id"].as_str().unwrap(),
        1,
    );
    fs::remove_file(hold).unwrap();
    assert_eq!(
        delivery.unwrap().first,
        vec![("tasks".into(), queued_id.into())]
    );
    laptop(&["task", "sync"]);
    let reading = read();
    assert_eq!(reading["actions"][0]["owner_id"], queued_id, "{reading}");
    assert_eq!(reading["actions"][0]["phase"], "queued", "{reading}");
    fs::write(flags.join("down"), "").unwrap();
    let cleared = laptop(&["machine", "hub", "--clear"]);
    assert!(
        cleared.contains("1 tracker edit stays queued on mini for Linear as of the last read."),
        "{cleared}"
    );
    assert!(cleared.ends_with("Hub this Machine.\n"), "{cleared}");
}

#[test]
fn sigterm_finishes_the_current_plan_sync_exchange() {
    use loopflow_test_support::MachineServer;
    use std::time::{Duration, Instant};

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let root = fixture.root.path();
    let flags = root.join("ssh-flags");
    hub_ssh(&fixture, &flags);
    assert_success(&fixture.run(&["machine", "hub", "mini"]));
    let _mini = MachineServer::start(env!("CARGO_BIN_EXE_lf"), &root.join("remote/store"));
    let hold = flags.join("hold-tracker");
    fs::write(&hold, "Ownership demo").unwrap();
    let task = plan.local_task();
    let (mut spoke, socket) = served(&fixture);
    let deadline = Instant::now() + Duration::from_secs(15);
    while !flags.join("hold-tracker.waiting").exists() {
        assert!(
            Instant::now() < deadline,
            "the spoke did not start the exchange"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(plan.remote.task(&task).unwrap().is_some());
    let repo = plan.local_path.to_str().unwrap();
    let peer = plan.local.plan_carrier(repo).unwrap().unwrap().peer;
    assert!(!plan
        .local
        .plan_unsent(repo, &peer, 1)
        .unwrap()
        .first
        .is_empty());

    // SAFETY: the fixture's own spoke server process.
    let signaled = unsafe { libc::kill(spoke.0.id() as libc::pid_t, libc::SIGTERM) };
    assert_eq!(signaled, 0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Path::new(&socket).exists() {
        assert!(
            Instant::now() < deadline,
            "the spoke did not stop accepting"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        spoke.0.try_wait().unwrap().is_none(),
        "the exchange is still held"
    );
    fs::remove_file(hold).unwrap();
    assert!(spoke.0.wait().unwrap().success());
    let delivery = plan.local.plan_unsent(repo, &peer, 1).unwrap();
    assert!(
        delivery.first.is_empty(),
        "the spoke must save the hub's acknowledgment"
    );
}

#[test]
fn a_rental_requested_on_the_laptop_is_created_and_recorded_on_the_hub() {
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::{client::Connection, wire::ServerOperation};
    use loopflow_execution::store::open_sqlite;
    use loopflow_test_support::MachineServer;
    use std::time::{Duration, Instant};

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let repo = &plan._repos[0];
    repo.create_file(
        ".lf/graphs/rental-check.yaml",
        "- cmd: graph show no-such-graph\n- cmd: graph show rental-check\n- breakpoint: rental-review\n- cmd: graph show quick\n",
    );
    repo.stage_all();
    repo.commit("Add rental Graph");
    repo.push();
    git(&plan.remote_path, &["pull", "--ff-only"]);
    let parent = plan.task();
    let root = fixture.root.path();
    let mini = root.join("remote");
    let mini_home = mini.join("store");
    let mini_bin = mini.join("bin");
    let by_hand = root.join("rental-by-hand");
    let rental = root.join("rental");
    let provider_request = mini.join("created");
    let provider_available = mini.join("provider-available");
    let deleted_by_hand = mini.join("deleted-by-hand");
    let deleted = mini.join("deleted");
    let pause_plan = mini.join("pause-plan");
    let route = "ssh://fixture-lease-token@rental.invalid";
    let placed_route = "ssh://lf@placed.invalid:2222";
    let lf = env!("CARGO_BIN_EXE_lf");
    for home in [&by_hand, &rental] {
        support::seed_store(home);
        fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::os::unix::fs::symlink(lf, home.join(".local/bin/lf")).unwrap();
    }
    let _by_hand_server = MachineServer::start(lf, &by_hand);
    let rental_server = MachineServer::start(lf, &rental);
    let by_hand_id = open_sqlite(&by_hand.join("loopflow.db"))
        .unwrap()
        .saved_local_machine()
        .unwrap()
        .id;
    let rental_store = open_sqlite(&rental.join("loopflow.db")).unwrap();
    let rented_id = rental_store.saved_local_machine().unwrap().id;

    // The laptop has no provider key and its SSH only reaches mini. The
    // provider and the rental bootstrap answer only mini.
    let hub_ssh_flags = root.join("ssh-flags");
    hub_ssh(&fixture, &hub_ssh_flags);
    fs::write(hub_ssh_flags.join("jump-home"), rental.to_str().unwrap()).unwrap();
    fs::create_dir_all(root.join("local/.ssh")).unwrap();
    fs::write(
        root.join("local/.ssh/id_ed25519.pub"),
        "ssh-ed25519 RklYVFVSRV9MQVBUT1BfS0VZ laptop",
    )
    .unwrap();
    fs::create_dir_all(mini_home.join(".ssh")).unwrap();
    fs::write(
        mini_home.join(".ssh/id_ed25519.pub"),
        "ssh-ed25519 fixture-public-key mini",
    )
    .unwrap();
    fs::write(
        mini_home.join(".ssh/known_hosts"),
        "rental.invalid ssh-ed25519 RklYVFVSRV9IT1NUX0tFWQ==\n[placed.invalid]:2222 ssh-ed25519 RklYVFVSRV9IT1NUX0tFWQ==\n",
    )
    .unwrap();
    let mini_lf = mini_bin.join("lf-for-rental");
    executable(
        &mini_lf,
        &format!(
            "#!/bin/sh\nunset DAYTONA_API_KEY\nexport MODAL_TOKEN_ID=modal-fixture MODAL_TOKEN_SECRET=modal-fixture CLAUDE_CODE_OAUTH_TOKEN=fixture-agent-token LF_BIN='{lf}' LF_RENT_LINUX_BIN='{lf}'\nexec '{lf}' \"$@\"\n"
        ),
    );
    executable(
        &mini_bin.join("doppler"),
        &format!(
            "#!/bin/sh\n[ . -ef '{home}' ] && [ -f '{available}' ] && \
             [ \"$*\" = 'secrets get DAYTONA_API_KEY --plain' ] || exit 1\nprintf '%s\\n' provider-fixture\n",
            home = mini_home.display(),
            available = provider_available.display(),
        ),
    );
    let hub_path = format!("{}:/usr/bin:/bin", mini_bin.display());
    executable(
        &mini_bin.join("uv"),
        &format!(
            r#"#!/bin/sh
for arg do provider=$op; op=$arg; done
case "$provider" in
  daytona) [ "$DAYTONA_API_KEY" = provider-fixture ] || exit 90 ;;
  modal) [ "$MODAL_TOKEN_ID" = modal-fixture ] && [ "$MODAL_TOKEN_SECRET" = modal-fixture ] || exit 90 ;;
  *) exit 90 ;;
esac
case "$op" in
  create)
    if [ ! -e '{created}' ]; then
      cat > '{created}'
      printf '%s\n' '{{"id":"sandbox-1","gone":false,"route":"{route}"}}'
    elif [ ! -e '{created}-placed' ]; then
      cat > '{created}-placed'
      printf '%s\n' '{{"id":"sandbox-2","gone":false,"route":"{placed_route}"}}'
    else
      exit 91
    fi
    ;;
  get) cat >/dev/null; printf '%s\n' '{{"id":"sandbox-1","gone":false,"route":null}}' ;;
  delete)
    case "$(cat)" in
      *sandbox-1*) touch '{deleted_by_hand}' ;;
      *) touch '{deleted}' ;;
    esac
    printf '%s\n' 'null' ;;
  *) exit 92 ;;
esac
"#,
            created = provider_request.display(),
            deleted = deleted.display(),
            deleted_by_hand = deleted_by_hand.display(),
        ),
    );
    executable(
        &mini_bin.join("ssh-keygen"),
        "#!/bin/sh\n[ \"$1\" = -F ] && exec /usr/bin/ssh-keygen \"$@\"\nexit 0\n",
    );
    executable(
        &mini_bin.join("ssh"),
        &format!(
            r#"#!/bin/sh
while [ "$1" != "--" ]; do [ "$#" -gt 0 ] || exit 93; shift; done
shift
case "$1" in
  lf-rental-*)
    if [ -e '{fail_lease}' ]; then
      printf '%s: permission denied\n' "$1" >&2
      exit 255
    fi
    home='{by_hand}' deleted='{deleted_by_hand}' ;;
  '{route}') home='{by_hand}' deleted='{deleted_by_hand}' ;;
  '{placed_route}') home='{home}' deleted='{deleted}' ;;
  *) exit 255 ;;
esac
[ ! -e "$deleted" ] || exit 255
export HOME="$home" LF_HOME="$home" LF_BIN='{lf}' PATH='/usr/bin:/bin'
case "$2" in
  *'authorized_keys'*) exec /bin/sh -c "$2" ;;
  *'lf config repo --bind'*|*'.lf/forward'*) exec /bin/sh -c "$2" ;;
  "uname -m") echo x86_64 ;;
  *'candidate=$(mktemp'*) cat >/dev/null ;;
  *'lf install server --profile-stdin'*) cat >/dev/null; exec '{lf}' server status ;;
  *'lf --version && lf machine id'*) '{lf}' --version && exec '{lf}' machine id ;;
  *"'server' 'connect'"*)
    [ ! -e '{pause_plan}' ] || [ "$RENTAL_FIXTURE_FINAL_DRAIN" = 1 ] || exit 255
    exec '{lf}' server connect ;;
  *"'session' 'history' 'export'"*)
    case "$2" in
      *"'--after'"*) [ ! -e '{pause_plan}' ] || exit 255 ;;
    esac
    exec /bin/sh -c "$2" ;;
  *'pgrep -u'*) printf '0\n0\n' ;;
  *) printf '%s: unreachable\n' "$1" >&2; exit 255 ;;
esac
"#,
            home = rental.display(),
            by_hand = by_hand.display(),
            deleted = deleted.display(),
            deleted_by_hand = deleted_by_hand.display(),
            pause_plan = pause_plan.display(),
            fail_lease = mini.join("fail-lease").display(),
        ),
    );
    let _hub = MachineServer::start_with_path(mini_lf.to_str().unwrap(), &mini_home, &hub_path);
    let laptop = MachineServer::start_with_path(
        lf,
        &root.join("local"),
        &format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    assert_success(&fixture.run(&["machine", "hub", "mini"]));
    let hub = open_sqlite(&mini_home.join("loopflow.db")).unwrap();
    let missing = fixture.run(&["ondemand", "rent", "code"]);
    assert!(!missing.status.success());
    let error = String::from_utf8_lossy(&missing.stderr);
    assert!(error.contains("rent from code on mini"), "{error}");
    assert!(error.contains("lf ondemand add code"), "{error}");
    assert!(!provider_request.exists());
    for name in ["code", "spare"] {
        assert_success(&fixture.run(&[
            "ondemand",
            "add",
            name,
            "--provider",
            "daytona",
            "--vcpus",
            "4",
            "--memory-gb",
            "8",
            "--max",
            "1",
            "--max-usd-per-hour",
            "1",
        ]));
    }
    assert_success(&fixture.run(&["ondemand", "remove", "spare"]));
    assert_success(&fixture.run(&["ondemand", "max", "code", "2"]));
    let listings = fixture.json(&["ondemand", "list", "--json"]);
    assert_eq!(listings.as_array().unwrap().len(), 1);
    assert_eq!(listings[0]["name"], "code");
    assert_eq!(listings[0]["max_machines"], 2);

    let replay = Connection::open()
        .unwrap()
        .request_with_id(
            ServerOperation::RentalRent {
                hub: hub.saved_local_machine().unwrap().id,
                name: "code".into(),
                hours: None,
                max_usd: None,
            },
            "replayable-rent",
        )
        .unwrap_err();
    assert_eq!(
        replay.downcast_ref::<Error>().unwrap().code,
        ErrorCode::Invalid
    );
    assert!(!provider_request.exists());

    let missing = fixture.run(&["ondemand", "rent", "code"]);
    assert!(!missing.status.success());
    let error = String::from_utf8_lossy(&missing.stderr);
    assert!(error.contains("rent from code on mini"), "{error}");
    assert!(error.contains("DAYTONA_API_KEY"), "{error}");
    assert!(!provider_request.exists());
    fs::write(&provider_available, "").unwrap();

    let receipt = fixture.json(&[
        "ondemand",
        "rent",
        "code",
        "--hours",
        "2",
        "--max-usd",
        "0.25",
        "--json",
    ]);
    assert_eq!(receipt["machine_id"], by_hand_id.as_str());
    assert_eq!(receipt["state"], "running");
    assert_eq!(receipt["cap_usd"], "0.25");
    assert!(!receipt.to_string().contains("fixture-lease-token"));
    let mini_cli = |args: &[&str]| {
        std::process::Command::new(&mini_lf)
            .args(args)
            .env("HOME", &mini_home)
            .env("LF_HOME", &mini_home)
            .env("PATH", &hub_path)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let private_route = loopflow_execution::store::machines::machine_by_id(&hub, &by_hand_id)
        .unwrap()
        .unwrap()
        .route;
    assert!(private_route.starts_with("lf-rental-"));
    for args in [&["machine", "list"][..], &["machine", "list", "--json"][..]] {
        let listing = mini_cli(args);
        assert_success(&listing);
        let listing = String::from_utf8(listing.stdout).unwrap();
        assert!(listing.contains(&private_route));
        assert!(!listing.contains("fixture-lease-token"));
    }
    let route_reading = Connection::open()
        .unwrap()
        .query_until(
            ServerOperation::RentalRoute {
                hub: hub.saved_local_machine().unwrap().id,
                machine: by_hand_id.clone(),
                public_key: None,
            },
            Some(Instant::now() + Duration::from_secs(10)),
        )
        .unwrap()
        .result;
    assert_eq!(route_reading["machine"]["route"], private_route);
    assert_eq!(
        route_reading["endpoint"].as_str(),
        Some(format!("{route}:22").as_str())
    );
    assert_eq!(
        route_reading["host_keys"][0],
        "ssh-ed25519 RklYVFVSRV9IT1NUX0tFWQ=="
    );

    let fail_lease = mini.join("fail-lease");
    fs::write(&fail_lease, "").unwrap();
    let failed_status = mini_cli(&["machine", "status", "code-1", "--json"]);
    assert_success(&failed_status);
    let output = String::from_utf8(failed_status.stdout).unwrap();
    assert!(output.contains("permission denied"), "{output}");
    assert!(!output.contains("fixture-lease-token"));
    assert!(!String::from_utf8_lossy(&failed_status.stderr).contains("fixture-lease-token"));
    fs::remove_file(fail_lease).unwrap();

    let request: Value = serde_json::from_slice(&fs::read(provider_request).unwrap()).unwrap();
    assert_eq!(request["max_usd"], "0.25");
    assert_eq!(request["public_key"], "ssh-ed25519 fixture-public-key mini");
    assert!((1..=120).contains(&request["lifetime_minutes"].as_u64().unwrap()));
    assert!(request["guardian"].as_str().unwrap().contains("deadline"));

    let local = open_sqlite(&root.join("local/loopflow.db")).unwrap();
    assert!(loopflow_execution::store::rentals::ondemands(&local)
        .unwrap()
        .is_empty());
    assert!(local.rentals(None).unwrap().is_empty());
    assert!(local.saved_machine(&rented_id).unwrap().is_none());
    let registered = loopflow_execution::store::machines::machine_by_id(&hub, &by_hand_id)
        .unwrap()
        .unwrap();
    assert_eq!(registered.route, private_route);
    // A hub refresh can update the uptime estimate after issuing the receipt.
    assert_success(&mini_cli(&["ondemand", "list", "--json"]));
    let recorded = hub.rental_for_machine(&by_hand_id).unwrap().unwrap();
    let mut recorded = serde_json::to_value(&recorded).unwrap();
    assert!(recorded["cost_usd"].is_string());
    recorded["cost_usd"] = receipt.get("cost_usd").unwrap().clone();
    assert_eq!(recorded, receipt);
    let login = fixture.run(&["machine", "login", "github", "code-1"]);
    let refused = String::from_utf8_lossy(&login.stderr);
    assert!(!login.status.success());
    assert!(refused.contains("unreachable"), "{refused}");
    assert!(!refused.contains("is not added"), "{refused}");
    assert!(!refused.contains("fixture-lease-token"));

    // The laptop gives back a rental only the hub holds.
    assert_success(&fixture.run(&["machine", "end", "code-1"]));
    assert!(deleted_by_hand.exists());
    assert!(!hub
        .rental_for_machine(&by_hand_id)
        .unwrap()
        .unwrap()
        .state
        .is_live());

    // `--rent` from the laptop: mini rents, clones its checkout onto the
    // rental, places the Task there and starts it with mini's forwarded token.
    let wait = |seconds, description: &str, done: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(seconds);
        while !done() {
            assert!(Instant::now() < until, "waiting for {description}");
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    let wait_for = |description, done: &dyn Fn() -> bool| wait(42, description, done);
    let has_plan_watch = |home: &Path| {
        let status = Command::new(lf)
            .env_clear()
            .env("HOME", home)
            .env("LF_HOME", home)
            .args(["server", "status"])
            .output()
            .unwrap();
        let status: Value = serde_json::from_slice(&status.stdout).unwrap();
        status["clients"].as_array().is_some_and(|clients| {
            clients.iter().any(|row| {
                row["client"]["name"] == "plan sync"
                    && row["open"].as_u64().is_some_and(|open| open >= 1)
            })
        })
    };
    let set_forward = Command::new(&mini_lf)
        .env_clear()
        .env("PATH", &hub_path)
        .env("HOME", &mini_home)
        .env("LF_HOME", &mini_home)
        .args([
            "set",
            "--global",
            "forward.env",
            r#"["CLAUDE_CODE_OAUTH_TOKEN"]"#,
        ])
        .output()
        .unwrap();
    assert_success(&set_forward);
    wait_for("the hub's Task on the laptop", &|| {
        local.task(&parent).unwrap().is_some()
    });
    assert_success(&fixture.run(&[
        "ondemand",
        "add",
        "modal",
        "--provider",
        "modal",
        "--vcpus",
        "4",
        "--memory-gb",
        "8",
        "--max",
        "1",
        "--max-usd-per-hour",
        "1",
    ]));
    let placed = fixture.run(&[
        "--agent",
        "claude",
        "task",
        "run",
        parent.as_str(),
        "rental-check",
        "--rent",
        "modal",
        "--from",
        "graph show rental-check",
    ]);
    assert_success(&placed);
    let said = String::from_utf8_lossy(&placed.stderr);
    assert!(said.contains("on modal-1 through mini"), "{said}");
    assert!(rental_store.task(&parent).unwrap().is_some());
    let checkout = rental_store
        .repository_path(&plan.repository)
        .unwrap()
        .expect("the rental's checkout is bound");
    let graphs: (i64, String) = rusqlite::Connection::open(rental.join("loopflow.db"))
        .unwrap()
        .query_row(
            "SELECT count(*), min(graph) FROM run_attempts WHERE task_id=?1",
            [parent.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        graphs,
        (1, "rental-check".into()),
        "the rental starts the selected Graph once"
    );
    assert_eq!(
        hub.rental_for_machine(&rented_id)
            .unwrap()
            .unwrap()
            .ondemand,
        "modal"
    );
    assert!(local.rentals(None).unwrap().is_empty());
    wait_for("the placement on the laptop", &|| {
        local
            .saved_task_ownership(&parent)
            .unwrap()
            .1
            .owner
            .is_some_and(|owner| owner.machine.id.as_ref() == Some(&rented_id))
    });
    let resumed = fixture
        .command(&[
            "--agent",
            "claude",
            "resume",
            "--task",
            parent.as_str(),
            "--prepare",
            "--json",
        ])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&resumed);
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(resumed["workspace"]["machine_id"], rented_id.as_str());
    assert!(hub_ssh_flags.join("jumped").exists());
    assert!(local.saved_machine(&rented_id).unwrap().is_none());
    wait_for("the rental's selected starting step", &|| {
        rental_store
            .task_graph_record(&parent)
            .unwrap()
            .is_some_and(|graph| graph.step == "rental-review" && graph.breakpoint.is_some())
    });
    let follow = fixture
        .command(&["--agent", "claude", "task", "run", parent.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&follow);
    assert!(local.task_graphs(&parent).unwrap().is_empty());

    let other_project =
        loopflow_execution::test_support::seed_wave_project(&rental_store, &checkout, "elsewhere")
            .unwrap();
    let create = |title: &str, project_id, parent_task_id| {
        rental_store
            .create_task(&loopflow_execution::work::task::NewTask {
                id: loopflow_model::durable::TaskId::new(),
                repository_id: plan.repository.clone(),
                project_id,
                parent_task_id,
                title: title.into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap()
            .id
    };
    let placed_project = rental_store.task(&parent).unwrap().unwrap().project_id;
    wait_for("watches on mini and the rental", &|| {
        has_plan_watch(&mini_home) && has_plan_watch(&rental)
    });
    let in_wave = create("Filed in the placed Wave", placed_project, None);
    let standalone = create("A Task without a Wave", None, None);
    let follow_up = create(
        "A cross-Wave follow-up",
        Some(other_project.id),
        Some(parent.clone()),
    );
    wait(
        8,
        "rental Tasks on the laptop through both held connections",
        &|| {
            local.task(&in_wave).unwrap().is_some()
                && local.task(&standalone).unwrap().is_some()
                && local.task(&follow_up).unwrap().is_some()
        },
    );
    assert!(local.task(&standalone).unwrap().unwrap().wave_id.is_none());
    assert_eq!(
        local.task(&follow_up).unwrap().unwrap().parent_task_id,
        Some(parent)
    );

    fs::write(&pause_plan, "").unwrap();
    drop(rental_server);
    let offline = create("Filed while disconnected from mini", None, None);
    assert!(hub.task(&offline).unwrap().is_none());
    let rental_server = MachineServer::start(lf, &rental);
    fs::remove_file(&pause_plan).unwrap();
    wait_for("the saved rental edit after reconnect", &|| {
        local.task(&offline).unwrap().is_some() && has_plan_watch(&rental)
    });

    drop(laptop);
    let asleep = create("Filed while the laptop sleeps", None, None);
    wait(8, "rental edits on mini with the laptop stopped", &|| {
        hub.task(&asleep).unwrap().is_some()
    });
    wait_for("the first history collection", &|| {
        hub.copied_cursor(&rented_id).unwrap().is_some()
    });
    fs::write(&pause_plan, "").unwrap();
    drop(rental_server);
    let last = create("The final plan write", None, None);
    let _rental_server = MachineServer::start(lf, &rental);
    let session = rental_store.test_session_at(
        "a0d93707671d43578834c7de865740e1",
        "d87ae78c4df8443d9157188b5f05c441",
        chrono::Utc::now().timestamp(),
    );
    assert!(hub.task(&last).unwrap().is_none());
    let end = Command::new(&mini_lf)
        .env_clear()
        .env("PATH", &hub_path)
        .env("HOME", &mini_home)
        .env("LF_HOME", &mini_home)
        .env("RENTAL_FIXTURE_FINAL_DRAIN", "1")
        .args(["machine", "end", "modal-1"])
        .output()
        .unwrap();
    assert_success(&end);
    assert!(deleted.exists());
    assert!(hub.task(&last).unwrap().is_some());
    assert!(!hub
        .copied_session_origins(session.id.as_str())
        .unwrap()
        .is_empty());
}

/// The only copy of the new comment is on the hub. The owner has no Git
/// remote and nobody reads its plan or runs a Graph after its server starts.
#[test]
fn the_owner_server_picks_up_a_steer_from_its_hub() {
    use loopflow_model::comment::{TaskComment, TaskCommentAuthor};
    use loopflow_test_support::MachineServer;
    use std::time::{Duration, Instant};

    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    git(&plan.local_path, &["remote", "remove", "origin"]);
    let task = plan.local_task();
    loopflow_execution::store::ownership::claim_task(&plan.local, &task).unwrap();
    plan.exchange();
    let comment = TaskComment {
        id: uuid::Uuid::new_v4().to_string(),
        body: "Read this steer from the hub".into(),
        author: TaskCommentAuthor::Person {
            name: Some("Ada".into()),
        },
        created_at: Some("2026-11-22T12:00:00Z".into()),
    };
    plan.remote.append_task_comment(&task, &comment).unwrap();
    assert_success(&fixture.run(&["machine", "hub", "mini"]));
    let root = fixture.root.path();
    let lf = env!("CARGO_BIN_EXE_lf");
    let _hub = MachineServer::start(lf, &root.join("remote/store"));
    let _owner = MachineServer::start_with_path(
        lf,
        &root.join("local"),
        &format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        let steers = plan.local.task_steers(&task).unwrap();
        if steers.iter().any(|read| read.text.contains(&comment.body)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the hub's comment never reached its owner"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        loopflow_storage::steer_markers::task_marker(&root.join("local"), task.as_str()).is_file()
    );
}

#[test]
fn named_work_reaches_a_fresh_hub_without_setup_there() {
    use loopflow_execution::machine::{client::Connection, socket_path, wire::ServerOperation};
    use loopflow_model::id::WorkId;
    use loopflow_test_support::{MachineServer, TestRepo};
    use std::time::{Duration, Instant};

    let fixture = preview_machines();
    let repo = TestRepo::new();
    let root = fixture.root.path();
    let mini_home = root.join("remote/store");
    let local = loopflow_execution::store::open_sqlite(&root.join("local/loopflow.db")).unwrap();
    let remote = loopflow_execution::store::open_sqlite(&mini_home.join("loopflow.db")).unwrap();
    let local_path = repo.path().canonicalize().unwrap();
    assert!(remote.repository_paths().unwrap().is_empty());

    let flags = root.join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let laptop = |args: &[&str]| {
        let output = fixture
            .command(args)
            .current_dir(&local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&output);
        String::from_utf8(output.stdout).unwrap()
    };
    let hub = |args: &[&str]| serde_json::from_str::<Value>(&laptop(args)).unwrap()["hub"].clone();
    let local_id = local.saved_local_machine().unwrap().id;
    let mini_id = remote.saved_local_machine().unwrap().id;
    let assert_hub = |id: &str, name: &str| {
        assert_eq!(laptop(&["machine", "hub"]).trim(), format!("Hub {name}."));
        assert_eq!(laptop(&["repo", "tracker"]).trim(), format!("Hub {name}."));
        let tracker = hub(&["repo", "tracker", "--json"]);
        assert_eq!(tracker["machine"], name);
        assert_eq!(tracker["machine_id"], id);
        assert_eq!(tracker["unsent"], 0);
        assert_eq!(
            hub(&["memory", "list", "--work", "local-first", "--json"]),
            tracker
        );
        let listed = fixture.json(&["machine", "list", "--json"]);
        let marked = listed
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["hub"] == true)
            .map(|row| row["id"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(marked, [id]);
    };
    // This Machine already holds its writes. Sync works with both servers off.
    laptop(&["work", "create", "--name", "local-first"]);
    assert_hub(local_id.as_str(), "this Machine");
    assert_eq!(laptop(&["work", "sync"]).trim(), "nothing unsent");
    assert!(!flags.join("dialed").exists());

    let lf = env!("CARGO_BIN_EXE_lf");
    let _mini = MachineServer::start(lf, &mini_home);
    let _laptop = MachineServer::start_with_path(
        lf,
        &root.join("local"),
        &format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    assert_eq!(laptop(&["machine", "hub", "mini"]).trim(), "Hub mini.");
    let create = |name| {
        let receipt: Value =
            serde_json::from_str(&laptop(&["work", "create", "--name", name, "--json"])).unwrap();
        WorkId::parse(receipt["task"]["id"].as_str().unwrap()).unwrap()
    };
    let billing = create("billing");
    let repository = local
        .repository_id(local_path.to_str().unwrap())
        .unwrap()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while remote.work_by_id(&billing).unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "Work is absent on mini: {}",
            laptop(&["repo", "tracker"])
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        remote
            .work_by_id(&billing)
            .unwrap()
            .unwrap()
            .short_name
            .as_deref(),
        Some("billing")
    );
    let checkout = remote.repository_path(&repository).unwrap().unwrap();
    assert_eq!(
        git(Path::new(&checkout), &["rev-parse", "HEAD"]),
        git(repo.bare_path(), &["rev-parse", "HEAD"])
    );
    assert_eq!(
        remote.repository_id(&checkout).unwrap().as_ref(),
        Some(&repository)
    );
    assert!(git(repo.bare_path(), &["for-each-ref", "refs/loopflow/plan"]).is_empty());
    assert!(flags.join("dialed").exists());
    laptop(&["work", "sync"]);
    assert_hub(mini_id.as_str(), "mini");

    assert_eq!(
        laptop(&["machine", "hub", "--clear"]).trim(),
        "Hub this Machine."
    );
    assert_hub(local_id.as_str(), "this Machine");
    let sync_server = || {
        Connection::open_at(&socket_path().unwrap())
            .unwrap()
            .request(ServerOperation::PlanSync {
                directory: Some(local_path.clone()),
            })
            .unwrap();
    };
    // Let the worker finish any in-flight exchange and read the cleared setting.
    sync_server();
    fs::remove_file(flags.join("dialed")).unwrap();
    let local_only = create("stays-here");
    assert_eq!(laptop(&["work", "sync"]).trim(), "nothing unsent");
    sync_server();
    assert!(!flags.join("dialed").exists());
    assert!(remote.work_by_id(&local_only).unwrap().is_none());
}

#[test]
fn a_published_pull_request_reaches_the_laptop_through_the_hub() {
    use loopflow_execution::work::task::{GithubPr, PrPublication, TaskPr, TaskPrId};
    use loopflow_test_support::MachineServer;

    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    let task = plan.task();
    let flags = fixture.root.path().join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let laptop = |args: &[&str]| {
        let output = fixture
            .command(args)
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&output);
        String::from_utf8(output.stdout).unwrap()
    };
    let lf = env!("CARGO_BIN_EXE_lf");
    let mini_home = fixture.root.path().join("remote/store");
    let mini = MachineServer::start(lf, &mini_home);
    let _laptop = MachineServer::start_with_path(
        lf,
        &fixture.root.path().join("local"),
        &format!(
            "{}:/usr/bin:/bin",
            fixture.root.path().join("bin").display()
        ),
    );
    laptop(&["machine", "hub", "mini"]);
    laptop(&["task", "sync"]);

    let worktree = fixture.root.path().canonicalize().unwrap().join("hub-pr");
    git(
        &plan.remote_path,
        &[
            "worktree",
            "add",
            "-b",
            "hub-pr",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let now = time::OffsetDateTime::now_utc();
    let mut pr = TaskPr {
        id: TaskPrId::new(),
        task_id: task.clone(),
        sequence: 1,
        slug: "hub-pr".into(),
        branch: "hub-pr".into(),
        base_commit: git(&worktree, &["rev-parse", "HEAD"]),
        parent_pr_id: None,
        publication: None,
        merge_commit: None,
        abandoned_at: None,
        ci_observation: None,
        github_observation: None,
        linear_attachment_id: None,
        linear_comment_id: None,
        linear_link_error: None,
        created_at: now,
        updated_at: now,
    };
    loopflow_execution::store::ownership::place_task(&plan.remote, &task, &worktree, "hub-pr", &pr)
        .unwrap();
    plan.remote.insert_task_pr(&pr).unwrap();
    let url = "https://github.com/fixture/repo/pull/42";
    pr.publication = Some(PrPublication {
        requested_at: now,
        presentation: None,
        github: Some(GithubPr {
            number: 42,
            url: url.into(),
            head_sha: Some("head".into()),
        }),
        merge: None,
    });
    plan.remote.update_task_pr(&pr).unwrap();

    let shown = |phase| {
        let list: Value = serde_json::from_str(&laptop(&["task", "list", "--json"])).unwrap();
        let row = list
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["task"]["id"] == task.as_str())
            .unwrap_or_else(|| panic!("missing {task} from {list}"));
        assert_eq!(
            row["pr"],
            serde_json::json!({"number": 42, "url": url, "phase": phase}),
        );
        assert!(laptop(&["task", "list"]).contains(&format!(" · #42 {phase}")));
    };
    laptop(&["task", "sync"]);
    shown("open");

    fs::write(flags.join("down"), "").unwrap();
    drop(mini);
    pr.merge_commit = Some("merged".into());
    plan.remote.settle_task_pr(&pr).unwrap();
    shown("open");

    let _mini = MachineServer::start(lf, &mini_home);
    fs::remove_file(flags.join("down")).unwrap();
    laptop(&["task", "sync"]);
    shown("merged");
    assert!(plan.local.active_task_pr(&task).unwrap().is_none());
}

#[test]
fn the_last_publication_survives_pairing_with_a_hub_and_changes_on_reconnect() {
    use loopflow_execution::work::task::{GithubPr, PrPublication, TaskPr, TaskPrId};
    use loopflow_test_support::MachineServer;

    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    let task = plan.task();
    plan.exchange();
    plan.local.forget_carrier().unwrap();
    let flags = fixture.root.path().join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let laptop = |args: &[&str]| {
        let output = fixture
            .command(args)
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&output);
        String::from_utf8(output.stdout).unwrap()
    };
    let lf = env!("CARGO_BIN_EXE_lf");
    let mini_home = fixture.root.path().join("remote/store");
    let mini = MachineServer::start(lf, &mini_home);
    let _laptop = MachineServer::start_with_path(
        lf,
        &fixture.root.path().join("local"),
        &format!(
            "{}:/usr/bin:/bin",
            fixture.root.path().join("bin").display()
        ),
    );
    let worktree = fixture
        .root
        .path()
        .canonicalize()
        .unwrap()
        .join("laptop-pr");
    git(
        &plan.local_path,
        &[
            "worktree",
            "add",
            "-b",
            "laptop-pr",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let now = time::OffsetDateTime::now_utc();
    let mut laptop_pr = TaskPr {
        id: TaskPrId::new(),
        task_id: task.clone(),
        sequence: 1,
        slug: "laptop-pr".into(),
        branch: "laptop-pr".into(),
        base_commit: git(&worktree, &["rev-parse", "HEAD"]),
        parent_pr_id: None,
        publication: None,
        merge_commit: None,
        abandoned_at: None,
        ci_observation: None,
        github_observation: None,
        linear_attachment_id: None,
        linear_comment_id: None,
        linear_link_error: None,
        created_at: now,
        updated_at: now,
    };
    let publication = |number| PrPublication {
        requested_at: now,
        presentation: None,
        github: Some(GithubPr {
            number,
            url: format!("https://github.com/fixture/repo/pull/{number}"),
            head_sha: Some("head".into()),
        }),
        merge: None,
    };
    laptop_pr.publication = Some(publication(41));
    loopflow_execution::store::ownership::place_task(
        &plan.local,
        &task,
        &worktree,
        "laptop-pr",
        &laptop_pr,
    )
    .unwrap();
    laptop_pr.merge_commit = Some("merged".into());
    plan.local.settle_task_pr(&laptop_pr).unwrap();

    let mut draft = TaskPr {
        id: TaskPrId::new(),
        sequence: 2,
        publication: None,
        merge_commit: None,
        ..laptop_pr.clone()
    };
    plan.local.insert_task_pr(&draft).unwrap();
    let shown = |number, phase| {
        let list: Value = serde_json::from_str(&laptop(&["task", "list", "--json"])).unwrap();
        let row = list
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["task"]["id"] == task.as_str())
            .unwrap_or_else(|| panic!("missing {task} from {list}"));
        assert_eq!(
            row["pr"],
            serde_json::json!({
                "number": number, "url": format!("https://github.com/fixture/repo/pull/{number}"),
                "phase": phase
            }),
        );
        assert!(laptop(&["task", "list"]).contains(&format!(" · #{number} {phase}")));
    };
    let on_mini = |number| {
        use loopflow_model::plan::PlanField;

        let page = plan
            .remote
            .plan_records_since(
                plan.remote_path.to_str().unwrap(),
                &plan
                    .remote
                    .plan_scope(plan.remote_path.to_str().unwrap())
                    .unwrap()
                    .unwrap(),
                0,
                usize::MAX,
            )
            .unwrap();
        let record = page
            .records
            .iter()
            .find(|record| record.id == task.as_str())
            .unwrap();
        assert!(
            record.fields.iter().any(|field| {
                matches!(field, PlanField::PullRequest(pr) if pr.number == number)
            }),
            "{:?}",
            record.fields
        );
    };

    shown(41, "merged");
    laptop(&["machine", "hub", "mini"]);
    laptop(&["task", "sync"]);
    shown(41, "merged");
    on_mini(41);

    fs::write(flags.join("down"), "").unwrap();
    drop(mini);
    draft.publication = Some(publication(42));
    plan.local.update_task_pr(&draft).unwrap();
    shown(42, "open");
    on_mini(41);

    let _mini = MachineServer::start(lf, &mini_home);
    fs::remove_file(flags.join("down")).unwrap();
    laptop(&["task", "sync"]);
    shown(42, "open");
    on_mini(42);
    assert!(plan.remote.active_task_pr(&task).unwrap().is_none());
}

#[test]
fn hub_checkout_failures_appear_in_tracker_and_keep_existing_bindings() {
    use loopflow_execution::repository::location;
    use loopflow_test_support::{MachineServer, TestRepo};

    let fixture = preview_machines();
    let root = fixture.root.path();
    let mini_home = root.join("remote/store");
    let remote = loopflow_execution::store::open_sqlite(&mini_home.join("loopflow.db")).unwrap();
    let repo = TestRepo::new();
    let missing = root.join("missing.git");
    git(
        repo.path(),
        &["remote", "set-url", "origin", missing.to_str().unwrap()],
    );

    hub_ssh(&fixture, &root.join("ssh-flags"));
    let lf = env!("CARGO_BIN_EXE_lf");
    let _mini = MachineServer::start(lf, &mini_home);
    let _laptop = MachineServer::start_with_path(
        lf,
        &root.join("local"),
        &format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    assert_success(&fixture.run(&["machine", "hub", "mini"]));
    let laptop = |args: &[&str]| {
        fixture
            .command(args)
            .current_dir(repo.path())
            .output()
            .unwrap()
    };
    assert_success(&laptop(&["work", "create", "--name", "billing"]));
    let sync = || {
        let result = laptop(&["task", "sync"]);
        assert!(
            !result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        let tracker = laptop(&["repo", "tracker"]);
        assert_success(&tracker);
        let tracker = String::from_utf8(tracker.stdout).unwrap();
        assert!(tracker.contains("Hub mini"), "{tracker}");
        tracker
    };
    let status = sync();
    assert!(status.contains("could not clone"), "{status}");
    let checkout = mini_home.join("src/missing");
    assert!(!checkout.exists());
    git(
        root,
        &[
            "clone",
            repo.bare_path().to_str().unwrap(),
            checkout.to_str().unwrap(),
        ],
    );
    let checkout = checkout.canonicalize().unwrap();
    let checkout = checkout.to_str().unwrap();
    let existing = location::ensure_repository(&remote, checkout).unwrap();
    let status = sync();
    assert!(
        status.contains(&format!("already has repository {existing}")),
        "{status}"
    );
    assert_eq!(
        remote.repository_id(checkout).unwrap().as_ref(),
        Some(&existing)
    );

    git(repo.path(), &["remote", "remove", "origin"]);
    let status = sync();
    assert!(status.contains("no origin"), "{status}");
    assert!(status.contains("lf config repo --bind"), "{status}");
}

#[test]
fn naming_a_hub_leaves_task_runs_chats_and_graph_steps_on_this_machine() {
    use loopflow_execution::store::{ownership, placement};
    use loopflow_test_support::MachineServer;

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let repo = &plan._repos[0];
    repo.create_file(".lf/graphs/local-launch.yaml", "- cmd: machine id\n");
    repo.stage_all();
    repo.commit("Add a Graph that reports where it runs");
    repo.push();

    let root = fixture.root.path();
    let local_home = root.join("local");
    let local_id = plan.local.saved_local_machine().unwrap().id;
    executable(
        &root.join("bin/claude"),
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
if [ "$1 $2" = "auth status" ]; then echo '{"loggedIn":true}'; exit; fi
pwd -P > "$HOME/chat-cwd"
cat >/dev/null
"#,
    );
    let lf = env!("CARGO_BIN_EXE_lf");
    let _mini = MachineServer::start(lf, &root.join("remote/store"));
    let _laptop = MachineServer::start_with_path(
        lf,
        &local_home,
        &format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    let run = |args: &[&str]| {
        let result = fixture
            .command(args)
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&result);
        String::from_utf8(result.stdout).unwrap()
    };
    for hub in [None, Some("mini")] {
        if let Some(hub) = hub {
            assert_eq!(run(&["machine", "hub", hub]).trim(), "Hub mini.");
        }
        let task = plan.local_task();
        if hub.is_some() {
            run(&["task", "sync"]);
            assert!(plan.remote.task(&task).unwrap().is_some());
        }
        assert_eq!(placement::task_capacity(&plan.local, &task).unwrap(), None);
        assert!(ownership::task_ownership(&plan.local, &task)
            .unwrap()
            .owner
            .is_none());
        let stdout = run(&["-b", "task", "run", task.as_str(), "local-launch"]);
        assert!(
            stdout.lines().any(|line| line == local_id.as_str()),
            "{stdout}"
        );
        let view: Value =
            serde_json::from_str(&run(&["desktop", "task", task.as_str(), "--json"])).unwrap();
        assert_eq!(
            view["execution"]["work"]["graph"]["position"]["step"],
            "end"
        );

        run(&["-i", "-a", "claude", ":", "Report the checkout"]);
        assert_eq!(
            fs::read_to_string(local_home.join("chat-cwd"))
                .unwrap()
                .trim(),
            plan.local_path.to_str().unwrap()
        );
        fs::remove_file(local_home.join("chat-cwd")).unwrap();
    }
}

/// The hub carries Work over the Machine server connection, including edits
/// made during an outage and requests whose answers get lost.
#[test]
fn the_later_change_shows_on_both_machines_through_the_hub() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let repo = &plan._repos[0];
    repo.create_file(
        ".lf/graphs/offline-proof.yaml",
        "- cmd: graph show offline-proof\n",
    );
    repo.stage_all();
    repo.commit("Add offline Graph");
    repo.push();
    let flags = fixture.root.path().join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let laptop = |args: &[&str]| {
        fixture
            .command(args)
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let output = laptop(args);
        assert_success(&output);
        String::from_utf8(output.stdout).unwrap()
    };
    let mini = |args: &[&str]| {
        let output = mini_command(&fixture, args)
            .current_dir(&plan.remote_path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&output);
        String::from_utf8(output.stdout).unwrap()
    };
    let bare = repo.bare_path();
    let remote_path = plan.remote_path.to_str().unwrap();

    ok(&["work", "create", "--name", "billing"]);
    mini(&["work", "create", "--name", "billing"]);
    let local_path = plan.local_path.to_str().unwrap();
    let wave_id = |store: &loopflow_execution::store::sqlite::SqliteStore, path: &str| {
        let live = store.list_waves(Some(path)).unwrap();
        assert_eq!(live.len(), 1);
        live[0].id().clone()
    };
    let laptop_wave = wave_id(&plan.local, local_path);
    let hub_wave = wave_id(&plan.remote, remote_path);
    assert_ne!(laptop_wave, hub_wave);
    let created: Value = serde_json::from_str(&ok(&[
        "task",
        "create",
        "--wave",
        "billing",
        "hub smoke",
        "--json",
    ]))
    .unwrap();
    let task = loopflow_execution::durable::TaskId::parse(created["task"]["id"].as_str().unwrap())
        .unwrap();
    let identifier = created["task"]["identifier"].as_str().unwrap().to_owned();
    let title = |store: &loopflow_execution::store::sqlite::SqliteStore| {
        store.task(&task).unwrap().map(|task| task.title)
    };
    let memory: Value = serde_json::from_str(&ok(&[
        "memory",
        "add",
        "--wave",
        "billing",
        "Round line items",
        "--json",
    ]))
    .unwrap();
    let memory = memory["id"].as_str().unwrap();
    assert!(title(&plan.remote).is_none());
    let unscoped = ok(&["memory", "list"]);
    assert!(unscoped.contains("billing  Round line items"), "{unscoped}");
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let closed_pipe = fixture
        .command(&["memory", "show", memory])
        .current_dir(&plan.local_path)
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_success(&closed_pipe);
    assert!(closed_pipe.stderr.is_empty(), "{closed_pipe:?}");
    assert_eq!(ok(&["repo", "tracker"]).trim(), "Hub this Machine.");
    assert!(git(bare, &["for-each-ref", "refs/loopflow/plan"]).is_empty());

    let mini_home = fixture.root.path().join("remote/store");
    let lf = env!("CARGO_BIN_EXE_lf");
    let mini_server = loopflow_test_support::MachineServer::start(lf, &mini_home);
    assert_success(&fixture.run(&["machine", "hub", "mini"]));
    fs::write(flags.join("down"), "").unwrap();
    for sync in [["task", "sync"], ["work", "sync"]] {
        let stopped = laptop(&sync);
        assert!(!stopped.status.success());
        assert!(
            String::from_utf8_lossy(&stopped.stderr)
                .contains("only the Machine server syncs with a hub: Loopflow server unavailable"),
            "{}",
            String::from_utf8_lossy(&stopped.stderr)
        );
    }
    ok(&["memory", "list"]);
    ok(&["work", "list", "--named"]);
    ok(&["work", "create", "--name", "local-only-at-first"]);
    let local_only: Value = serde_json::from_str(&ok(&[
        "task",
        "create",
        "made before the server started",
        "--json",
    ]))
    .unwrap();
    ok(&[
        "task",
        "claim",
        local_only["task"]["identifier"].as_str().unwrap(),
    ]);
    assert!(
        !flags.join("dialed").exists(),
        "a CLI opened SSH to the hub"
    );
    fs::remove_file(flags.join("down")).unwrap();
    let _spoke = loopflow_test_support::MachineServer::start_with_path(
        env!("CARGO_BIN_EXE_lf"),
        &fixture.root.path().join("local"),
        &format!(
            "{}:/usr/bin:/bin",
            fixture.root.path().join("bin").display()
        ),
    );
    let hub_line = |status: &str| status[status.find("Hub ").expect(status)..].to_owned();
    ok(&["work", "sync"]);
    assert_eq!(title(&plan.remote).as_deref(), Some("hub smoke"));
    assert_eq!(
        plan.local
            .get_wave(&laptop_wave)
            .unwrap()
            .unwrap()
            .superseded_by_wave_id(),
        Some(&hub_wave)
    );
    for store in [&plan.local, &plan.remote] {
        assert!(store
            .list_tasks(Some(&hub_wave))
            .unwrap()
            .iter()
            .any(|held| held.id == task));
    }
    assert_eq!(hub_line(&ok(&["repo", "tracker"])).trim(), "Hub mini.");
    let tracker: Value = serde_json::from_str(&ok(&["repo", "tracker", "--json"])).unwrap();
    let notes: Value =
        serde_json::from_str(&ok(&["memory", "list", "--wave", "billing", "--json"])).unwrap();
    assert_eq!(tracker["hub"]["machine"], "mini");
    assert_eq!(notes["hub"], tracker["hub"]);
    assert!(tracker.get("plan").is_none());
    assert!(notes.get("plan").is_none());
    let memory_text = |store: &loopflow_execution::store::sqlite::SqliteStore, path: &Path| {
        store
            .show_memory(path.to_str().unwrap(), memory)
            .unwrap()
            .body
    };
    assert_eq!(
        memory_text(&plan.remote, &plan.remote_path),
        "Round line items"
    );
    let notes: Value =
        serde_json::from_str(&mini(&["memory", "list", "--wave", "billing", "--json"])).unwrap();
    assert_eq!(notes["entries"][0]["id"], memory);

    // Stop mini's server and hold SSH down so it cannot be started on demand.
    fs::write(flags.join("down"), "").unwrap();
    drop(mini_server);
    mini(&["memory", "edit", memory, "Mini rounds the total"]);
    let revision = plan.remote.task(&task).unwrap().unwrap().revision;
    plan.remote
        .edit_task(
            &task,
            revision,
            &loopflow_execution::work::task::TaskUpdate {
                title: Some("one".into()),
                ..Default::default()
            },
        )
        .unwrap();
    ok(&["task", "update", &identifier, "--title", "two"]);
    assert!(!laptop(&["task", "sync", &identifier]).status.success());
    let offline = hub_line(&ok(&["repo", "tracker"]));
    assert!(offline.starts_with("Hub mini, failing since "), "{offline}");
    assert!(offline.contains(", 1 unsent.\n"), "{offline}");
    assert!(offline.contains(&format!("  {identifier}\n")), "{offline}");
    assert_eq!(title(&plan.remote).as_deref(), Some("one"));
    ok(&["memory", "edit", memory, "Sum after rounding"]);
    let offline_task: Value =
        serde_json::from_str(&ok(&["task", "create", "made offline", "--json"])).unwrap();
    let offline_task = offline_task["task"]["id"].as_str().unwrap();
    let offline = hub_line(&ok(&["repo", "tracker"]));
    assert!(offline.contains(", 3 unsent.\n"), "{offline}");
    let delivery = ok(&["machine", "hub"]);
    assert!(
        delivery.starts_with("Hub mini, failing since "),
        "{delivery}"
    );
    assert!(
        delivery.ends_with(", 3 unsent in 1 repository.\n"),
        "{delivery}"
    );
    assert_eq!(
        offline.matches("Operation timed out").count(),
        1,
        "{offline}"
    );
    ok(&["-b", "task", "run", offline_task, "offline-proof"]);
    let local_work: Value =
        serde_json::from_str(&ok(&["desktop", "task", offline_task, "--json"])).unwrap();
    let execution = &local_work["execution"]["work"];
    assert_eq!(execution["graph"]["position"]["kind"], "at");
    assert_eq!(execution["graph"]["position"]["step"], "end");
    assert_eq!(execution["graph_processes"].as_array().unwrap().len(), 1);

    // The worker retries when mini answers again. Mini writes the page, but
    // the relay drops the reply and holds reconnects until we read the write.
    // An explicit failed exchange begins the retry window after the Graph.
    assert!(!laptop(&["task", "sync", &identifier]).status.success());
    let _mini = loopflow_test_support::MachineServer::start(lf, &mini_home);
    fs::write(flags.join("drop-apply"), "Sum after rounding").unwrap();
    fs::remove_file(flags.join("down")).unwrap();
    let lost = flags.join("drop-apply.lost");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !lost.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the worker did not retry the plan"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(title(&plan.remote).as_deref(), Some("two"));
    assert_eq!(
        memory_text(&plan.remote, &plan.remote_path),
        "Sum after rounding"
    );
    mini(&["memory", "edit", memory, "Mini edits before the retry"]);
    let written = plan
        .remote
        .plan_records_since(
            remote_path,
            &plan.remote.plan_scope(remote_path).unwrap().unwrap(),
            0,
            usize::MAX,
        )
        .unwrap()
        .seq;
    fs::remove_file(lost).unwrap();

    // The worker drains the unsent fields; the replay changes nothing on mini.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let carrier = plan.local.plan_carrier(local_path).unwrap().unwrap();
        let unsent = plan
            .local
            .plan_unsent(local_path, &carrier.peer, 0)
            .unwrap()
            .count;
        if unsent == 0 && carrier.error.is_none() && carrier.not_taken.is_none() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "server left {unsent} unsent: {carrier:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(
        plan.remote
            .plan_records_since(
                remote_path,
                &plan.remote.plan_scope(remote_path).unwrap().unwrap(),
                0,
                usize::MAX
            )
            .unwrap()
            .seq,
        written
    );
    assert_eq!(title(&plan.local).as_deref(), Some("two"));
    assert_eq!(title(&plan.remote).as_deref(), Some("two"));
    assert_eq!(ok(&["repo", "tracker"]).trim(), "Hub mini.");
    assert_eq!(
        memory_text(&plan.remote, &plan.remote_path),
        "Mini edits before the retry"
    );
    assert_eq!(
        memory_text(&plan.local, &plan.local_path),
        "Mini edits before the retry"
    );
    let offline_id = loopflow_model::durable::TaskId::parse(offline_task).unwrap();
    assert_eq!(
        plan.remote.task(&offline_id).unwrap().unwrap().title,
        "made offline"
    );

    mini(&["memory", "edit", memory, "Mini edits after the exchange"]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while memory_text(&plan.local, &plan.local_path) != "Mini edits after the exchange" {
        assert!(
            std::time::Instant::now() < deadline,
            "the hub's edit did not arrive on the held connection"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for show in [
        ok(&["memory", "show", memory, "--json"]),
        mini(&["memory", "show", memory, "--json"]),
    ] {
        let note: Value = serde_json::from_str(&show).unwrap();
        assert_eq!(note["owner"], hub_wave.as_str());
        assert_eq!(note["body"], "Mini edits after the exchange");
    }
    assert!(git(bare, &["for-each-ref", "refs/loopflow/plan"]).is_empty());
}

/// Two people claim one Task before either Machine has seen the other's
/// claim. The first claim holds on both; the other Machine's run is stopped.
#[test]
fn of_two_claims_made_apart_the_first_holds_on_both_machines() {
    use loopflow_execution::work::task::TaskEventKind;
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    git(&plan.remote_path, &["config", "user.email", "ada@test.com"]);
    git(
        &plan.local_path,
        &["config", "user.email", "grace@test.com"],
    );
    let flags = fixture.root.path().join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let root = fixture.root.path();
    let _hub = loopflow_test_support::MachineServer::start(
        env!("CARGO_BIN_EXE_lf"),
        &root.join("remote/store"),
    );
    assert_success(&fixture.run(&["machine", "hub", "mini"]));
    let task = plan.task();
    plan.exchange();
    let grace = |args: &[&str]| {
        let output = fixture
            .command(args)
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&output);
    };
    let identifier = plan.remote.task(&task).unwrap().unwrap().identifier;
    loopflow_execution::store::ownership::claim_task(&plan.remote, &task)
        .unwrap()
        .unwrap();
    grace(&["task", "claim", &identifier]);
    let owner = |store: &loopflow_execution::store::sqlite::SqliteStore| {
        loopflow_execution::store::ownership::task_ownership(store, &task)
            .unwrap()
            .owner
            .and_then(|owner| owner.person_key)
    };
    assert_eq!(owner(&plan.local).as_deref(), Some("grace@test.com"));

    let _spoke = loopflow_test_support::MachineServer::start_with_path(
        env!("CARGO_BIN_EXE_lf"),
        &root.join("local"),
        &format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    grace(&["task", "sync", &identifier]);
    assert_eq!(owner(&plan.remote).as_deref(), Some("ada@test.com"));
    assert_eq!(owner(&plan.local).as_deref(), Some("ada@test.com"));
    let interrupted = |store: &loopflow_execution::store::sqlite::SqliteStore| {
        store
            .task_events_after(&task, 0)
            .unwrap()
            .iter()
            .any(|event| matches!(event.kind, TaskEventKind::Interrupt))
    };
    assert!(interrupted(&plan.local));
    assert!(!interrupted(&plan.remote));

    // Grace has seen Ada's claim now: claiming again takes the Task over.
    grace(&["task", "claim", &identifier]);
    grace(&["task", "sync", &identifier]);
    assert_eq!(owner(&plan.local).as_deref(), Some("grace@test.com"));
    let superseded = loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .superseded_by
        .and_then(|owner| owner.person_key);
    assert_eq!(superseded.as_deref(), Some("grace@test.com"));
}

#[test]
fn task_ownership_follows_claim_handoff_and_unassign_through_the_writer() {
    use loopflow_execution::durable::{OwnershipKind, TaskExecutionSource};
    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    let task = plan.task();
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let laptop = loopflow_execution::store::machines::local_machine(&plan.local)
        .unwrap()
        .id;
    loopflow_execution::store::ownership::claim_task(&plan.remote, &task)
        .unwrap()
        .unwrap();
    plan.exchange();
    // The laptop follows the claim; it routes to the owner, never allocating here.
    let route =
        loopflow_execution::store::ownership::task_execution_route(&plan.local, &task).unwrap();
    assert_eq!(
        (route.machine_id.clone(), route.source),
        (mini.clone(), TaskExecutionSource::Owner)
    );
    assert!(loopflow_execution::store::ownership::claim_task(&plan.local, &task).is_err());

    // Moving it to the laptop sends it from mini, the writer, over SSH.
    let handed = fixture.json(&[
        "--repo-id",
        plan.repository.as_str(),
        "task",
        "move",
        task.as_str(),
        "--machine",
        laptop.as_str(),
        "--json",
    ]);
    assert_eq!(handed["owner"]["machine"]["id"], laptop.as_str());
    let kinds = |store: &loopflow_execution::store::sqlite::SqliteStore| {
        loopflow_execution::store::ownership::task_ownership(store, &task)
            .unwrap()
            .log
            .iter()
            .map(|entry| entry.kind)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kinds(&plan.remote),
        [OwnershipKind::Claim, OwnershipKind::Claim]
    );
    plan.exchange();
    assert_eq!(
        loopflow_execution::store::ownership::task_execution_route(&plan.local, &task)
            .unwrap()
            .machine_id,
        laptop
    );

    // The laptop now writes; unassign keeps the history and leaves it unowned.
    let unassigned = fixture.json(&[
        "--repo-id",
        plan.repository.as_str(),
        "task",
        "unassign",
        task.as_str(),
        "--json",
    ]);
    assert!(unassigned["owner"].is_null());
    plan.exchange();
    for store in [&plan.local, &plan.remote] {
        let ownership = loopflow_execution::store::ownership::task_ownership(store, &task).unwrap();
        assert!(ownership.owner.is_none());
        assert_eq!(
            kinds(store),
            [
                OwnershipKind::Claim,
                OwnershipKind::Claim,
                OwnershipKind::Unassign
            ]
        );
    }
    assert!(!fixture.root.path().join("forbidden-effect").exists());
}

#[test]
fn set_machine_changes_local_preferences_without_copying_or_moving_work() {
    use loopflow_execution::durable::MachineSetting;
    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    let task = plan.task();
    plan.exchange();
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let laptop = loopflow_execution::store::machines::local_machine(&plan.local)
        .unwrap()
        .id;
    let wave = loopflow_execution::test_support::seed_wave_project(
        &plan.local,
        plan.local_path.to_str().unwrap(),
        "owners",
    )
    .unwrap()
    .wave_id;
    let output = fixture.run(&[
        "--repo-id",
        plan.repository.as_str(),
        "--wave",
        "owners",
        "set",
        "machine.tasks",
        mini.as_str(),
    ]);
    assert_success(&output);
    assert_eq!(
        loopflow_execution::store::placement::wave_owning_machine(
            &plan.local,
            &wave,
            MachineSetting::Tasks
        )
        .unwrap()
        .0,
        mini
    );
    assert_eq!(
        loopflow_execution::store::placement::wave_owning_machine(
            &plan.local,
            &wave,
            MachineSetting::Session
        )
        .unwrap()
        .0,
        laptop
    );
    assert!(!plan.remote_path.join(".lf/config.local.yaml").exists());
    assert_eq!(
        loopflow_execution::store::ownership::task_execution_route(&plan.local, &task)
            .unwrap()
            .machine_id,
        mini
    );
    assert!(
        loopflow_execution::store::ownership::task_ownership(&plan.local, &task)
            .unwrap()
            .log
            .is_empty()
    );
}

#[test]
fn search_reads_a_checkout_known_only_to_the_addressed_machine() {
    let machines = preview_machines();
    let repo = loopflow_test_support::TestRepo::new();
    let remote = machines.root.path().join("remote/store");
    let registered =
        support::register_task_without_pr(&remote, repo.path(), "main", &repo.head_sha());
    let store = loopflow_execution::store::open_sqlite(&remote.join("loopflow.db")).unwrap();
    let repository = store
        .repository_id(repo.path().to_str().unwrap())
        .unwrap()
        .unwrap();
    repo.create_file(
        "nested/remote-only.swift",
        "// peerReader\r\n😀 Reader\nstruct A {\n func read() {}\n}\n",
    );
    repo.create_file("src/B.swift", "struct B {\n func read() {}\n}");
    let _server = loopflow_test_support::MachineServer::start(env!("CARGO_BIN_EXE_lf"), &remote);
    let result = machines.json(&[
        "--machine",
        "mini",
        "--repo-id",
        repository.as_str(),
        "task",
        "find",
        registered.task.id.as_str(),
        "--json",
        "--",
        "rmt",
    ]);
    assert_eq!(
        result["paths"],
        serde_json::json!(["nested/remote-only.swift"])
    );
    assert_eq!(result["latest_scratch_page"], Value::Null);
    let matches = machines.json(&[
        "--machine",
        "mini",
        "--repo-id",
        repository.as_str(),
        "task",
        "grep",
        registered.task.id.as_str(),
        "--json",
        "--whole-word",
        "--",
        "Reader",
    ]);
    let hits = matches["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["path"], "nested/remote-only.swift");
    assert_eq!(hits[0]["line"], 2);
    assert_eq!(hits[0]["start"], 5);
    assert_eq!(hits[0]["end"], 11);
    assert_eq!(matches["truncated"], false);
    let symbols = |path: Option<&str>| {
        let mut args = vec![
            "--machine",
            "mini",
            "--repo-id",
            repository.as_str(),
            "task",
            "symbols",
            registered.task.id.as_str(),
            "read",
            "--json",
        ];
        if let Some(path) = path {
            args.extend(["--path", path]);
        }
        machines.json(&args)
    };
    let all = symbols(None);
    let definitions = all["hits"].as_array().unwrap();
    assert_eq!(definitions.len(), 2);
    assert_eq!(definitions[0]["container"], "A");
    assert_eq!(definitions[0]["line"], 4);
    assert_eq!(definitions[1]["container"], "B");
    assert_eq!(definitions[1]["line"], 2);
    assert_eq!(all["truncated"], false);
    assert_eq!(
        symbols(Some("src/B.swift"))["hits"],
        serde_json::json!([definitions[1]])
    );
}

/// Claude's project directory for a checkout.
fn claude_project(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert_success(&output);
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

#[test]
fn resume_moves_a_session_to_another_machine() {
    let fixture = preview_machines();
    let mini = fixture.json(&["machine", "list", "--json"])[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let repo = loopflow_test_support::TestRepo::new();
    let worktree = repo
        .create_named_worktree("move-demo")
        .canonicalize()
        .unwrap();
    let remote_checkout = fixture.root.path().join("remote/checkout");
    git(
        fixture.root.path(),
        &[
            "clone",
            "-q",
            repo.bare_path().to_str().unwrap(),
            remote_checkout.to_str().unwrap(),
        ],
    );
    git(&remote_checkout, &["config", "user.email", "test@test.com"]);
    git(&remote_checkout, &["config", "user.name", "Jack"]);
    let remote_checkout = remote_checkout.canonicalize().unwrap();
    let remote_home = fixture.root.path().join("remote/store");
    let managed = remote_checkout.parent().unwrap().join("managed");
    fs::write(
        remote_home.join("config.yaml"),
        format!("workspaces_dir: {}\n", managed.display()),
    )
    .unwrap();
    let repository = loopflow_execution::durable::RepositoryId::new();
    let local =
        loopflow_execution::store::open_sqlite(&fixture.root.path().join("local/loopflow.db"))
            .unwrap();
    let remote = loopflow_execution::store::open_sqlite(
        &fixture.root.path().join("remote/store/loopflow.db"),
    )
    .unwrap();
    loopflow_execution::repository::location::bind_repository(
        &local,
        repo.path().canonicalize().unwrap().to_str().unwrap(),
        &repository,
    )
    .unwrap();
    loopflow_execution::repository::location::bind_repository(
        &remote,
        remote_checkout.to_str().unwrap(),
        &repository,
    )
    .unwrap();

    // A Claude conversation in the worktree, admitted the way connecting admits it.
    let conversation = "0199a213-81c0-7800-8aa1-bbab2a035a53";
    let transcript = format!(
        "{{\"type\":\"user\",\"sessionId\":\"{conversation}\",\"cwd\":\"{}\",\"message\":{{\"role\":\"user\",\"content\":\"keep going\"}}}}\n",
        worktree.display()
    );
    let project = fixture
        .root
        .path()
        .join("local/.claude/projects")
        .join(claude_project(&worktree));
    fs::create_dir_all(project.join(format!("{conversation}/subagents"))).unwrap();
    fs::write(project.join(format!("{conversation}.jsonl")), &transcript).unwrap();
    fs::write(
        project.join(format!("{conversation}/subagents/agent.jsonl")),
        "{}\n",
    )
    .unwrap();
    let admitted = fixture
        .command(&["session", "resume", conversation, "--prepare", "--json"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_success(&admitted);
    let session = serde_json::from_slice::<Value>(&admitted.stdout).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    fs::write(worktree.join("notes.txt"), "uncommitted\n").unwrap();

    let moved = fixture
        .command(&[
            "--machine",
            "mini",
            "resume",
            &session,
            "--prepare",
            "--json",
        ])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_success(&moved);
    let record: Value = serde_json::from_slice(&moved.stdout).unwrap();
    assert_eq!(record["id"], session.as_str());
    assert_eq!(record["workspace"]["machine_id"], mini.as_str());

    // The uncommitted edit reached origin on the Session's branch.
    let pushed = git(repo.bare_path(), &["show", "move-demo:notes.txt"]);
    assert_eq!(pushed, "uncommitted");
    // Mini holds the same Session in a worktree of the branch, with the transcript.
    let arrived = remote.session(&session).unwrap().unwrap();
    assert!(arrived.completed_at.is_none());
    assert!(arrived.cwd.starts_with(&managed), "{:?}", arrived.cwd);
    let listed = Command::new(env!("CARGO_BIN_EXE_lf"))
        .env_clear()
        .env("HOME", fixture.root.path().join("remote"))
        .env("LF_HOME", &remote_home)
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .env("PATH", "/usr/bin:/bin")
        .current_dir(&remote_checkout)
        .args(["ws", "ls", "--json"])
        .output()
        .unwrap();
    assert_success(&listed);
    let reply: Value = serde_json::from_slice(&listed.stdout).unwrap();
    let rows = reply["workspaces"].as_array().unwrap();
    let workspace = rows
        .iter()
        .find(|row| row["path"] == arrived.cwd.to_str().unwrap())
        .unwrap();
    assert!(workspace["id"].as_str().unwrap().starts_with("ws_"));
    assert_eq!(
        git(&arrived.cwd, &["branch", "--show-current"]),
        "move-demo"
    );
    assert_eq!(
        fs::read_to_string(arrived.cwd.join("notes.txt")).unwrap(),
        "uncommitted\n"
    );
    let placed = fixture
        .root
        .path()
        .join("remote/.claude/projects")
        .join(claude_project(&arrived.cwd.canonicalize().unwrap()));
    assert_eq!(
        fs::read_to_string(placed.join(format!("{conversation}.jsonl"))).unwrap(),
        transcript
    );
    assert!(placed
        .join(format!("{conversation}/subagents/agent.jsonl"))
        .is_file());
    // The laptop's row names where it went, and resuming it here follows it there.
    assert_eq!(
        local.session_moved_to(&session).unwrap().unwrap().as_str(),
        mini
    );
    let followed = fixture
        .command(&["resume", &session, "--prepare", "--json"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_success(&followed);
    let followed: Value = serde_json::from_slice(&followed.stdout).unwrap();
    assert_eq!(followed["workspace"]["machine_id"], mini.as_str());
    assert!(!fixture.root.path().join("forbidden-effect").exists());
}

#[test]
fn a_mid_merge_worktree_refuses_to_move() {
    let fixture = preview_machines();
    let repo = loopflow_test_support::TestRepo::new();
    let worktree = repo
        .create_named_worktree("merging")
        .canonicalize()
        .unwrap();
    let conversation = "0199a213-81c0-7800-8aa1-bbab2a035a54";
    let project = fixture
        .root
        .path()
        .join("local/.claude/projects")
        .join(claude_project(&worktree));
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join(format!("{conversation}.jsonl")),
        format!(
            "{{\"type\":\"user\",\"sessionId\":\"{conversation}\",\"cwd\":\"{}\"}}\n",
            worktree.display()
        ),
    )
    .unwrap();
    let admitted = fixture
        .command(&["session", "resume", conversation, "--prepare", "--json"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_success(&admitted);
    let session = serde_json::from_slice::<Value>(&admitted.stdout).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let head = git(&worktree, &["rev-parse", "HEAD"]);
    fs::write(git_dir(&worktree).join("MERGE_HEAD"), format!("{head}\n")).unwrap();

    let refused = fixture
        .command(&["--machine", "mini", "resume", &session, "--prepare"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("mid-merge"), "{stderr}");
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), head);
    let local =
        loopflow_execution::store::open_sqlite(&fixture.root.path().join("local/loopflow.db"))
            .unwrap();
    assert!(local.session_moved_to(&session).unwrap().is_none());
}

fn git_dir(worktree: &Path) -> std::path::PathBuf {
    std::path::PathBuf::from(git(worktree, &["rev-parse", "--absolute-git-dir"]))
}

/// A Task the laptop owns, checked out on `branch` in a worktree of the
/// laptop's checkout, with mini knowing it through planning.
fn placed_task(
    plan: &SharedPlan,
    branch: &str,
) -> (loopflow_execution::durable::TaskId, std::path::PathBuf) {
    let task = plan.task();
    plan.exchange();
    let worktree = place(plan, &task, branch);
    (task, worktree)
}

/// Check `task` out on the laptop, owned there.
fn place(
    plan: &SharedPlan,
    task: &loopflow_execution::durable::TaskId,
    branch: &str,
) -> std::path::PathBuf {
    use loopflow_execution::work::task::{TaskPr, TaskPrId};
    let worktree = plan.local_path.with_file_name(format!(
        "{}.{branch}",
        plan.local_path.file_name().unwrap().to_str().unwrap()
    ));
    git(
        &plan.local_path,
        &[
            "worktree",
            "add",
            "-b",
            branch,
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let worktree = worktree.canonicalize().unwrap();
    let now = time::OffsetDateTime::now_utc();
    loopflow_execution::store::ownership::place_task(
        &plan.local,
        task,
        &worktree,
        branch,
        &TaskPr {
            id: TaskPrId::new(),
            task_id: task.clone(),
            sequence: 1,
            slug: branch.into(),
            branch: branch.into(),
            base_commit: git(&worktree, &["rev-parse", "HEAD"]),
            parent_pr_id: None,
            publication: None,
            merge_commit: None,
            abandoned_at: None,
            ci_observation: None,
            github_observation: None,
            linear_attachment_id: None,
            linear_comment_id: None,
            linear_link_error: None,
            created_at: now,
            updated_at: now,
        },
    )
    .unwrap();
    if !plan.local.task_owned(task).unwrap() {
        loopflow_execution::store::ownership::claim_task(&plan.local, task).unwrap();
    }
    worktree
}

/// A Claude conversation in `cwd`, admitted the way connecting admits it.
fn claude_conversation(fixture: &Machines, cwd: &Path, conversation: &str) -> String {
    import_claude_conversation(
        &fixture.root.path().join("local"),
        cwd,
        conversation,
        fixture.command(&[]),
    )
}

fn import_claude_conversation(
    home: &Path,
    cwd: &Path,
    conversation: &str,
    mut lf: Command,
) -> String {
    let project = home.join(".claude/projects").join(claude_project(cwd));
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join(format!("{conversation}.jsonl")),
        format!(
            "{{\"type\":\"user\",\"sessionId\":\"{conversation}\",\"cwd\":\"{}\",\"message\":{{\"role\":\"user\",\"content\":\"keep going\"}}}}\n",
            cwd.display()
        ),
    )
    .unwrap();
    let admitted = lf
        .args(["session", "resume", conversation, "--prepare", "--json"])
        .current_dir(cwd)
        .output()
        .unwrap();
    assert_success(&admitted);
    serde_json::from_slice::<Value>(&admitted.stdout).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The Task waits at `explore` of a captured graph it took up.
fn at_explore(db: &Path, task: &loopflow_execution::durable::TaskId) {
    let graph = serde_json::json!({"name": "feature", "steps": [{"Skill": {"skill": {"name": "explore"}, "id": null, "interactive": true, "returns": null, "sources": []}}]});
    let db = rusqlite::Connection::open(db).unwrap();
    db.execute(
        "INSERT INTO runs(task_id,graph,step,updated_at) VALUES(?1,?2,'explore',1)",
        rusqlite::params![task.as_str(), graph.to_string()],
    )
    .unwrap();
}

#[test]
fn task_move_carries_ownership_graph_and_session() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "move-task");
    at_explore(&fixture.root.path().join("local/loopflow.db"), &task);
    let session = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a55");
    fs::write(worktree.join("notes.txt"), "uncommitted\n").unwrap();
    // Open to a person, with a steer no Session has read yet.
    plan.local
        .set_work_open(
            &loopflow_model::id::WorkId::parse(task.as_str()).unwrap(),
            true,
        )
        .unwrap();
    let opened = plan.local.task_open_at(&task).unwrap();
    plan.local
        .save_steer(
            &loopflow_model::durable::WorkRef::Task(task.clone()),
            &loopflow_model::durable::Author::Named("Jack".into()),
            "keep existing session keys valid",
        )
        .unwrap();

    let output = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini", "--json"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&output);
    let ownership: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(ownership["owner"]["machine"]["id"], mini.as_str());

    // The worktree's edit reached origin on the Task's branch.
    assert_eq!(
        git(plan._repos[0].bare_path(), &["show", "move-task:notes.txt"]),
        "uncommitted"
    );
    // Mini owns the Task, checked out on its branch, at the same step.
    let owner = loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(owner.machine.id, Some(mini.clone()));
    let arrived = plan.remote.task(&task).unwrap().unwrap();
    let checkout = arrived.worktree.clone().unwrap();
    assert_eq!(git(&checkout, &["branch", "--show-current"]), "move-task");
    assert_eq!(
        fs::read_to_string(checkout.join("notes.txt")).unwrap(),
        "uncommitted\n"
    );
    let remote_db =
        rusqlite::Connection::open(fixture.root.path().join("remote/store/loopflow.db")).unwrap();
    let step: String = remote_db
        .query_row(
            "SELECT step FROM primary_runs WHERE task_id=?1",
            [task.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(step, "explore");
    // It stays open to the person and still has the unread steer to read.
    assert_eq!(plan.remote.task_open_at(&task).unwrap(), opened);
    assert_eq!(
        plan.remote.pending_task_steers(&task).unwrap(),
        plan.local.pending_task_steers(&task).unwrap()
    );
    assert_eq!(plan.remote.pending_task_steers(&task).unwrap().len(), 1);
    // Its conversation came along as the Task's Session, in the Task's checkout.
    let moved = plan.remote.session(&session).unwrap().unwrap();
    assert!(moved.completed_at.is_none());
    assert_eq!(moved.task_id.as_ref(), Some(&task));
    assert_eq!(
        moved.cwd.canonicalize().unwrap(),
        checkout.canonicalize().unwrap()
    );
    // The laptop routes the Task and its conversation to mini.
    assert_eq!(
        loopflow_execution::store::ownership::task_execution_route(&plan.local, &task)
            .unwrap()
            .machine_id,
        mini
    );
    let resumed = fixture
        .command(&["resume", "--task", task.as_str(), "--prepare", "--json"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&resumed);
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(resumed["id"], session.as_str());
    assert_eq!(resumed["workspace"]["machine_id"], mini.as_str());
}

/// Step 4 demo step 4: a steer retracted before any Session claimed it stays
/// behind, and a move whose arrival answer was lost delivers again under the
/// same move ID. Mini hands back the receipt it issued the first time, and
/// nothing it holds for the Work is doubled.
#[test]
fn a_retried_move_after_a_lost_arrival_answer_returns_the_first_receipt() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "lost-receipt");
    at_explore(&fixture.root.path().join("local/loopflow.db"), &task);
    let session = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a61");
    let work = loopflow_model::durable::WorkRef::Task(task.clone());
    let author = loopflow_model::durable::Author::Named("Jack".into());
    plan.local
        .save_steer(&work, &author, "keep existing session keys valid")
        .unwrap();
    let withdrawn = plan
        .local
        .save_steer(&work, &author, "rotate every key tonight")
        .unwrap();
    assert!(matches!(
        plan.local.retract_steer(&withdrawn.id).unwrap(),
        Some(loopflow_storage::steer::SteerRetraction::Retracted { .. })
    ));

    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    executable(
        &remote_lf,
        &working.replacen(
            "exec ",
            "case \"$*\" in *'session receive --receipt') \"$LF_BIN\" \"$@\" >/dev/null || exit 1; echo 'connection dropped' >&2; exit 1;; esac\nexec ",
            1,
        ),
    );
    let args = ["task", "move", task.as_str(), "--machine", "mini"];
    let command = || {
        fixture
            .command(&args)
            .current_dir(&plan.local_path)
            .output()
            .unwrap()
    };
    assert!(!command().status.success());
    let sent = plan.local.task_move_in_flight(&task).unwrap().unwrap();
    assert!(matches!(
        sent.stage,
        loopflow_storage::sqlite::work_moves::MoveStage::Sent { .. }
    ));
    let first = plan.remote.task_arrival_on(&task, &mini).unwrap().unwrap();
    assert_eq!(first.move_id, sent.move_id);
    assert_eq!(plan.local.move_arrival(&sent.move_id).unwrap(), None);

    executable(&remote_lf, &working);
    assert_success(&command());
    assert_eq!(
        plan.local.move_arrival(&sent.move_id).unwrap(),
        Some(first.clone()),
        "the retry settles the laptop with mini's first receipt"
    );
    assert_eq!(
        plan.remote.task_arrival_on(&task, &mini).unwrap(),
        Some(first)
    );
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_none());

    let remote_db =
        rusqlite::Connection::open(fixture.root.path().join("remote/store/loopflow.db")).unwrap();
    let count = |sql: &str, key: &str| -> i64 {
        remote_db.query_row(sql, [key], |row| row.get(0)).unwrap()
    };
    assert_eq!(
        count(
            "SELECT count(*) FROM work_moves WHERE work_id=?1",
            task.as_str()
        ),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM runs WHERE task_id=?1", task.as_str()),
        1
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM workspaces WHERE work_id=?1",
            task.as_str()
        ),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM agent_sessions WHERE id=?1", &session),
        1
    );
    let pending = plan.remote.pending_task_steers(&task).unwrap();
    assert_eq!(
        pending
            .iter()
            .map(|steer| steer.text.as_str())
            .collect::<Vec<_>>(),
        ["keep existing session keys valid"],
        "the retracted steer stays behind, the other arrives once"
    );
}

/// Antigravity keeps no transcript another Machine's `agy` can resume: its
/// Task's conversation arrives as a fresh conversation seeded with its log.
#[test]
fn an_antigravity_tasks_conversation_arrives_seeded_from_its_log() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let (task, worktree) = placed_task(&plan, "agy-move");
    at_explore(&fixture.root.path().join("local/loopflow.db"), &task);
    let thread = "0199a213-81c0-7800-8aa1-bbab2a035a62";
    let home = fixture.root.path().join("local");
    let (session, input, _) =
        support::prepare_conversation(&home, &worktree, "agy", "Rotate the session keys");
    support::record_native(&home, &session, &input, thread);
    let transcript = loopflow_harness::transcript::antigravity::file(
        &home.join(".gemini/antigravity-cli"),
        thread,
    );
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(
        &transcript,
        [
            serde_json::json!({"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-06T08:41:18Z","source":"USER_EXPLICIT","content":"<USER_REQUEST>\nRotate the session keys.\n</USER_REQUEST>"}),
            serde_json::json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-06T08:41:22Z","source":"MODEL","model":"gemini-3.8-flash-high","content":"Keys rotate at the next login."}),
        ]
        .map(|row| row.to_string() + "\n")
        .concat(),
    )
    .unwrap();
    let bound = fixture
        .command(&["session", "bind", &session, "--task", task.as_str()])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_success(&bound);

    let output = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&output);

    let arrived = plan.remote.session(&session).unwrap().unwrap();
    assert_eq!(arrived.provider.as_deref(), Some("agy"));
    assert_eq!(arrived.task_id.as_ref(), Some(&task));
    let seed = arrived.request.expect("the arrived Session's first turn");
    assert!(
        seed.starts_with("This is a restart of the conversation that began in agy."),
        "{seed}"
    );
    assert!(seed.contains("conversation.md"), "{seed}");
    assert!(seed.contains("Rotate the session keys."), "{seed}");
    assert!(seed.contains("Keys rotate at the next login."), "{seed}");
    // A fresh conversation: no provider thread carried over, no transcript written.
    let remote_db =
        rusqlite::Connection::open(fixture.root.path().join("remote/store/loopflow.db")).unwrap();
    let thread_here: Option<String> = remote_db
        .query_row(
            "SELECT provider_thread FROM session_inputs WHERE session_id=?1 ORDER BY seq DESC LIMIT 1",
            [&session],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(thread_here, None);
    assert!(!loopflow_harness::transcript::antigravity::file(
        &fixture.root.path().join("remote/.gemini/antigravity-cli"),
        thread,
    )
    .exists());
}

#[test]
fn a_move_that_did_not_arrive_shows_in_status_and_the_same_command_delivers_it() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "retry-move");
    at_explore(&fixture.root.path().join("local/loopflow.db"), &task);
    let session = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a58");
    let paused = fixture
        .command(&["task", "pause", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&paused);
    let hold = plan.local.task_pause(&task).unwrap().unwrap();
    fs::write(worktree.join("notes.txt"), "sent once\n").unwrap();
    // Mini answers the check, then falls over receiving what was sent.
    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    executable(
        &remote_lf,
        &working.replacen(
            "#!/bin/sh\n",
            "#!/bin/sh\ncase \"$*\" in *'session receive'*) case \"$*\" in *--check*) ;; *) echo 'mini fell over' >&2; exit 1;; esac;; esac\n",
            1,
        ),
    );

    let failed = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert!(!failed.status.success());
    let stderr = String::from_utf8_lossy(&failed.stderr);
    let name = plan.local.task(&task).unwrap().unwrap().identifier;
    let retry = format!("lf task move {name} --machine mini");
    assert!(stderr.contains(&retry), "{stderr}");
    let take_back = format!("take back: lf task claim {name}");
    assert!(stderr.contains(&take_back), "{stderr}");

    // Status reads mini's server, where the Task runs.
    let _mini = served_mini(&fixture);
    let status = fixture
        .command(&["task", "status", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&status);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(status.contains("Moving to mini since"), "{status}");
    assert!(status.contains("sent, arrival unknown"), "{status}");
    assert!(status.contains(&format!("retry: {retry}")), "{status}");
    assert!(status.contains(&take_back), "{status}");
    // The lists read the move the same way, not as a Task that runs on mini.
    for args in [&["task", "list"][..], &["machine", "list"][..]] {
        let listed = fixture
            .command(args)
            .current_dir(&plan.local_path)
            .output()
            .unwrap();
        assert_success(&listed);
        let listed = String::from_utf8_lossy(&listed.stdout);
        let row = listed
            .lines()
            .find(|line| line.contains(&name))
            .unwrap_or_else(|| panic!("{name} missing from:\n{listed}"));
        assert!(row.contains("Moving to mini since"), "{row}");
        assert!(row.contains("sent, arrival unknown"), "{row}");
    }

    // The retry delivers what was sent: nothing is committed or pushed again.
    executable(&remote_lf, &working);
    fs::write(worktree.join("notes.txt"), "edited after sending\n").unwrap();
    let retried = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&retried);
    let stderr = String::from_utf8_lossy(&retried.stderr);
    assert!(stderr.contains("move to mini"), "{stderr}");
    assert!(!stderr.contains("Committed and pushed"), "{stderr}");
    assert_eq!(
        git(
            plan._repos[0].bare_path(),
            &["show", "retry-move:notes.txt"]
        ),
        "sent once"
    );
    let owner = loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(owner.machine.id, Some(mini));
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_none());
    assert_eq!(plan.remote.task_pause(&task).unwrap(), Some(hold));
    assert_eq!(plan.local.task_pause(&task).unwrap(), None);
    assert!(plan.remote.task_primary(&task).unwrap().is_some());
    // The conversation that left with the first send arrived with the retry.
    let arrived = plan.remote.session(&session).unwrap().unwrap();
    assert!(arrived.completed_at.is_none());
    assert_eq!(arrived.task_id.as_ref(), Some(&task));
    let status = fixture
        .command(&["task", "status", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(
        status
            .lines()
            .any(|line| line.starts_with("Runs on mini since ")
                && line.ends_with("; read from its server.")),
        "{status}"
    );
}

#[test]
fn a_failed_conversation_import_keeps_the_move_available_for_retry() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "retry-conversation");
    let conversation = "0199a213-81c0-7800-8aa1-bbab2a035a60";
    let session = claude_conversation(&fixture, &worktree, conversation);
    let blocked = fixture.root.path().join("remote/.claude");
    fs::write(&blocked, "blocks the transcript directory").unwrap();

    let failed = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(plan.remote.task(&task).unwrap().unwrap().worktree.is_some());
    assert_eq!(plan.remote.task_arrival_on(&task, &mini).unwrap(), None);

    fs::remove_file(&blocked).unwrap();
    let retried = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&retried);
    assert!(plan.remote.task_arrival_on(&task, &mini).unwrap().is_some());
    let arrived = plan.remote.session(&session).unwrap().unwrap();
    let project = fixture
        .root
        .path()
        .join("remote/.claude/projects")
        .join(claude_project(&arrived.cwd));
    assert!(project.join(format!("{conversation}.jsonl")).is_file());
}

/// Mini never took the Task it was sent, and the laptop claims it back: the
/// move is over, so status shows none and moving it again begins a new move
/// instead of delivering the old one.
#[test]
fn claiming_a_task_back_ends_a_move_that_never_arrived() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "claimed-back");
    fs::write(worktree.join("notes.txt"), "sent once\n").unwrap();
    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    executable(
        &remote_lf,
        &working.replacen(
            "#!/bin/sh\n",
            "#!/bin/sh\ncase \"$*\" in *'session receive'*) case \"$*\" in *--check*) ;; *) echo 'mini fell over' >&2; exit 1;; esac;; esac\n",
            1,
        ),
    );
    let failed = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert!(!failed.status.success());

    let claimed = fixture
        .command(&["task", "claim", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&claimed);
    let status = fixture
        .command(&["task", "status", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&status);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(!status.contains("Moving to mini"), "{status}");

    executable(&remote_lf, &working);
    fs::write(worktree.join("notes.txt"), "edited after claiming\n").unwrap();
    let moved = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&moved);
    assert_eq!(
        git(
            plan._repos[0].bare_path(),
            &["show", "claimed-back:notes.txt"]
        ),
        "edited after claiming"
    );
    let owner = loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(owner.machine.id, Some(mini));
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_none());
}

#[test]
fn retrying_a_move_after_a_run_keeps_the_destination_running() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let (task, _) = placed_task(&plan, "ran-on-arrival");
    let command = |args: &[&str]| {
        fixture
            .command(args)
            .current_dir(&plan.local_path)
            .output()
            .unwrap()
    };
    assert_success(&command(&["task", "pause", task.as_str()]));
    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    executable(
        &remote_lf,
        &working.replacen(
            "exec ",
            r#"case "$*" in *'session receive --receipt') "$LF_BIN" "$@" >/dev/null || exit 1; exit 255;; esac
exec "#,
            1,
        ),
    );
    let args = ["task", "move", task.as_str(), "--machine", "mini"];
    assert!(!command(&args).status.success());
    assert!(plan.remote.task_pause(&task).unwrap().is_some());
    plan.remote.place_moved_task_pause(&task, None).unwrap();
    executable(&remote_lf, &working);
    assert_success(&command(&args));
    assert_eq!(plan.remote.task_pause(&task).unwrap(), None);
    assert_eq!(plan.local.task_pause(&task).unwrap(), None);
}

/// Mini took the Task in, but its answer never reached the laptop, which
/// still holds the move as sent. Claiming it back on the laptop asks mini
/// first: it arrived, so the claim is mini's to write, and the Task stays on
/// mini alone rather than running on both.
#[test]
fn claiming_back_a_task_whose_arrival_answer_was_lost_leaves_it_on_its_target() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, _worktree) = placed_task(&plan, "answer-lost");
    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    executable(
        &remote_lf,
        &working.replacen(
            "exec ",
            "case \"$*\" in *'session receive --receipt') \"$LF_BIN\" \"$@\" >/dev/null || exit 1; echo 'connection dropped' >&2; exit 1;; esac\nexec ",
            1,
        ),
    );
    let failed = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(plan.remote.task_arrival_on(&task, &mini).unwrap().is_some());
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_some());

    executable(&remote_lf, &working);
    // The claim and the status read reach mini's server, where the Task runs.
    let _mini = served_mini(&fixture);
    let claimed = fixture
        .command(&["task", "claim", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&claimed);
    let owner = loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(owner.machine.id, Some(mini.clone()));
    let local = loopflow_execution::store::ownership::task_ownership(&plan.local, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(local.machine.id, Some(mini));
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_none());
    let status = fixture
        .command(&["task", "status", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&status);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(
        status
            .lines()
            .any(|line| line.starts_with("Runs on mini since ")
                && line.ends_with("; read from its server.")),
        "{status}"
    );
    assert!(!status.contains("Moving to mini"), "{status}");
}

/// The laptop sent the Task and mini fell over receiving it. The same move
/// addressed to mini from the laptop (`lf --machine mini task move X --machine
/// mini`) runs on the laptop, which holds what it sent, and delivers it.
#[test]
fn a_sent_move_forwarded_to_its_target_delivers_what_was_sent() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "forwarded-retry");
    at_explore(&fixture.root.path().join("local/loopflow.db"), &task);
    fs::write(worktree.join("notes.txt"), "sent once\n").unwrap();
    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    executable(
        &remote_lf,
        &working.replacen(
            "#!/bin/sh\n",
            "#!/bin/sh\ncase \"$*\" in *'session receive'*) case \"$*\" in *--check*) ;; *) echo 'mini fell over' >&2; exit 1;; esac;; esac\n",
            1,
        ),
    );
    let failed = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert!(!failed.status.success());
    executable(&remote_lf, &working);

    fs::write(worktree.join("notes.txt"), "edited after sending\n").unwrap();
    let retried = fixture
        .command(&[
            "--machine",
            "mini",
            "task",
            "move",
            task.as_str(),
            "--machine",
            "mini",
        ])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&retried);
    let stderr = String::from_utf8_lossy(&retried.stderr);
    assert!(stderr.contains("move to mini"), "{stderr}");
    assert!(!stderr.contains("Committed and pushed"), "{stderr}");
    assert_eq!(
        git(
            plan._repos[0].bare_path(),
            &["show", "forwarded-retry:notes.txt"]
        ),
        "sent once"
    );
    let owner = loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(owner.machine.id, Some(mini));
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_none());
}

/// The laptop began moving the Task and was killed before sending it. The same
/// move addressed to mini from the laptop runs on the laptop, which holds the
/// move, and carries it on.
#[test]
fn a_leaving_move_forwarded_to_its_target_carries_on() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "forwarded-leaving");
    loopflow_execution::store::ownership::begin_task_move(&plan.local, &task, &mini).unwrap();
    fs::write(worktree.join("notes.txt"), "halfway\n").unwrap();

    let retried = fixture
        .command(&[
            "--machine",
            "mini",
            "task",
            "move",
            task.as_str(),
            "--machine",
            "mini",
        ])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&retried);
    let stderr = String::from_utf8_lossy(&retried.stderr);
    assert!(stderr.contains("Carrying on"), "{stderr}");
    assert_eq!(
        git(
            plan._repos[0].bare_path(),
            &["show", "forwarded-leaving:notes.txt"]
        ),
        "halfway"
    );
    let owner = loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(owner.machine.id, Some(mini));
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_none());
}

/// The move reached mini's check but never arrived. Mini remembers which
/// Machine the move comes from, so the same command run on mini asks the
/// laptop for it and delivers it there.
#[test]
fn a_move_retried_on_its_target_asks_the_machine_it_comes_from() {
    checked_move_on_target(false);
}

#[test]
fn a_move_checked_on_its_target_stays_a_past_check_after_source_claim_back() {
    checked_move_on_target(true);
}

fn checked_move_on_target(claim_back: bool) {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "retry-on-mini");
    // Mini reaches the laptop over its own SSH.
    let local = fixture.root.path().join("local");
    fs::create_dir_all(local.join(".local/bin")).unwrap();
    executable(
        &local.join(".local/bin/lf"),
        &format!(
            "#!/bin/sh\nexport LF_HOME='{}' LF_BIN='{}'\nexec '{}' \"$@\"\n",
            local.display(),
            env!("CARGO_BIN_EXE_lf"),
            env!("CARGO_BIN_EXE_lf"),
        ),
    );
    executable(
        &fixture.root.path().join("remote/.local/bin/ssh"),
        &format!(
            "#!/bin/sh\nfor arg in \"$@\"; do remote_command=\"$arg\"; done\ncd '{}' || exit 1\nexec env -i HOME='{}' PATH=/usr/bin:/bin bash -c \"$remote_command\"\n",
            local.display(),
            local.display()
        ),
    );
    // A person at mini runs lf there.
    let remote = fixture.root.path().join("remote");
    let on_mini = |args: &[&str]| {
        Command::new(remote.join(".local/bin/lf"))
            .env_clear()
            .env("HOME", &remote)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", remote.join(".local/bin").display()),
            )
            .current_dir(&plan.remote_path)
            .args(args)
            .output()
            .unwrap()
    };
    assert_success(&on_mini(&["machine", "add", "laptop"]));

    at_explore(&fixture.root.path().join("local/loopflow.db"), &task);
    fs::write(worktree.join("notes.txt"), "sent once\n").unwrap();
    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    executable(
        &remote_lf,
        &working.replacen(
            "#!/bin/sh\n",
            "#!/bin/sh\ncase \"$*\" in *'session receive'*) case \"$*\" in *--check*) ;; *) echo 'mini fell over' >&2; exit 1;; esac;; esac\n",
            1,
        ),
    );
    let failed = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert!(!failed.status.success());
    executable(&remote_lf, &working);

    let check = plan.remote.task_move_check(&task).unwrap().unwrap();
    assert_eq!(
        check.from_machine_id,
        loopflow_execution::store::machines::local_machine(&plan.local)
            .unwrap()
            .id
    );
    let status = on_mini(&["task", "status", task.as_str()]);
    assert_success(&status);
    let status = String::from_utf8(status.stdout).unwrap();
    let checked_line = format!(
        "Checked move from laptop at {}",
        chrono::DateTime::from_timestamp(check.at, 0)
            .unwrap()
            .with_timezone(&chrono::Local)
            .format("%b %-d %H:%M")
    );
    assert!(status.contains(&checked_line), "{status}");
    assert!(status.contains("Unowned"), "{status}");
    assert!(status.contains("Not checked out on "), "{status}");
    assert!(!status.contains("Moving to"), "{status}");
    let retry = status
        .lines()
        .find_map(|line| line.trim().strip_prefix("retry: lf "))
        .unwrap_or_else(|| panic!("{status}"));
    let identifier = plan.remote.task(&task).unwrap().unwrap().identifier;
    assert!(
        retry.starts_with(&format!("task move {identifier} --machine ")),
        "{status}"
    );
    if claim_back {
        let claimed = fixture
            .command(&["task", "claim", task.as_str()])
            .current_dir(&plan.local_path)
            .output()
            .unwrap();
        assert_success(&claimed);
        assert_eq!(
            loopflow_execution::store::ownership::task_ownership(&plan.local, &task)
                .unwrap()
                .owner
                .unwrap()
                .machine
                .id,
            Some(
                loopflow_execution::store::machines::local_machine(&plan.local)
                    .unwrap()
                    .id
            )
        );
        let after = on_mini(&["task", "status", task.as_str()]);
        assert_success(&after);
        let after = String::from_utf8(after.stdout).unwrap();
        assert!(after.contains(&checked_line), "{after}");
        assert!(after.contains(retry), "{after}");
        assert!(after.contains("Unowned"), "{after}");
        assert!(after.contains("Not checked out on "), "{after}");
        assert!(!after.contains("Moving to"), "{after}");
        assert!(
            loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
                .unwrap()
                .owner
                .is_none()
        );
        return;
    }
    // The laptop's retry line names mini by the laptop's label; on mini the
    // refusal prints the check and the command that works there.
    let laptop_line = on_mini(&["task", "move", task.as_str(), "--machine", "mini"]);
    assert!(!laptop_line.status.success());
    let refusal = String::from_utf8_lossy(&laptop_line.stderr);
    assert!(refusal.contains(&checked_line), "{refusal}");
    assert!(refusal.contains(retry), "{refusal}");
    let retried = on_mini(&retry.split(' ').collect::<Vec<_>>());
    assert_success(&retried);
    let stderr = String::from_utf8_lossy(&retried.stderr);
    assert!(stderr.contains("move to"), "{stderr}");
    let owner = loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(owner.machine.id, Some(mini));
    assert_eq!(plan.remote.task_move_check(&task).unwrap(), None);
    let arrived_status = on_mini(&["task", "status", task.as_str()]);
    assert_success(&arrived_status);
    assert!(!String::from_utf8_lossy(&arrived_status.stdout).contains("Checked move from"));
    // The laptop heard it arrived.
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_none());
    assert_eq!(
        git(
            plan._repos[0].bare_path(),
            &["show", "retry-on-mini:notes.txt"]
        ),
        "sent once"
    );
}

/// Mini sends the Task back to the laptop, and its reply never arrives. Mini
/// recorded what it sent, so the same command delivers the conversation
/// that left with the first send.
#[test]
fn a_task_sent_without_its_reply_delivers_its_conversation_when_repeated() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let laptop_id = loopflow_execution::store::machines::local_machine(&plan.local)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "lost-reply");
    at_explore(&fixture.root.path().join("local/loopflow.db"), &task);
    let session = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a59");
    let move_to = |machine: &str| {
        fixture
            .command(&["task", "move", task.as_str(), "--machine", machine])
            .current_dir(&plan.local_path)
            .output()
            .unwrap()
    };
    assert_success(&move_to("mini"));
    assert!(plan
        .remote
        .session(&session)
        .unwrap()
        .unwrap()
        .completed_at
        .is_none());

    // Mini sends, then its reply is lost on the way back.
    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    let lf = env!("CARGO_BIN_EXE_lf");
    executable(
        &remote_lf,
        &working.replacen(
            "\nexec ",
            &format!("\ncase \"$*\" in *'session send'*--to*) case \"$*\" in *--arrived*) ;; *) '{lf}' \"$@\" >/dev/null; echo 'connection reset' >&2; exit 255;; esac;; esac\nexec "),
            1,
        ),
    );
    let laptop = gethostname::gethostname().to_string_lossy().into_owned();
    let laptop = laptop.split('.').next().unwrap().to_string();
    let lost = move_to(&laptop);
    assert!(!lost.status.success());
    let sent = plan.remote.task_move_in_flight(&task).unwrap().unwrap();
    assert_eq!(sent.to_machine_id, laptop_id);
    // The conversation left mini with that send.
    assert!(plan
        .remote
        .session(&session)
        .unwrap()
        .unwrap()
        .completed_at
        .is_some());

    executable(&remote_lf, &working);
    let delivered = move_to(&laptop);
    assert_success(&delivered);
    let stderr = String::from_utf8_lossy(&delivered.stderr);
    assert!(stderr.contains("its Session moved with it"), "{stderr}");
    // The conversation is open here again.
    assert!(plan
        .local
        .session(&session)
        .unwrap()
        .unwrap()
        .completed_at
        .is_none());
    assert_eq!(
        loopflow_execution::store::ownership::task_execution_route(&plan.local, &task)
            .unwrap()
            .machine_id,
        laptop_id
    );
    // Mini heard it arrived: nothing is in flight there any more.
    assert!(plan.remote.task_move_in_flight(&task).unwrap().is_none());
}

#[test]
fn a_machine_without_the_checkout_shows_no_path_for_it() {
    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    let (task, worktree) = placed_task(&plan, "laptop-only");
    plan.exchange();
    let output = fixture
        .command(&["--machine", "mini", "task", "status", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&output);
    let status = String::from_utf8_lossy(&output.stdout);
    assert!(status.contains("Not checked out on "), "{status}");
    assert!(
        !status.contains(worktree.to_str().unwrap()),
        "mini shows the laptop's path:\n{status}"
    );
    // The laptop still has it.
    let here = fixture
        .command(&["task", "status", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&here);
    let here = String::from_utf8_lossy(&here.stdout);
    assert!(!here.contains("Not checked out on "), "{here}");
}

#[test]
fn the_laptop_says_where_a_moved_task_runs_and_prunes_its_checkout() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let (task, worktree) = placed_task(&plan, "left-task");
    let identifier = plan.local.task(&task).unwrap().unwrap().identifier;
    let laptop = |args: &[&str]| {
        // Prune reads open paths with /usr/sbin/lsof.
        let output = fixture
            .command(args)
            .env(
                "PATH",
                format!(
                    "{}:/usr/bin:/bin:/usr/sbin",
                    fixture.root.path().join("bin").display()
                ),
            )
            .current_dir(&plan.local_path)
            .output()
            .unwrap();
        assert_success(&output);
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    // Before the move, the checkout is the unfinished Task's.
    let kept = laptop(&["wt", "prune", "--dry-run"]);
    assert!(
        kept.contains(&format!("Task {identifier} is unfinished")),
        "{kept}"
    );

    laptop(&["task", "move", task.as_str(), "--machine", "mini"]);

    // Status reads mini's server, where the Task runs.
    let _mini = served_mini(&fixture);
    let status = laptop(&["task", "status", task.as_str()]);
    assert!(
        status.contains(&format!("· {identifier}\nRuns on mini since "))
            && status.contains("; read from its server."),
        "{status}"
    );
    let list = laptop(&["task", "list"]);
    let row = list
        .lines()
        .find(|line| line.trim_start().starts_with(&identifier))
        .unwrap_or_else(|| panic!("{identifier} missing from:\n{list}"));
    assert!(row.contains("Runs on mini since "), "{row}");
    let machines = laptop(&["machine", "list"]);
    assert!(
        machines.contains(&format!("  {identifier} since ")),
        "{machines}"
    );
    let listed = fixture.json(&["machine", "list", "mini", "--json"]);
    assert_eq!(listed[0]["tasks"][0]["id"], task.as_str());
    assert!(
        listed[0]["tasks"][0]["since"].as_i64().unwrap() > 0,
        "{listed}"
    );
    // The branch is pushed and mini checked it out, so prune takes the checkout.
    let pruned = laptop(&["wt", "prune", "--dry-run"]);
    assert!(
        pruned.contains(&format!("Task {identifier} runs on mini")),
        "{pruned}"
    );
    laptop(&["wt", "prune"]);
    assert!(!worktree.exists());
}

#[test]
fn resume_task_on_another_machine_moves_the_task_there() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "resume-task");
    at_explore(&fixture.root.path().join("local/loopflow.db"), &task);
    let session = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a56");

    let resumed = fixture
        .command(&[
            "--machine",
            "mini",
            "resume",
            "--task",
            task.as_str(),
            "--prepare",
            "--json",
        ])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&resumed);
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(resumed["id"], session.as_str());
    assert_eq!(resumed["workspace"]["machine_id"], mini.as_str());

    // The same state `lf task move` reaches: ownership, graph and Session on mini.
    let owner = loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(owner.machine.id, Some(mini.clone()));
    let step: String =
        rusqlite::Connection::open(fixture.root.path().join("remote/store/loopflow.db"))
            .unwrap()
            .query_row(
                "SELECT step FROM primary_runs WHERE task_id=?1",
                [task.as_str()],
                |row| row.get(0),
            )
            .unwrap();
    assert_eq!(step, "explore");
    let moved = plan.remote.session(&session).unwrap().unwrap();
    assert_eq!(moved.task_id.as_ref(), Some(&task));
    assert_eq!(
        loopflow_execution::store::ownership::task_execution_route(&plan.local, &task)
            .unwrap()
            .machine_id,
        mini
    );
}

#[test]
fn task_move_refuses_a_mid_merge_worktree() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let (task, worktree) = placed_task(&plan, "merging-task");
    let head = git(&worktree, &["rev-parse", "HEAD"]);
    fs::write(git_dir(&worktree).join("MERGE_HEAD"), format!("{head}\n")).unwrap();
    let before = loopflow_execution::store::ownership::task_ownership(&plan.local, &task)
        .unwrap()
        .log
        .len();

    let refused = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("mid-merge"), "{stderr}");
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        loopflow_execution::store::ownership::task_ownership(&plan.local, &task)
            .unwrap()
            .log
            .len(),
        before
    );
}

#[test]
fn task_move_hands_nothing_off_when_mini_cannot_receive_it() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let task = plan.local_task();
    let worktree = place(&plan, &task, "stay-task");
    fs::write(worktree.join("notes.txt"), "uncommitted\n").unwrap();
    let before = loopflow_execution::store::ownership::task_ownership(&plan.local, &task)
        .unwrap()
        .log
        .len();
    let unchanged = || {
        assert_eq!(
            git(&worktree, &["status", "--porcelain"]),
            "?? notes.txt",
            "the worktree stays uncommitted"
        );
        assert_eq!(
            loopflow_execution::store::ownership::task_ownership(&plan.local, &task)
                .unwrap()
                .log
                .len(),
            before
        );
        assert!(plan.local.task_owned(&task).unwrap());
    };
    let refused = |expected: &str| {
        let output = fixture
            .command(&["task", "move", task.as_str(), "--machine", "mini"])
            .current_dir(&plan.local_path)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "{stderr}");
    };

    // Mini answers, but its plan has never heard of the Task.
    refused("not found");
    unchanged();

    // Mini does not answer at all.
    executable(
        &fixture.root.path().join("bin/ssh"),
        "#!/bin/sh\nexit 255\n",
    );
    refused("unreachable");
    unchanged();
}

/// The move hands the Task off before it stops anything, so nothing here
/// restarts it meanwhile. When the checkpoint cannot be pushed, it hands the
/// Task back: this Machine owns it again and its conversation stays open.
#[test]
fn task_move_hands_the_task_back_when_its_checkpoint_cannot_be_pushed() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let (task, worktree) = placed_task(&plan, "refused-task");
    let session = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a58");
    fs::write(worktree.join("notes.txt"), "uncommitted\n").unwrap();
    executable(
        &plan._repos[0].bare_path().join("hooks/pre-receive"),
        "#!/bin/sh\necho 'push refused' >&2\nexit 1\n",
    );

    let output = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("push refused"), "{stderr}");

    let local = loopflow_execution::store::machines::local_machine(&plan.local)
        .unwrap()
        .id;
    let ownership =
        loopflow_execution::store::ownership::task_ownership(&plan.local, &task).unwrap();
    assert_eq!(ownership.owner.unwrap().machine.id, Some(local.clone()));
    let kinds: Vec<_> = ownership
        .log
        .iter()
        .rev()
        .take(2)
        .map(|entry| entry.machine_id.clone())
        .collect();
    assert_eq!(
        kinds,
        [
            Some(local),
            Some(
                loopflow_execution::store::machines::local_machine(&plan.remote)
                    .unwrap()
                    .id
            )
        ],
        "the log reads: handed to mini, handed back"
    );
    assert!(plan
        .local
        .session(&session)
        .unwrap()
        .unwrap()
        .completed_at
        .is_none());
    assert!(plan
        .remote
        .task(&task)
        .unwrap()
        .is_none_or(|task| task.worktree.is_none()));
}

/// A laptop whose plan is on mini, its hub, the same person on both
/// Machines, and a Task the laptop created. Mini has no checkout of the
/// repository yet, so the Task waits on the laptop to be sent.
fn hub_plan_task(
    fixture: &Machines,
) -> (
    loopflow_test_support::TestRepo,
    loopflow_execution::durable::TaskId,
    String,
) {
    fs::write(
        fixture.root.path().join("remote/.gitconfig"),
        "[user]\n\temail = test@test.com\n\tname = Jack\n",
    )
    .unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    assert_success(&fixture.run(&["machine", "hub", "mini"]));
    let created = fixture
        .command(&["task", "create", "--title", "Cold move", "--json"])
        .current_dir(repo.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_success(&created);
    let created: Value = serde_json::from_slice(&created.stdout).unwrap();
    let task = loopflow_execution::durable::TaskId::parse(created["task"]["id"].as_str().unwrap())
        .unwrap();
    let identifier = created["task"]["identifier"].as_str().unwrap().to_string();
    (repo, task, identifier)
}

/// The check clones the repository, the laptop sends the Task's plan to mini,
/// its hub, and the move lands. Only planning and origin are shared.
#[test]
fn task_move_to_a_mini_without_the_repository_takes_it_in_from_planning() {
    let fixture = preview_machines();
    let lf = env!("CARGO_BIN_EXE_lf");
    let local_home = fixture.root.path().join("local");
    let remote_home = fixture.root.path().join("remote/store");
    let _laptop = loopflow_test_support::MachineServer::start_with_path(
        lf,
        &local_home,
        &format!(
            "{}:/usr/bin:/bin",
            fixture.root.path().join("bin").display()
        ),
    );
    let _mini = loopflow_test_support::MachineServer::start(lf, &remote_home);
    let _ended = EndRecorded(vec![local_home.clone(), remote_home.clone()]);
    let (repo, task, identifier) = hub_plan_task(&fixture);

    let moved = fixture
        .command(&["task", "move", &identifier, "--machine", "mini"])
        .current_dir(repo.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_success(&moved);
    let stderr = String::from_utf8_lossy(&moved.stderr);
    assert!(
        stderr.contains(&format!("Checked mini: it can take {identifier}")),
        "{stderr}"
    );
    assert!(stderr.contains("Arrived on mini"), "{stderr}");

    let remote = loopflow_execution::store::open_sqlite(&remote_home.join("loopflow.db")).unwrap();
    let arrived = remote.task(&task).unwrap().expect("mini took the Task in");
    assert_eq!(
        loopflow_execution::store::ownership::task_ownership(&remote, &task)
            .unwrap()
            .owner
            .unwrap()
            .machine
            .id,
        Some(
            loopflow_execution::store::machines::local_machine(&remote)
                .unwrap()
                .id
        )
    );
    let checkout = remote
        .repository_path(&arrived.repository_id)
        .unwrap()
        .expect("mini cloned the repository");
    let checkout = Path::new(&checkout).canonicalize().unwrap();
    assert_ne!(checkout, repo.path().canonicalize().unwrap());
    assert_eq!(git(&checkout, &["rev-parse", "HEAD"]), repo.head_sha());
}

/// The laptop's run turned auto on, and it travels with the Task's Graph.
/// Once the Task moved back, mini's recovery must not start it again.
#[test]
fn mini_starts_nothing_for_a_task_that_moved_back() {
    let fixture = preview_machines();
    let lf = env!("CARGO_BIN_EXE_lf");
    let local_home = fixture.root.path().join("local");
    let remote_home = fixture.root.path().join("remote/store");
    let _laptop = loopflow_test_support::MachineServer::start_with_path(
        lf,
        &local_home,
        &format!(
            "{}:/usr/bin:/bin",
            fixture.root.path().join("bin").display()
        ),
    );
    let _mini = loopflow_test_support::MachineServer::start(lf, &remote_home);
    let _ended = EndRecorded(vec![local_home.clone(), remote_home.clone()]);
    let (repo, task, identifier) = hub_plan_task(&fixture);
    fs::create_dir_all(repo.path().join(".lf/graphs")).unwrap();
    fs::write(
        repo.path().join(".lf/graphs/hold.yaml"),
        format!(
            "- cmd: task status {task}\n- cmd: task wait {task} --timeout 120s\n- breakpoint: demo\n"
        ),
    )
    .unwrap();
    git(repo.path(), &["add", ".lf/graphs/hold.yaml"]);
    git(repo.path(), &["commit", "-qm", "hold"]);
    git(repo.path(), &["push", "-q", "origin", "main"]);
    let mut run = fixture
        .command(&["-b", "task", "run", &identifier, "hold"])
        .current_dir(repo.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    assert!(
        wait_step_live(&local_home.join("loopflow.db")),
        "the laptop's step never started"
    );
    let move_to = |machine: &str| {
        let output = fixture
            .command(&["task", "move", &identifier, "--machine", machine])
            .current_dir(repo.path())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("did not continue"), "{stderr}");
    };
    move_to("mini");
    assert!(
        exits_within_ten_seconds(&mut run),
        "the laptop's run outlived the move"
    );
    assert!(
        wait_step_live(&remote_home.join("loopflow.db")),
        "mini's step never started"
    );
    let remote_db = remote_home.join("loopflow.db");
    assert_eq!(
        first_steps_run(&remote_db, &task),
        0,
        "shipping replayed the first step"
    );
    let laptop = gethostname::gethostname().to_string_lossy().into_owned();
    move_to(laptop.split('.').next().unwrap());
    assert!(
        wait_step_live(&local_home.join("loopflow.db")),
        "the laptop did not resume shipping"
    );

    assert_eq!(live_graph(&remote_db, &task), None, "a Graph runs on mini");
    let ships: i64 = rusqlite::Connection::open(&remote_db)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM run_attempts WHERE task_id=?1",
            [task.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        ships, 1,
        "mini should run the Task only once, while it owns the Task"
    );
}

/// A Task move that continues a run starts it for real on mini: each home
/// gets its own server, so no launch installs one.
#[test]
fn task_move_leaves_a_live_graph_running_on_mini() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let lf = env!("CARGO_BIN_EXE_lf");
    let local_home = fixture.root.path().join("local");
    let remote_home = fixture.root.path().join("remote/store");
    let _laptop = loopflow_test_support::MachineServer::start(lf, &local_home);
    let _mini = loopflow_test_support::MachineServer::start(lf, &remote_home);
    // Ends the run on mini (and anything left on the laptop), also when an
    // assertion fails.
    let _ended = EndRecorded(vec![local_home.clone(), remote_home.clone()]);
    let (task, worktree) = placed_task(&plan, "graph-task");
    let mut run = start_hold_run(&fixture, &task, &worktree);
    let remote_db = remote_home.join("loopflow.db");
    // What the step had written so far travels in the checkpoint.
    fs::write(worktree.join("step-edit.txt"), "halfway\n").unwrap();

    let moved = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    let stopped = exits_within_ten_seconds(&mut run);
    assert_success(&moved);
    assert!(stopped, "the Task run outlived its stopped Graph");
    let stderr = String::from_utf8_lossy(&moved.stderr);
    for stage in [
        "Checked mini: it can take",
        "at `",
        "Committed and pushed",
        "Arrived on mini",
        "Running on mini as Run",
    ] {
        assert!(stderr.contains(stage), "{stage:?} missing from:\n{stderr}");
    }
    assert_eq!(
        git(
            plan._repos[0].bare_path(),
            &["show", "graph-task:step-edit.txt"]
        ),
        "halfway"
    );

    // The Graph was running on mini when the move returned.
    assert!(
        live_graph(&remote_db, &task).is_some(),
        "no live Graph on mini when the move returned"
    );
    // Mini's Graph stands at the step the laptop stopped, not the route's start.
    let stopped_at = stderr
        .lines()
        .find_map(|line| line.strip_prefix("Stopped ")?.split_once(" at `"))
        .and_then(|(_, step)| step.strip_suffix('`'))
        .unwrap_or_else(|| panic!("no stopped step in:\n{stderr}"));
    assert_eq!(stopped_at, format!("task wait {task} --timeout 120s"));
    let mini_status = fixture
        .command(&[
            "--machine",
            "mini",
            "task",
            "status",
            task.as_str(),
            "--json",
        ])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&mini_status);
    let mini_status: Value = serde_json::from_slice(&mini_status.stdout).unwrap();
    assert_eq!(
        mini_status["graph_processes"][0]["step"], stopped_at,
        "{mini_status}"
    );
    // Once mini's `task wait` runs, a restarted route would already have
    // recorded its `task status` step.
    assert!(wait_step_live(&remote_db), "mini's step never started");
    assert_eq!(
        first_steps_run(&remote_db, &task),
        0,
        "mini ran the route's first step again"
    );
}

#[test]
fn pause_during_move_arrives_with_the_stopped_build_cursor() {
    use loopflow_execution::process::OsProcess;
    use loopflow_execution::test_support::task_graph::{
        hold_build_jobs, holding_claude, worker_job,
    };

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let lf = env!("CARGO_BIN_EXE_lf");
    let root = fixture.root.path();
    let home = root.join("local");
    let remote = root.join("remote/store");
    let path = format!("{}:/usr/bin:/bin", root.join("bin").display());
    executable(&root.join("bin/claude"), &holding_claude());
    let (task, worktree) = placed_task(&plan, "pause-moving-build");
    let primary = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a56");
    plan.local.choose_task_primary(&task, &primary).unwrap();
    let _laptop = loopflow_test_support::MachineServer::start_with_path(lf, &home, &path);
    let _mini = loopflow_test_support::MachineServer::start(lf, &remote);
    let _ended = EndRecorded(vec![home.clone(), remote]);
    fs::create_dir_all(worktree.join(".lf/graphs")).unwrap();
    fs::write(
        worktree.join(".lf/graphs/build.yaml"),
        "- implement\n- interactive: {name: demo, id: review}\n",
    )
    .unwrap();
    let _writer = hold_build_jobs(&home);
    let command = |args: &[&str]| {
        fixture
            .command(args)
            .current_dir(&worktree)
            .output()
            .unwrap()
    };
    assert_success(&command(&[
        "task",
        "run",
        task.as_str(),
        "build",
        "-a",
        "claude",
    ]));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !home.join("holding").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "worker did not start its build"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let build = worker_job(&home, "build");
    let cursor = plan.local.task_graph_record(&task).unwrap().unwrap();

    // The source has claimed the Task for mini and stopped its Graph, but
    // still owns the checkpoint. Pause before git delivers that checkpoint.
    executable(
        &plan.local_path.join(".git/hooks/pre-push"),
        &format!("#!/bin/sh\ncd '{}' || exit 1\nexec env -i HOME='{home}' LF_HOME='{home}' LF_BIN='{lf}' PATH='{path}' '{lf}' task pause {task} </dev/null\n",
            plan.local_path.display(), home = home.display()),
    );
    assert_success(&command(&[
        "task",
        "move",
        task.as_str(),
        "--machine",
        "mini",
    ]));
    assert!(
        OsProcess::read(build.pid)
            .unwrap()
            .is_none_or(|p| !p.matches_start(build.pid, build.started_at)),
        "build survived the move"
    );
    assert!(plan.local.task_pause(&task).unwrap().is_none());
    assert!(plan.remote.task_pause(&task).unwrap().is_some());
    assert_eq!(
        plan.remote.task_graph_record(&task).unwrap().unwrap(),
        cursor
    );
    assert!(
        plan.remote.task_graphs(&task).unwrap().is_empty(),
        "mini restarted the worker"
    );
    assert!(live_graph(&home.join("loopflow.db"), &task).is_none());
}

/// A move killed after it stopped the Graph, before it pushed: the laptop's
/// claim names mini and the move is leaving, with the step it stopped. Status
/// says so, and the same command carries the move on: the checkpoint is
/// pushed and the Graph continues on mini at the stopped step.
#[test]
fn a_move_killed_while_leaving_shows_in_status_and_the_same_command_carries_it_on() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let lf = env!("CARGO_BIN_EXE_lf");
    let local_home = fixture.root.path().join("local");
    let remote_home = fixture.root.path().join("remote/store");
    let _laptop = loopflow_test_support::MachineServer::start(lf, &local_home);
    let _mini = loopflow_test_support::MachineServer::start(lf, &remote_home);
    let _ended = EndRecorded(vec![local_home.clone(), remote_home.clone()]);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "leaving-task");
    let mut run = start_hold_run(&fixture, &task, &worktree);
    let step = format!("task wait {task} --timeout 120s");
    loopflow_execution::store::ownership::begin_task_move(&plan.local, &task, &mini).unwrap();
    loopflow_test_support::end_recorded_processes(&local_home, Path::new(lf));
    assert!(
        exits_within_ten_seconds(&mut run),
        "the laptop's run outlived its stop"
    );
    plan.local
        .record_move_stopped(&task, &serde_json::json!({"step": step}).to_string())
        .unwrap();
    fs::write(worktree.join("step-edit.txt"), "halfway\n").unwrap();

    let name = plan.local.task(&task).unwrap().unwrap().identifier;
    let retry = format!("lf task move {name} --machine mini");
    let status = fixture
        .command(&["task", "status", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&status);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(status.contains("Moving to mini since"), "{status}");
    assert!(status.contains(": not sent"), "{status}");
    assert!(status.contains(&format!("retry: {retry}")), "{status}");

    let moved = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&moved);
    let stderr = String::from_utf8_lossy(&moved.stderr);
    for stage in [
        "Carrying on".to_string(),
        format!("Arrived on mini (Graph at `{step}`)"),
        "Running on mini as Run".into(),
    ] {
        assert!(stderr.contains(&stage), "{stage:?} missing from:\n{stderr}");
    }
    assert_eq!(
        git(
            plan._repos[0].bare_path(),
            &["show", "leaving-task:step-edit.txt"]
        ),
        "halfway"
    );
    assert_eq!(plan.local.task_move_in_flight(&task).unwrap(), None);
    let owner = loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(owner.machine.id, Some(mini));
    let mini_status = fixture
        .command(&[
            "--machine",
            "mini",
            "task",
            "status",
            task.as_str(),
            "--json",
        ])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&mini_status);
    let mini_status: Value = serde_json::from_slice(&mini_status.stdout).unwrap();
    assert_eq!(
        mini_status["graph_processes"][0]["step"],
        step.as_str(),
        "{mini_status}"
    );
}

#[test]
fn scratch_notes_move_with_a_task_in_both_directions() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    for path in [&plan.local_path, &plan.remote_path] {
        let private = loopflow_execution::config::files::private_path(path).unwrap();
        loopflow_execution::config::files::update(&private, |document| {
            loopflow_execution::config::settings::insert(
                document,
                &["scratch", "backup"],
                true.into(),
            );
            Ok(())
        })
        .unwrap();
    }
    fs::create_dir_all(plan.local_path.join(".lf/scratch")).unwrap();
    fs::write(plan.local_path.join(".lf/scratch/existing.md"), "base").unwrap();
    git(&plan.local_path, &["add", "-f", ".lf/scratch/existing.md"]);
    git(
        &plan.local_path,
        &["commit", "-m", "Track repository files in scratch"],
    );
    git(&plan.local_path, &["push", "origin", "main"]);
    let (task, local) = placed_task(&plan, "move-scratch");
    fs::create_dir_all(local.join(".lf/scratch/nested")).unwrap();
    let files: [(&str, &[u8]); 3] = [
        (".lf/scratch/plan.md", b"# Plan\n"),
        (".lf/scratch/nested/new [notes].md", b"nested\n"),
        (".lf/scratch/shot.png", &[0, 255, 13, 10]),
    ];
    for (name, bytes) in files {
        fs::write(local.join(name), bytes).unwrap();
    }
    fs::write(local.join(".lf/scratch/existing.md"), "tracked edit").unwrap();
    let move_to = |machine: &str| {
        let result = fixture
            .command(&["task", "move", task.as_str(), "--machine", machine])
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&result);
    };

    move_to("mini");
    let remote = plan.remote.task_checkout(&task).unwrap().unwrap().worktree;
    for (name, bytes) in files {
        assert_eq!(fs::read(remote.join(name)).unwrap(), bytes);
    }
    assert_eq!(git(&remote, &["status", "--porcelain"]), "");
    assert_eq!(
        git(&remote, &["check-ignore", ".lf/scratch/plan.md"]),
        ".lf/scratch/plan.md"
    );
    assert_eq!(
        git(&remote, &["ls-files", "--", ".lf/scratch"]),
        ".lf/scratch/existing.md"
    );

    fs::write(remote.join(".lf/scratch/plan.md"), "mini's plan").unwrap();
    fs::write(remote.join(".lf/scratch/ship-review.html"), "<p>Review</p>").unwrap();
    fs::remove_file(remote.join(".lf/scratch/nested/new [notes].md")).unwrap();
    let host = gethostname::gethostname().to_string_lossy().into_owned();
    move_to(host.split('.').next().unwrap());

    assert_eq!(
        fs::read_to_string(local.join(".lf/scratch/plan.md")).unwrap(),
        "mini's plan"
    );
    assert_eq!(
        fs::read_to_string(local.join(".lf/scratch/ship-review.html")).unwrap(),
        "<p>Review</p>"
    );
    assert!(!local.join(".lf/scratch/nested/new [notes].md").exists());
    assert_eq!(
        fs::read_to_string(local.join(".lf/scratch/existing.md")).unwrap(),
        "tracked edit"
    );
    assert_eq!(
        git(&local, &["check-ignore", ".lf/scratch/plan.md"]),
        ".lf/scratch/plan.md"
    );
    assert_eq!(git(&local, &["status", "--porcelain"]), "");
    let branch = git(&local, &["branch", "--show-current"]);
    let reference = format!("refs/lf/scratch/{branch}");
    let origin = plan._repos[0].bare_path();
    assert_eq!(
        git(origin, &["show", &format!("{reference}:plan.md")]),
        "mini's plan"
    );
    assert_eq!(
        git(origin, &["ls-tree", "-r", "--name-only", &reference]),
        "plan.md\nship-review.html\nshot.png"
    );
}

/// Back is the same act: the laptop runs `lf task move X --machine laptop`
/// while mini owns the Task, and mini's Graph continues on the laptop.
#[test]
fn a_moved_task_comes_back_with_the_same_command() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let lf = env!("CARGO_BIN_EXE_lf");
    let local_home = fixture.root.path().join("local");
    let remote_home = fixture.root.path().join("remote/store");
    let _laptop = loopflow_test_support::MachineServer::start(lf, &local_home);
    let _mini = loopflow_test_support::MachineServer::start(lf, &remote_home);
    let _ended = EndRecorded(vec![local_home.clone(), remote_home.clone()]);
    let (task, worktree) = placed_task(&plan, "back-task");
    let mut run = start_hold_run(&fixture, &task, &worktree);
    let move_to = |machine: &str| {
        let output = fixture
            .command(&["task", "move", task.as_str(), "--machine", machine])
            .current_dir(&plan.local_path)
            .output()
            .unwrap();
        assert_success(&output);
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    move_to("mini");
    let stopped = exits_within_ten_seconds(&mut run);
    assert!(stopped, "the laptop's run outlived the move to mini");
    assert!(
        wait_step_live(&remote_home.join("loopflow.db")),
        "mini's step never started"
    );

    let laptop = gethostname::gethostname().to_string_lossy().into_owned();
    let laptop = laptop.split('.').next().unwrap().to_string();
    let stderr = move_to(&laptop);
    let step = format!("task wait {task} --timeout 120s");
    let identifier = plan.local.task(&task).unwrap().unwrap().identifier;
    for stage in [
        format!("Stopped {identifier} at `{step}`"),
        "Committed and pushed".into(),
        format!("Arrived on {laptop} (this Machine) (Graph at `{step}`)"),
        format!("Running on {laptop} (this Machine) as Run"),
    ] {
        assert!(stderr.contains(&stage), "{stage:?} missing from:\n{stderr}");
    }
    // Mini's Graph stopped, and the laptop's runs at the step mini was on.
    assert_eq!(
        live_graph(&remote_home.join("loopflow.db"), &task),
        None,
        "mini's Graph kept running"
    );
    let here = fixture
        .command(&["task", "status", task.as_str(), "--json"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&here);
    let here: Value = serde_json::from_slice(&here.stdout).unwrap();
    assert_eq!(here["graph_processes"][0]["step"], step.as_str(), "{here}");
    assert!(
        wait_step_live(&local_home.join("loopflow.db")),
        "the laptop's step never started again"
    );
    // Mini says where the Task went. Forwarded from the laptop, the request
    // reads the laptop's preferences, which never name the laptop itself.
    let laptop_id = loopflow_execution::store::machines::local_machine(&plan.local)
        .unwrap()
        .id;
    let forwarded = fixture
        .command(&["--machine", "mini", "task", "status", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&forwarded);
    let forwarded = String::from_utf8_lossy(&forwarded.stdout);
    assert!(
        forwarded.contains(&format!("{identifier}  Runs on {laptop_id} since ")),
        "{forwarded}"
    );
    // On mini, with the laptop registered there, it reads by that name.
    executable(
        &fixture.root.path().join("remote/.local/bin/ssh"),
        &format!(
            "#!/bin/sh\nprintf 'lf {}\\n{laptop_id}\\n'\n",
            loopflow::build_info::BUILD_VERSION
        ),
    );
    let on_mini = |args: &[&str]| {
        let output = fixture
            .command(args)
            .env("HOME", fixture.root.path().join("remote"))
            .env("LF_HOME", &remote_home)
            .env(
                "PATH",
                format!(
                    "{}:/usr/bin:/bin",
                    fixture.root.path().join("remote/.local/bin").display()
                ),
            )
            .current_dir(&plan.remote_path)
            .output()
            .unwrap();
        assert_success(&output);
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    on_mini(&["machine", "add", "laptop"]);
    // On mini, status reads the laptop's server, where the Task runs.
    fs::create_dir_all(local_home.join(".local/bin")).unwrap();
    executable(
        &local_home.join(".local/bin/lf"),
        &format!(
            "#!/bin/sh\nexport LF_HOME='{}' LF_BIN='{lf}'\nexec '{lf}' \"$@\"\n",
            local_home.display(),
        ),
    );
    executable(
        &fixture.root.path().join("remote/.local/bin/ssh"),
        &format!(
            "#!/bin/sh\nfor arg in \"$@\"; do remote_command=\"$arg\"; done\ncd '{}' || exit 1\nexec env -i HOME='{}' PATH=/usr/bin:/bin bash -c \"$remote_command\"\n",
            local_home.display(),
            local_home.display()
        ),
    );
    let there = on_mini(&["task", "status", task.as_str()]);
    assert!(
        there.contains(&format!("· {identifier}\nRuns on laptop since "))
            && there.contains("; read from its server."),
        "{there}"
    );
}

/// Run a route on the laptop whose second step, `task wait`, holds until
/// something stops it; returns once that step is live.
fn start_hold_run(
    fixture: &Machines,
    task: &loopflow_execution::durable::TaskId,
    worktree: &Path,
) -> std::process::Child {
    fs::create_dir_all(worktree.join(".lf/graphs")).unwrap();
    fs::write(
        worktree.join(".lf/graphs/hold.yaml"),
        // A first step that finishes, so restarting at the stopped step differs
        // from restarting the route.
        format!(
            "- cmd: task status {task}\n- cmd: task wait {task} --timeout 120s\n- breakpoint: demo\n"
        ),
    )
    .unwrap();
    let mut run = fixture
        .command(&["task", "run", task.as_str(), "hold"])
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if !wait_step_live(&fixture.root.path().join("local/loopflow.db")) {
        let _ = run.kill();
        let output = run.wait_with_output().unwrap();
        panic!(
            "the laptop's step never started: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    run
}

/// Whether `run` exits within ten seconds; kills it if not.
fn exits_within_ten_seconds(run: &mut std::process::Child) -> bool {
    let exited = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        run.try_wait().unwrap().is_some()
    });
    if !exited {
        run.kill().unwrap();
    }
    exited
}

/// The carrier id of `task`'s running Graph in `db`.
fn live_graph(db: &Path, task: &loopflow_execution::durable::TaskId) -> Option<String> {
    use rusqlite::OptionalExtension;
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT lf_process_id FROM primary_runs WHERE task_id=?1 AND run_pid IS NOT NULL",
            [task.as_str()],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
}

fn first_steps_run(db: &Path, task: &loopflow_execution::durable::TaskId) -> i64 {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM run_steps s
             JOIN run_attempts g ON g.lf_process_id=s.graph_lf_process_id
             WHERE g.task_id=?1 AND s.node=0",
            [task.as_str()],
            |row| row.get(0),
        )
        .unwrap()
}

/// Whether the hold Graph's `task wait` step (node 1) recorded in `db` is
/// running within a minute.
fn wait_step_live(db: &Path) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        let waiting: i64 = rusqlite::Connection::open(db)
            .and_then(|sql| {
                sql.query_row(
                    "SELECT count(*) FROM run_steps
                     WHERE node=1 AND pid IS NOT NULL AND ended_at IS NULL",
                    [],
                    |row| row.get(0),
                )
            })
            .unwrap_or(0);
        if waiting > 0 {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    false
}

#[test]
fn resuming_a_task_conversation_on_mini_moves_its_task() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let laptop = loopflow_execution::store::machines::local_machine(&plan.local)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "conversation-task");
    let session = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a56");

    let moved = fixture
        .command(&[
            "--machine",
            "mini",
            "resume",
            &session,
            "--prepare",
            "--json",
        ])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_success(&moved);
    // The conversation took its Task along: both Machines say it runs on mini.
    assert_eq!(
        loopflow_execution::store::ownership::task_execution_route(&plan.local, &task)
            .unwrap()
            .machine_id,
        mini
    );
    assert_eq!(
        loopflow_execution::store::ownership::task_execution_route(&plan.remote, &task)
            .unwrap()
            .machine_id,
        mini
    );
    // Status reads mini's server, where the Task runs.
    let _mini = served_mini(&fixture);
    let status = fixture
        .command(&["task", "status", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&status);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(
        status
            .lines()
            .any(|line| line.starts_with("Runs on mini since ")
                && line.ends_with("; read from its server.")),
        "{status}"
    );
    let arrived = plan.remote.session(&session).unwrap().unwrap();
    assert_eq!(arrived.task_id.as_ref(), Some(&task));
    // The move was sent from the laptop and arrived on mini.
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_none());
    for db in ["local/loopflow.db", "remote/store/loopflow.db"] {
        let moves: Vec<(String, String, String)> =
            rusqlite::Connection::open(fixture.root.path().join(db))
                .unwrap()
                .prepare(
                    "SELECT from_machine_id,to_machine_id,state FROM work_moves WHERE work_id=?1",
                )
                .unwrap()
                .query_map([task.as_str()], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
        assert_eq!(
            moves,
            [(laptop.to_string(), mini.to_string(), "arrived".to_string())],
            "{db}"
        );
    }
    let resumed = fixture
        .command(&["resume", "--task", task.as_str(), "--prepare", "--json"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&resumed);
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(resumed["id"], session.as_str());
    assert_eq!(resumed["workspace"]["machine_id"], mini.as_str());
}

/// Mini is a rental that ends while it holds the Task: the Task comes back to
/// the laptop, and so does resuming its conversation, which never forwards to
/// the Machine it last moved to.
#[test]
fn a_handed_back_tasks_conversation_resumes_here() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let laptop = loopflow_execution::store::machines::local_machine(&plan.local)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "handed-back");
    let session = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a5c");
    let moved = fixture
        .command(&[
            "--machine",
            "mini",
            "resume",
            &session,
            "--prepare",
            "--json",
        ])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_success(&moved);
    assert!(plan.local.session_moved_to(&session).unwrap().is_none());

    let rental = loopflow_execution::rental::RentalId::new();
    rusqlite::Connection::open(fixture.root.path().join("local/loopflow.db"))
        .unwrap()
        .execute(
            "INSERT INTO rentals(id,ondemand,provider,provider_name,by_hand,hardware,
                usd_per_hour,cap_usd,deadline,state,created_at,machine_id)
             VALUES(?1,'code','daytona',?1,0,
                '{\"vcpus\":4,\"memory_gb\":8,\"disk_gb\":10,\"gpu\":null,\"spot\":false}',
                '0.24','1.00',4000000000,'running',1,?2)",
            [rental.as_str(), mini.as_str()],
        )
        .unwrap();
    let (_, returned) = loopflow_execution::store::ownership::set_rental_state(
        &plan.local,
        &rental,
        loopflow_execution::rental::RentalState::Ended,
    )
    .unwrap();
    assert_eq!(returned, std::slice::from_ref(&task));
    assert_eq!(
        loopflow_execution::store::ownership::task_execution_route(&plan.local, &task)
            .unwrap()
            .machine_id,
        laptop
    );

    let resumed = fixture
        .command(&["resume", &session, "--prepare", "--json"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&resumed);
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(resumed["id"], session.as_str());
    assert_eq!(resumed["workspace"]["machine_id"], laptop.as_str());
}

/// A Task with two conversations: resuming the one that is not its primary
/// on mini moves the Task with that one, and mini resumes it.
#[test]
fn resuming_a_tasks_other_conversation_on_mini_carries_that_one() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let (task, worktree) = placed_task(&plan, "two-conversations");
    let first = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a5a");
    let other = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a5b");
    assert_ne!(first, other);

    let resumed = fixture
        .command(&["--machine", "mini", "resume", &other, "--prepare", "--json"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_success(&resumed);
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(resumed["id"], other.as_str());
    assert_eq!(
        loopflow_execution::store::ownership::task_execution_route(&plan.remote, &task)
            .unwrap()
            .machine_id,
        mini
    );
    let there = plan.remote.session(&other).unwrap().unwrap();
    assert!(there.completed_at.is_none());
    assert_eq!(there.task_id.as_ref(), Some(&task));
}

#[test]
fn a_moved_session_clones_its_repository_where_none_is_checked_out() {
    let fixture = preview_machines();
    let repo = loopflow_test_support::TestRepo::new();
    let worktree = repo
        .create_named_worktree("clone-demo")
        .canonicalize()
        .unwrap();
    let local =
        loopflow_execution::store::open_sqlite(&fixture.root.path().join("local/loopflow.db"))
            .unwrap();
    loopflow_execution::repository::location::bind_repository(
        &local,
        repo.path().canonicalize().unwrap().to_str().unwrap(),
        &loopflow_execution::durable::RepositoryId::new(),
    )
    .unwrap();
    let session = claude_conversation(&fixture, &worktree, "0199a213-81c0-7800-8aa1-bbab2a035a57");

    let moved = fixture
        .command(&[
            "--machine",
            "mini",
            "resume",
            &session,
            "--prepare",
            "--json",
        ])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_success(&moved);
    let remote = loopflow_execution::store::open_sqlite(
        &fixture.root.path().join("remote/store/loopflow.db"),
    )
    .unwrap();
    let arrived = remote.session(&session).unwrap().unwrap();
    let src = fixture
        .root
        .path()
        .join("remote/src")
        .canonicalize()
        .unwrap();
    let main = loopflow_execution::git::worktrees::main_repo_root(&arrived.cwd).unwrap();
    assert!(main.starts_with(&src), "{}", main.display());
    let workspace_root = fixture
        .root
        .path()
        .join("remote/store/workspaces")
        .canonicalize()
        .unwrap();
    assert!(arrived.cwd.starts_with(workspace_root));
    assert_eq!(
        git(&arrived.cwd, &["branch", "--show-current"]),
        "clone-demo"
    );
}

/// A child process the fixture stops when it ends.
struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The laptop's server, ready, and its socket.
fn served(fixture: &Machines) -> (Child, String) {
    use std::time::{Duration, Instant};
    let server = Child(
        fixture
            .command(&["server", "run"])
            .env(
                "TS_SOCKET",
                fixture.root.path().join("local/tailscaled.sock"),
            )
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let output = fixture.run(&["server", "status"]);
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        if status["ready"] == true {
            return (server, status["socket"].as_str().unwrap().to_owned());
        }
        assert!(
            Instant::now() < deadline,
            "server did not become ready: {status}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn harness_catalog_discovers_models_on_the_owning_machine_and_refreshes() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::{HarnessCatalog, ModelSwitchCapability};

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let remote = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let bin = fixture.root.path().join("bin");
    executable(
        &bin.join("codex"),
        r#"#!/bin/sh
[ "$1" = app-server ] || exit 1
read -r line
printf '%s\n' '{"id":1,"result":{}}'
read -r line
read -r line
case "$line" in *model/list*) ;; *) exit 1;; esac
printf '%s\n' '{"id":2,"result":{"data":[{"id":"gpt","displayName":"GPT","isDefault":true},{"id":"hidden","displayName":"Hidden","isDefault":false,"hidden":true}],"nextCursor":null}}'
"#,
    );
    executable(
        &bin.join("agy"),
        "#!/bin/sh\nprintf 'Fetching available models...\\nexample\\tExample Model\\n'\n",
    );
    executable(
        &bin.join("opencode"),
        "#!/bin/sh\nprintf '%s\\n' opencode/example opencode/claude-excluded\n",
    );
    let pi = |model: &str| {
        format!("#!/bin/sh\nprintf '%s\\n' 'provider model context' 'openai {model} 1M'\n")
    };
    executable(&bin.join("pi"), &pi("local-model"));
    executable(
        &fixture.root.path().join("remote/.local/bin/pi"),
        &pi("remote-model"),
    );
    executable(
        &fixture.root.path().join("remote/.local/bin/agy"),
        "#!/bin/sh\nexec sleep 30\n",
    );
    executable(
        &fixture.root.path().join("remote/.local/bin/opencode"),
        "#!/bin/sh\nprintf '%s\\n' opencode/remote-example\n",
    );

    let (_server, socket) = served(&fixture);
    let _mini = served_mini(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let mut catalog = |work, machine, refresh| {
        let answer = client
            .query(&Read::HarnessCatalog {
                work,
                machine,
                refresh,
            })
            .unwrap();
        serde_json::from_value::<HarnessCatalog>(answer.result).unwrap()
    };
    let local = catalog(None, None, false);
    assert_eq!(
        local
            .harnesses
            .iter()
            .map(|entry| entry.harness.as_str())
            .collect::<Vec<_>>(),
        ["claude", "codex", "agy", "opencode", "pi"]
    );
    let [claude, codex, agy, opencode, local_pi] = local.harnesses.as_slice() else {
        panic!("expected five harnesses");
    };
    assert_eq!(claude.models[1].id, "sonnet");
    assert_eq!(codex.models.len(), 1);
    assert!(codex.models[0].is_default);
    assert!(agy.installed);
    assert_eq!(agy.models[0].label, "Example Model");
    assert_eq!(opencode.models.len(), 1);
    assert_eq!(opencode.models[0].id, "opencode/example");
    assert_eq!(
        local_pi.model_switch,
        ModelSwitchCapability::LiveModelSwitch
    );
    assert_eq!(local_pi.models[0].id, "openai/local-model");

    executable(&bin.join("pi"), &pi("refreshed-model"));
    assert_eq!(catalog(None, None, false), local);
    let refreshed = catalog(None, None, true);
    assert_eq!(
        refreshed.harnesses[4].models[0].id,
        "openai/refreshed-model"
    );

    let by_machine = catalog(None, Some(remote), false);
    assert_eq!(by_machine.harnesses[4].models[0].id, "openai/remote-model");
    assert!(by_machine.harnesses[2]
        .models_error
        .as_deref()
        .is_some_and(|error| error.contains("deadline exceeded")));
    assert_eq!(
        by_machine.harnesses[3].models[0].id,
        "opencode/remote-example"
    );
    assert_eq!(catalog(Some(task.to_string()), None, false), by_machine);
}

#[test]
fn session_switch_routes_to_the_owning_machine() {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::{Operation, ServerOperation};
    use loopflow_execution::machine::client::Connection;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let id = "session_00000000000040008000000000000000";
    for store in [&plan.local, &plan.remote] {
        store.test_session(id, &loopflow_storage::session_record::new_artifact_key());
    }
    let _mini = served_mini(&fixture);
    let (_laptop, socket) = served(&fixture);
    let mut connection = Connection::open_at(Path::new(&socket)).unwrap();
    let mut phone = PairedPhone::pair(&fixture, &mut connection);
    let result = phone.request(Operation::Server(ServerOperation::SessionSwitch {
        session: id.into(),
        work: Some(task.to_string()),
        machine: None,
        agent: "pi:openai/next".into(),
        confirm_restart: false,
    }));
    assert_eq!(result["outcome"], "updated_for_next_start");
    assert!(plan.local.pending_session_move(id).unwrap().is_none());
    assert_eq!(
        plan.remote.pending_session_move(id).unwrap().as_deref(),
        Some("pi:openai/next"),
    );
    let page = phone.request(Operation::Read(Read::SessionTranscript {
        session: id.into(),
        work: Some(task.to_string()),
        before: None,
        machine: None,
    }));
    assert_eq!(page["session"]["harness"], "pi");
    assert_eq!(page["session"]["model"], "openai/next");
    assert!(page["session"]["model_switch"].is_null());
    assert!(plan.remote.session_attachment(id).unwrap().is_none());
}

#[test]
fn session_image_save_uploads_from_phone_to_the_work_owner() {
    use base64::Engine as _;
    use loopflow::server::wire::{ClientMessage, Operation, ServerOperation, MAX_MESSAGE};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::{ImageBase64, SessionImageSaved};
    use tokio_tungstenite::tungstenite::Message;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let session = loopflow_model::id::LfSessionId::from("session_00000000000040008000000000000000");
    let nested = plan.remote_path.join("subdirectory");
    fs::create_dir(&nested).unwrap();
    for (store, cwd) in [(&plan.local, &plan.local_path), (&plan.remote, &nested)] {
        store.test_session(
            &session,
            &loopflow_storage::session_record::new_artifact_key(),
        );
        rusqlite::Connection::open(store.path().unwrap())
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET cwd=?1, task_id=?2 WHERE id=?3",
                [cwd.to_str().unwrap(), task.as_str(), session.as_str()],
            )
            .unwrap();
    }
    let _mini = served_mini(&fixture);
    let (_laptop, socket) = served(&fixture);
    let mut connection = Connection::open_at(Path::new(&socket)).unwrap();
    let mut phone = PairedPhone::pair(&fixture, &mut connection);
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(MAX_MESSAGE, 42);
    let content_base64 = ImageBase64(base64::engine::general_purpose::STANDARD.encode(&bytes));
    let operation = |machine| ServerOperation::SessionImageSave {
        session: session.clone(),
        work: Some(task.to_string()),
        machine,
        name: "Phone screenshot".into(),
        content_base64: content_base64.clone(),
    };
    let request = serde_json::to_string(&ClientMessage::Request {
        id: "image".into(),
        operation: Operation::Server(operation(None)),
        sender: None,
        select: None,
        request_id: None,
    })
    .unwrap();
    assert!(request.len() > MAX_MESSAGE);
    let issued = phone.request(Operation::Server(ServerOperation::RequestUpload {
        bytes: request.len(),
    }));
    let mut upload = tailscale::connect(phone.port, &phone.pem, "/v1/ticket").unwrap();
    PairedPhone::send(
        &mut upload,
        ClientMessage::Attach {
            ticket: issued["ticket"].as_str().unwrap().into(),
        },
    );
    assert_eq!(tailscale::text(&mut upload)["type"], "admitted");
    upload.send(Message::text(request)).unwrap();
    let reply = tailscale::text(&mut phone.control);
    assert_eq!(reply["type"], "response", "{reply}");
    assert_eq!(reply["id"], "image");
    let saved: SessionImageSaved = serde_json::from_value(reply["result"].clone()).unwrap();
    assert!(saved
        .path
        .starts_with(".lf/scratch/attachments/Phone-screenshot-"));
    assert!(saved.path.ends_with(".png"));
    assert_eq!(saved.byte_count, bytes.len());
    assert_eq!(fs::read(plan.remote_path.join(&saved.path)).unwrap(), bytes);
    assert!(!plan.local_path.join(".lf/scratch/attachments").exists());
    assert!(git(&plan.remote_path, &["status", "--porcelain"]).is_empty());

    // An explicit request to the previous owner must still refuse to write there.
    let laptop = loopflow_execution::store::machines::local_machine(&plan.local).unwrap();
    let error = connection.request(operation(Some(laptop.id))).unwrap_err();
    assert_eq!(
        loopflow_execution::engine::Error::refused(
            &error,
            loopflow_execution::engine::ErrorCode::Unavailable,
        )
        .code,
        loopflow_execution::engine::ErrorCode::Conflict
    );
    assert!(!plan.local_path.join(".lf/scratch/attachments").exists());
}

#[test]
fn session_image_save_requires_an_existing_checkout_and_open_session() {
    use loopflow::server::wire::ServerOperation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::ImageBase64;

    let fixture = Machines::new();
    let home = fixture.root.path().join("local");
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let session = loopflow_model::id::LfSessionId::from("session_00000000000040008000000000000000");
    let (_server, socket) = served(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let save = || ServerOperation::SessionImageSave {
        session: session.clone(),
        work: None,
        machine: None,
        name: "paste".into(),
        content_base64: ImageBase64("/9j/".into()),
    };
    let refusal = |client: &mut Connection, code| {
        let error = client.request(save()).unwrap_err();
        Error::refused(&error, ErrorCode::Unavailable).code == code
    };
    assert!(refusal(&mut client, ErrorCode::NotFound));
    store.test_session(
        &session,
        &loopflow_storage::session_record::new_artifact_key(),
    );
    assert!(refusal(&mut client, ErrorCode::NotFound));
    let db = rusqlite::Connection::open(store.path().unwrap()).unwrap();
    db.execute(
        "UPDATE agent_sessions SET cwd=?1 WHERE id=?2",
        [repo.path().to_str().unwrap(), session.as_str()],
    )
    .unwrap();
    let saved = client.request(save()).unwrap().result;
    let path = saved["path"].as_str().unwrap();
    assert_eq!(fs::read(repo.path().join(path)).unwrap(), b"\xff\xd8\xff");
    db.execute(
        "UPDATE agent_sessions SET completed_at=2 WHERE id=?1",
        [session.as_str()],
    )
    .unwrap();
    assert!(refusal(&mut client, ErrorCode::Conflict));
    assert_eq!(
        fs::read_dir(repo.path().join(".lf/scratch/attachments"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn session_switch_is_superseded_by_an_explicit_agent_on_open() {
    use loopflow::server::wire::ServerOperation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use std::time::{Duration, Instant};

    let fixture = Machines::new();
    let home = fixture.root.path().join("local");
    support::install_native_codex(&fixture.root.path().join("bin"));
    let repo = loopflow_test_support::TestRepo::new();
    let id = claude_conversation(
        &fixture,
        repo.path(),
        "0199a213-81c0-7800-8aa1-bbab2a035a62",
    );
    let (_server, socket) = served(&fixture);
    let _ended = EndRecorded(vec![home.clone()]);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();

    let missing_confirmation = serde_json::json!({
        "kind": "session.switch", "session": id, "work": null, "machine": null,
        "agent": "claude:sonnet",
    });
    let error = client
        .request(missing_confirmation)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(error.code, ErrorCode::Invalid);
    assert!(error.message.contains("confirm_restart"), "{error}");
    assert!(store.pending_session_move(&id).unwrap().is_none());

    assert_success(&fixture.run(&["-a", "claude:sonnet", "session", "switch", &id, "--json"]));
    assert_eq!(
        store.pending_session_move(&id).unwrap().as_deref(),
        Some("claude:sonnet")
    );
    client
        .request(ServerOperation::SessionOpen {
            session: id.as_str().into(),
            request: "override-queued-switch".into(),
            rows: 24,
            cols: 80,
            work: None,
            machine: None,
            settings: Some("agent: codex".into()),
            placement: None,
        })
        .unwrap();
    assert!(store.pending_session_move(&id).unwrap().is_none());

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let turns = fs::read_to_string(home.join("native-turns.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        if turns.is_some_and(|turns| turns[0]["status"] == "completed") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Codex did not finish its first turn"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let session = store.session(&id).unwrap().unwrap();
    assert_eq!(session.provider.as_deref(), Some("codex"));
    assert!(store.pending_session_move(&id).unwrap().is_none());
}

/// Exercise the switch request and its CLI spelling against an actual held
/// process. The fake harness records exactly what it was asked to resume.
#[test]
fn session_switch_preserves_the_native_thread_and_replaces_the_held_child() {
    use loopflow::server::wire::{ServerOperation, SessionStarted};
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::{SessionSwitchOutcome, SessionSwitchResult};
    use std::time::{Duration, Instant};

    let fixture = Machines::new();
    let home = fixture.root.path().join("local");
    let bin = fixture.root.path().join("bin");
    let repo = loopflow_test_support::TestRepo::new();
    let thread = "0199a213-81c0-7800-8aa1-bbab2a035a61";
    let id = claude_conversation(&fixture, repo.path(), thread);
    let transcript = home
        .join(".claude/projects")
        .join(claude_project(repo.path()))
        .join(format!("{thread}.jsonl"));
    let prompt = serde_json::json!({
        "type": "user", "userType": "external", "uuid": "u1",
        "timestamp": "2026-11-10T16:00:00Z", "sessionId": thread, "cwd": repo.path(),
        "message": {"role": "user", "content": "keep going"},
    });
    let reply = serde_json::json!({
        "type": "assistant", "uuid": "a1", "timestamp": "2026-11-10T16:00:02Z",
        "message": {"id": "m1", "role": "assistant", "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "Ready."}]},
    });
    fs::write(transcript, format!("{prompt}\n{reply}\n")).unwrap();
    fs::write(
        home.join(".claude.json"),
        r#"{"projects":{"/":{"hasTrustDialogAccepted":true}}}"#,
    )
    .unwrap();
    executable(
        &bin.join("claude"),
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
printf '%s %s\n' "$$" "$*" >> "$HOME/launches"
read -r answer < /dev/tty
"#,
    );
    executable(
        &bin.join("pi"),
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '1.6.0'; exit; fi
read -r answer < /dev/tty
"#,
    );
    let (_server, socket) = served(&fixture);
    let _ended = EndRecorded(vec![home.clone()]);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    let capture = store.session(&id).unwrap().unwrap().artifact_key;
    let switch = |agent: &str, confirm_restart| ServerOperation::SessionSwitch {
        session: id.as_str().into(),
        work: None,
        machine: None,
        agent: agent.into(),
        confirm_restart,
    };
    let receipt = fixture.run(&["-a", "claude:sonnet", "session", "switch", &id, "--json"]);
    assert_success(&receipt);
    let report: Value = serde_json::from_slice(&receipt.stdout).unwrap();
    assert!(
        report["moved"][0]["how"]
            .as_str()
            .is_some_and(|text| text.contains("at its next open")),
        "{report}"
    );
    assert!(store.session_attachment(&id).unwrap().is_none());
    assert_eq!(
        store.pending_session_move(&id).unwrap().as_deref(),
        Some("claude:sonnet"),
    );

    let opened: SessionStarted = serde_json::from_value(
        client
            .request(ServerOperation::SessionOpen {
                session: id.as_str().into(),
                request: "switch-fixture".into(),
                rows: 24,
                cols: 80,
                work: None,
                machine: None,
                settings: None,
                placement: None,
            })
            .unwrap()
            .result,
    )
    .unwrap();
    let original = store.session_attachment(&id).unwrap().unwrap();
    let adapter = store.reserve_steer_adapter(&id, &original).unwrap();
    store
        .with_provider_context(
            &adapter,
            thread,
            loopflow_storage::steer::NativeBoundary::Select { source: "resume" },
            || Ok(()),
        )
        .unwrap();
    store
        .record_native_turn(&adapter, thread, false, Some(1))
        .unwrap();
    let refused = client
        .request(switch("claude:opus", false))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert_eq!(refused.data.unwrap()["reason"], "restart_required");
    assert!(store.pending_session_move(&id).unwrap().is_none());
    let deferred: SessionSwitchResult =
        serde_json::from_value(client.request(switch("claude:opus", true)).unwrap().result)
            .unwrap();
    assert_eq!(deferred.outcome, SessionSwitchOutcome::AfterTurn);
    assert_eq!(
        store.session_attachment(&id).unwrap(),
        Some(original.clone())
    );

    use loopflow_execution::context_block::ContextDelivery;
    use loopflow_execution::machine::wire::{BoundaryMoment, SessionBoundary};
    let delivery = home.join("switch-stop.json");
    ContextDelivery {
        identity: None,
        repository: None,
        repo: repo.path().to_owned(),
        wave: None,
        skill_file: None,
        submitted_docs: None,
        references: Vec::new(),
        home: home.clone(),
    }
    .save(&delivery)
    .unwrap();
    client
        .request(ServerOperation::SessionBoundary(SessionBoundary {
            moment: BoundaryMoment::Stop,
            adapter: Some(adapter),
            callback: serde_json::json!({"hook_event_name":"Stop", "session_id":thread,
                "background_tasks":[], "session_crons":[]}),
            delivery,
            gap: None,
            printed: Vec::new(),
            inbox: None,
        }))
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(15);
    let launches = loop {
        let launches = fs::read_to_string(home.join("launches")).unwrap_or_default();
        if launches.lines().count() == 2 && store.pending_session_move(&id).unwrap().is_none() {
            break launches;
        }
        assert!(
            Instant::now() < deadline,
            "pending switch did not launch: {launches}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut launches = launches.lines();
    let first = launches.next().unwrap();
    let second = launches.next().unwrap();
    assert!(first.contains("--model sonnet"), "{first}");
    assert!(second.contains("--model opus"), "{second}");
    assert!(first.contains(&format!("--resume {thread}")), "{first}");
    assert!(second.contains(&format!("--resume {thread}")), "{second}");
    assert_ne!(
        first.split_whitespace().next(),
        second.split_whitespace().next()
    );
    assert_eq!(store.session(&id).unwrap().unwrap().artifact_key, capture);
    assert_eq!(store.session_thread(&id).unwrap().unwrap().as_str(), thread);
    assert_eq!(
        store.session_terminal(&id).unwrap(),
        Some(opened.terminal_id.clone())
    );

    let replacement = store.session_attachment(&id).unwrap().unwrap();
    let adapter = store.reserve_steer_adapter(&id, &replacement).unwrap();
    store
        .record_native_turn(&adapter, thread, true, Some(0))
        .unwrap();
    let cross: SessionSwitchResult = serde_json::from_value(
        client
            .request(switch("pi:openai/gpt-5", true))
            .unwrap()
            .result,
    )
    .unwrap();
    assert_eq!(cross.outcome, SessionSwitchOutcome::Restarted);
    let current = store.session(&id).unwrap().unwrap();
    assert_ne!(current.artifact_key, capture);
    assert_eq!(current.provider.as_deref(), Some("pi"));
    assert_eq!(current.model.as_deref(), Some("openai/gpt-5"));
    assert!(store.pending_session_move(&id).unwrap().is_none());
    assert_eq!(
        store
            .input_provider_session(capture.as_deref().unwrap())
            .unwrap()
            .unwrap()
            .agent_session
            .as_str(),
        thread,
    );
    assert!(current
        .request
        .as_deref()
        .is_some_and(|seed| seed.contains("keep going")));
}

/// Open a held terminal through a ticket the laptop's server issued: its
/// `bridged` answer, then the viewer protocol until the terminal shows `expected`.
fn bridged_terminal(socket: &Path, ticket: &str, expected: &str) {
    use std::io::Read as _;
    let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    stream
        .write_all(format!("{}\n", serde_json::json!({"type":"attach","ticket":ticket})).as_bytes())
        .unwrap();
    let mut answer = Vec::new();
    let mut byte = [0];
    while {
        stream.read_exact(&mut byte).unwrap();
        byte[0] != b'\n'
    } {
        answer.push(byte[0]);
    }
    let answer: Value = serde_json::from_slice(&answer).unwrap();
    assert_eq!(answer["type"], "bridged", "{answer}");
    stream.write_all(&viewer_attach()).unwrap();
    terminal_shows(expected, |buffer| stream.read_exact(buffer));
}

fn viewer_attach() -> Vec<u8> {
    use loopflow_execution::transport::wire::{frame, Tag};
    let request = serde_json::json!({"kind":"attach","rows":24,"cols":400,"id":1});
    frame(Tag::Request, &serde_json::to_vec(&request).unwrap())
}

fn terminal_shows(expected: &str, mut read_exact: impl FnMut(&mut [u8]) -> std::io::Result<()>) {
    use loopflow_execution::transport::wire::Tag;
    let mut shown = String::new();
    while !shown.contains(expected) {
        let mut header = [0; 5];
        read_exact(&mut header)
            .unwrap_or_else(|error| panic!("waiting for {expected}: {error}; saw {shown}"));
        let mut payload = vec![0; u32::from_be_bytes(header[1..].try_into().unwrap()) as usize];
        read_exact(&mut payload).unwrap();
        if header[0] == Tag::Snapshot as u8 || header[0] == Tag::Out as u8 {
            shown.push_str(&String::from_utf8_lossy(&payload));
        }
        assert_ne!(
            header[0],
            Tag::Close as u8,
            "closed before {expected}: {shown}"
        );
    }
}

struct PairedPhone {
    _daemon: tailscale::Daemon,
    pem: String,
    port: u16,
    control: tailscale::PhoneSocket,
}

impl PairedPhone {
    fn pair(
        fixture: &Machines,
        client: &mut loopflow_execution::machine::client::Connection,
    ) -> Self {
        use loopflow::server::wire::{Hello, ServerOperation, MIN_REVISION, REVISION};
        let cert = rcgen::generate_simple_self_signed(vec!["fixture.tail.ts.net".into()]).unwrap();
        let pem = cert.cert.pem();
        let daemon = tailscale::Daemon::start(
            &fixture.root.path().join("local"),
            &tailscale::status(1),
            format!("{}{pem}", cert.signing_key.serialize_pem()),
        );
        let answer = client
            .request(ServerOperation::MobileConfigure {
                configuration: Some(tailscale::approval(0)),
            })
            .unwrap()
            .result;
        let port = reqwest::Url::parse(answer["configuration"]["endpoint"].as_str().unwrap())
            .unwrap()
            .port()
            .unwrap();
        let mut control = tailscale::connect(port, &pem, "/v1/machine").unwrap();
        Self::send(
            &mut control,
            loopflow::server::wire::ClientMessage::Hello(Hello {
                revision: REVISION,
                min_revision: MIN_REVISION,
                client: loopflow_execution::machine::client::identity("mobile", "phone"),
            }),
        );
        assert_eq!(tailscale::text(&mut control)["type"], "welcome");
        Self {
            _daemon: daemon,
            pem,
            port,
            control,
        }
    }

    fn send(socket: &mut tailscale::PhoneSocket, request: loopflow::server::wire::ClientMessage) {
        use tokio_tungstenite::tungstenite::Message;
        socket
            .send(Message::text(serde_json::to_string(&request).unwrap()))
            .unwrap();
    }

    fn request_frame(
        &mut self,
        operation: loopflow::server::wire::Operation,
        request_id: Option<&str>,
    ) -> Value {
        Self::send(
            &mut self.control,
            loopflow::server::wire::ClientMessage::Request {
                id: "phone".into(),
                operation,
                sender: None,
                select: None,
                request_id: request_id.map(str::to_owned),
            },
        );
        tailscale::text(&mut self.control)
    }

    fn request(&mut self, operation: loopflow::server::wire::Operation) -> Value {
        let mut answer = self.request_frame(operation, None);
        assert_eq!(answer["type"], "response", "{answer}");
        answer["result"].take()
    }

    fn attach(
        &mut self,
        operation: loopflow::server::wire::ServerOperation,
        terminal: &Value,
    ) -> tailscale::PhoneSocket {
        use tokio_tungstenite::tungstenite::Message;
        let issued = self.request(loopflow::server::wire::Operation::Server(operation));
        assert_eq!(&issued["terminal_id"], terminal);
        let mut socket = tailscale::connect(self.port, &self.pem, "/v1/ticket").unwrap();
        Self::send(
            &mut socket,
            loopflow::server::wire::ClientMessage::Attach {
                ticket: issued["ticket"].as_str().unwrap().into(),
            },
        );
        let bridge = tailscale::text(&mut socket);
        assert_eq!(bridge["type"], "bridged", "{bridge}");
        assert_eq!(&bridge["terminal_id"], terminal);
        socket.send(Message::binary(viewer_attach())).unwrap();
        socket
    }
}

fn phone_terminal_shows(mut socket: tailscale::PhoneSocket, expected: &str) {
    use tokio_tungstenite::tungstenite::Message;
    // A WebSocket message can hold any part of a viewer frame.
    let mut bytes = std::iter::from_fn(|| match socket.read().unwrap() {
        Message::Binary(chunk) => Some(chunk),
        other => panic!("expected terminal bytes: {other:?}"),
    })
    .flatten();
    terminal_shows(expected, |buffer| {
        for byte in buffer {
            *byte = bytes.next().unwrap();
        }
        Ok(())
    });
}

fn available_reading(
    watches: &mut loopflow_execution::machine::client::Connection,
    id: &str,
) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let frame = watches
            .reading(id)
            .unwrap()
            .expect("subscription stays open");
        let Some(reason) = frame["unavailable"].as_str() else {
            break frame;
        };
        assert!(
            reason.contains("mini") && std::time::Instant::now() < deadline,
            "{frame}"
        );
    }
}

/// The local host runs the pane command and keeps its stdin open. Only the
/// peer has the provider threads whose output and input we see in those tabs.
#[test]
fn open_remote_workspace() {
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let local = fixture.root.path().join("local");
    let remote = fixture.root.path().join("remote");
    let peer = rusqlite::Connection::open(remote.join("store/loopflow.db")).unwrap();
    let laptop = rusqlite::Connection::open(local.join("loopflow.db")).unwrap();
    let stale = local.join("former checkout");
    fs::create_dir(&stale).unwrap();
    for (db, path) in [(&peer, &plan.remote_path), (&laptop, &stale)] {
        db.execute(
            "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,?2,(SELECT repository_id FROM tasks WHERE id=?1))",
            [task.as_str(), path.to_str().unwrap()],
        )
        .unwrap();
    }
    let _peer = served_mini(&fixture);
    let (_server, _) = served(&fixture);
    let _ended = EndRecorded(vec![local.clone(), remote.join("store")]);

    let threads = [
        "0199a213-81c0-7800-8aa1-bbab2a035a61",
        "0199a213-81c0-7800-8aa1-bbab2a035a62",
        "0199a213-81c0-7800-8aa1-bbab2a035a63",
    ];
    let unrelated = loopflow_test_support::TestRepo::new();
    let sessions = threads.map(|thread| {
        let cwd = if thread == threads[2] {
            unrelated.path()
        } else {
            &plan.remote_path
        };
        import_claude_conversation(&remote, cwd, thread, mini_command(&fixture, &[]))
    });
    for session in &sessions[..2] {
        peer.execute(
            "UPDATE agent_sessions SET task_id=?1,wave_id=?2 WHERE id=?3",
            rusqlite::params![
                task.as_str(),
                plan.remote.task(&task).unwrap().unwrap().wave_id,
                session
            ],
        )
        .unwrap();
    }
    fs::write(
        remote.join(".claude.json"),
        r#"{"projects":{"/":{"hasTrustDialogAccepted":true}}}"#,
    )
    .unwrap();
    executable(
        &remote.join(".local/bin/claude"),
        r#"#!/bin/bash
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
while [ "$#" -ge 2 ]; do
  if [ "$1" = --resume ]; then
    printf 'mini %s\n' "$2"
    if read -r -t 60 answer < /dev/tty; then printf 'mini %s received %s\n' "$2" "$answer"; fi
    exit
  fi
  shift
done
printf 'mini fresh\n'
if read -r -t 60 answer < /dev/tty; then printf 'mini fresh received %s\n' "$answer"; fi
"#,
    );
    // Start before marking it primary so the recovery watcher sees a running
    // conversation. The other Sessions have only saved history.
    let peer_socket = server_socket(&remote.join("store"), "machine");
    let mut client =
        loopflow_execution::machine::client::Connection::open_at(&peer_socket).unwrap();
    let primary: loopflow_model::id::LfSessionId = sessions[0].as_str().into();
    let started = client
        .request(loopflow::server::wire::ServerOperation::SessionOpen {
            session: primary.clone(),
            work: None,
            machine: None,
            settings: None,
            request: "existing-primary".into(),
            rows: 24,
            cols: 80,
            placement: None,
        })
        .unwrap();
    let started: loopflow::server::wire::SessionStarted =
        serde_json::from_value(started.result).unwrap();
    let attached = client
        .session_ticket(&primary, Some(started.terminal_id), None, None)
        .unwrap();
    bridged_terminal(
        &peer_socket,
        &attached.ticket,
        &format!("mini {}", threads[0]),
    );
    peer.execute(
        "INSERT INTO task_primary_sessions(task_id,session_id) VALUES(?1,?2)",
        [task.as_str(), &sessions[0]],
    )
    .unwrap();
    executable(
        &fixture.root.path().join("bin/tmux"),
        r#"#!/bin/sh
[ "$1" = new-window ] || exit 1
while [ "$1" != -c ]; do shift; done
cd "$2" || exit 1
(pwd -P; /bin/sh -c "$3"; touch "$HOME/tab-closed") < "$HOME/tab-input" > "$HOME/tab-output" 2>&1 &
echo %local-tab
"#,
    );
    let fifo = local.join("tab-input");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let mut input = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(fifo)
        .unwrap();
    // A Task with no conversation yet starts one on mini with the caller's agent.
    let (fresh_plan, fresh) = task_on_mini(&fixture);
    peer.execute(
        "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,?2,(SELECT repository_id FROM tasks WHERE id=?1))",
        [fresh.as_str(), fresh_plan.remote_path.to_str().unwrap()],
    )
    .unwrap();
    for (index, mut args) in [
        vec!["open", "--task", task.as_str()],
        vec!["open", "--task", task.as_str(), "--session", &sessions[1]],
        vec!["open", "--machine", "mini", "--session", &sessions[2]],
        vec!["--machine", "mini", "open", "--session", &sessions[2]],
        vec!["-a", "claude", "open", "--task", fresh.as_str()],
    ]
    .into_iter()
    .enumerate()
    {
        args.extend(["--host", "tmux", "--tab", "--json"]);
        let cwd = match index {
            0 | 1 => &plan.local_path,
            4 => &fresh_plan.local_path,
            _ => &local,
        };
        let opened = fixture.command(&args).current_dir(cwd).output().unwrap();
        let tab = || fs::read_to_string(local.join("tab-output")).unwrap_or_default();
        assert!(
            opened.status.success(),
            "{args:?}: {opened:?}, tab: {}",
            tab()
        );
        let report: Value = serde_json::from_slice(&opened.stdout).unwrap();
        let receipt = &report["receipts"][0];
        assert_eq!(receipt["status"], "usable", "{receipt}");
        assert_eq!(receipt["destination"], "%local-tab");
        let expected_retry = if index == 4 {
            serde_json::json!(["lf", "open", "--task", fresh.as_str()])
        } else if index < 2 {
            let mut retry = vec!["lf", "open", "--task", task.as_str()];
            if index == 1 {
                retry.extend(["--session", &sessions[1]]);
            }
            serde_json::json!(retry)
        } else {
            let mini = loopflow_execution::store::machines::local_machine(&plan.remote).unwrap();
            serde_json::json!(["lf", "open", "--machine", mini.id, "--session", sessions[2]])
        };
        assert_eq!(receipt["fallback_argv"], expected_retry);
        writeln!(input, "tab-{index}").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !local.join("tab-closed").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "tab did not close: {}",
                tab()
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let text = tab();
        assert_eq!(text.lines().next(), cwd.canonicalize().unwrap().to_str());
        let answer = match index {
            4 => "mini fresh".to_owned(),
            _ => format!("mini {}", threads[index.min(2)]),
        };
        assert!(
            text.contains(&format!("{answer} received tab-{index}")),
            "{text}"
        );
        // Leaving names the command that returns from this Machine.
        let retry: Vec<String> = serde_json::from_value(expected_retry).unwrap();
        assert!(text.contains(&retry.join(" ")), "{text}");
        assert!(!text.contains("lf resume"), "{text}");
        fs::remove_file(local.join("tab-closed")).unwrap();
    }

    // A Desktop pane on mini's terminal reads its readiness from the bridged
    // viewer, as it does from a local one; without it the pane takes no input.
    let short = tempfile::tempdir_in("/tmp").unwrap();
    let status = short.path().join("status.sock");
    let listener = std::os::unix::net::UnixListener::bind(&status).unwrap();
    let (ready, readings) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        let (stream, _) = listener.accept().unwrap();
        for line in std::io::BufReader::new(stream).lines() {
            let reading: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let usable = reading["state"] == "connected" && reading["native_ready"] == true;
            if usable && ready.send(reading).is_err() {
                return;
            }
        }
    });
    let mut pane = fixture
        .command(&["open", "--task", task.as_str(), "--here"])
        .current_dir(&plan.local_path)
        .env("LF_SERVER_STATUS", &status)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let reading = readings.recv_timeout(std::time::Duration::from_secs(30));
    pane.kill().unwrap();
    pane.wait().unwrap();
    reading.expect("the bridged viewer reports a connected, ready terminal");
}

#[test]
fn session_continuity_reads_and_mutations_follow_the_task_to_its_machine() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow::server::wire::ServerOperation;
    use loopflow_execution::engine::steer::SteerReceipt;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::{ContinuitySeat, DraftText, TranscriptItemKey};
    use loopflow_model::id::LfSessionId;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let mini_id = plan.remote.saved_local_machine().unwrap().id;
    let session = LfSessionId::from("session_00000000000040008000000000000000");
    plan.remote.test_session(
        session.as_str(),
        &loopflow_storage::session_record::new_artifact_key(),
    );
    rusqlite::Connection::open(plan.remote.path().unwrap())
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET task_id=?1, interactive=0 WHERE id=?2",
            [task.as_str(), session.as_str()],
        )
        .unwrap();
    assert!(plan.local.session(session.as_str()).unwrap().is_none());
    let flags = fixture.root.path().join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let mini_server = served_mini(&fixture);
    let (_laptop, socket) = served(&fixture);
    let mut laptop = Connection::open_at(Path::new(&socket)).unwrap();
    let mini_socket =
        loopflow_execution::machine::socket_path_at(&fixture.root.path().join("remote/store"))
            .unwrap();
    let mut mini = Connection::open_at(&mini_socket).unwrap();
    for connection in [&laptop, &mini] {
        connection
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
    }
    let query = |task| Read::SessionContinuity {
        session: session.clone(),
        work: task,
        machine: None,
    };
    let routed = || query(Some(task.to_string()));
    let local = mini.subscribe(query(None), None).unwrap();
    let followed = laptop.subscribe(routed(), None).unwrap();
    let pinned_query = Read::SessionContinuity {
        session: session.clone(),
        work: None,
        machine: Some(mini_id.clone()),
    };
    let pinned = laptop.subscribe(&pinned_query, None).unwrap();
    let reading =
        |client: &mut Connection, id: &str| client.reading(id).unwrap().unwrap()["body"].clone();
    let initial = reading(&mut mini, &local);
    assert_eq!(reading(&mut laptop, &followed), initial);
    assert_eq!(reading(&mut laptop, &pinned), initial);
    assert_eq!(laptop.query(&pinned_query).unwrap().result, initial);
    let detail = Read::SessionGet {
        session: session.clone(),
        machine: Some(mini_id.clone()),
    };
    let found = laptop.query(&detail).unwrap().result;
    assert_eq!(found["status"]["id"], session.as_str());
    let details = laptop.subscribe(&detail, None).unwrap();
    assert_eq!(reading(&mut laptop, &details), found);
    rusqlite::Connection::open(plan.remote.path().unwrap())
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET title='Renamed on the holder' WHERE id=?1",
            [session.as_str()],
        )
        .unwrap();
    assert_eq!(
        reading(&mut laptop, &details)["status"]["title"],
        "Renamed on the holder"
    );
    let missing = laptop
        .subscribe(
            Read::SessionGet {
                session: session.clone(),
                machine: None,
            },
            Some(vec!["status".to_string()]),
        )
        .unwrap();
    let absent = laptop.reading(&missing).unwrap().unwrap();
    assert!(absent["body"].is_null() && absent["unavailable"].is_null());
    assert!(laptop.reading(&missing).unwrap().is_none());
    assert_eq!(
        laptop
            .query(query(None))
            .unwrap_err()
            .downcast::<Error>()
            .unwrap()
            .code,
        ErrorCode::NotFound
    );

    let mac = ContinuitySeat {
        id: "mac".into(),
        device: "Mac".into(),
    };
    let saved = laptop
        .request(ServerOperation::SessionDraftSet {
            session: session.clone(),
            work: None,
            seat: mac.clone(),
            text: DraftText("Keep this on the owning Machine".into()),
            machine: Some(mini_id.clone()),
        })
        .unwrap()
        .result;
    assert_eq!(reading(&mut mini, &local), saved);
    assert_eq!(reading(&mut laptop, &followed), saved);
    assert_eq!(reading(&mut laptop, &pinned), saved);
    assert_eq!(laptop.query(routed()).unwrap().result, saved);

    let handoff = laptop
        .request(ServerOperation::SessionReadingHandoff {
            session: session.clone(),
            work: Some(task.to_string()),
            seat: mac,
            last_read_key: TranscriptItemKey {
                source_gen: "remote".into(),
                record_locator: "line:1".into(),
                part_ordinal: 0,
            },
            machine: None,
        })
        .unwrap()
        .result;
    assert_eq!(reading(&mut mini, &local), handoff);
    assert_eq!(reading(&mut laptop, &followed), handoff);
    assert_eq!(reading(&mut laptop, &pinned), handoff);
    let claimed = laptop
        .request(ServerOperation::SessionDraftClaim {
            session: session.clone(),
            work: Some(task.to_string()),
            seat: ContinuitySeat {
                id: "phone".into(),
                device: "iPhone".into(),
            },
            machine: None,
        })
        .unwrap()
        .result;
    assert_eq!(claimed["text"], "Keep this on the owning Machine");
    assert_eq!(reading(&mut mini, &local), claimed["continuity"]);
    assert_eq!(reading(&mut laptop, &followed), claimed["continuity"]);
    assert_eq!(reading(&mut laptop, &pinned), claimed["continuity"]);
    let steer: SteerReceipt = serde_json::from_value(
        laptop
            .request(Write::SessionSteer {
                directory: plan.local_path.clone(),
                session: Some(session.to_string()),
                wave: None,
                work: Some(task.to_string()),
                message: "Pin this steer to mini".into(),
                delivery: loopflow_storage::steer::SteerDeliveryMode::AfterTurn,
                machine: Some(mini_id.clone()),
            })
            .unwrap()
            .result,
    )
    .unwrap();
    let read_steer = Read::SteerGet {
        steer: steer.steer_id.clone(),
        work: None,
        machine: Some(mini_id.clone()),
    };
    assert_eq!(
        laptop.query(&read_steer).unwrap().result["body"],
        "Pin this steer to mini"
    );
    laptop
        .request(Write::SteerRetract {
            directory: plan.local_path.clone(),
            steer: steer.steer_id,
            machine: Some(mini_id),
        })
        .unwrap();
    assert!(laptop.query(&read_steer).unwrap().result["retracted_at"].is_number());

    fs::write(flags.join("down"), "").unwrap();
    drop(mini);
    drop(mini_server);
    let unavailable = laptop.reading(&followed).unwrap().unwrap();
    assert!(
        unavailable["unavailable"]
            .as_str()
            .unwrap()
            .contains("mini"),
        "{unavailable}"
    );
    assert!(unavailable["body"].is_null(), "{unavailable}");
    let unavailable = laptop.reading(&pinned).unwrap().unwrap();
    assert!(unavailable["unavailable"]
        .as_str()
        .unwrap()
        .contains("mini"));
    assert!(unavailable["body"].is_null(), "{unavailable}");
}

#[test]
fn cross_machine_session_live_tail_follows_work_or_pins_a_machine() {
    use loopflow::lf::commands::read::Read;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::id::LfSessionId;
    use serde_json::json;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let mini_id = plan.remote.saved_local_machine().unwrap().id;
    let laptop_id = plan.local.saved_local_machine().unwrap().id;
    let session = LfSessionId::from("session_00000000000040008000000000000000");
    plan.remote.test_session(
        session.as_str(),
        &loopflow_storage::session_record::new_artifact_key(),
    );
    rusqlite::Connection::open(plan.remote.path().unwrap())
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET task_id=?1 WHERE id=?2",
            [task.as_str(), session.as_str()],
        )
        .unwrap();
    assert!(plan.local.session(session.as_str()).unwrap().is_none());
    let flags = fixture.root.path().join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let mini = served_mini(&fixture);
    let (_laptop, socket) = served(&fixture);
    let mut laptop = Connection::open_at(Path::new(&socket)).unwrap();
    laptop
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let query = |work, machine| Read::SessionLiveTail {
        session: session.clone(),
        work,
        machine,
    };
    let routed = query(Some(task.to_string()), None);
    let pinned = query(None, Some(mini_id));
    let expected = json!({"session_id":session,"lines":null,"transcript_anchor":null});
    assert_eq!(laptop.query(&routed).unwrap().result, expected);
    assert_eq!(laptop.query(&pinned).unwrap().result, expected);
    for local in [
        query(None, None),
        query(Some(task.to_string()), Some(laptop_id)),
    ] {
        let error = laptop
            .query(local)
            .unwrap_err()
            .downcast::<Error>()
            .unwrap();
        assert_eq!(error.code, ErrorCode::NotFound);
    }
    let followed = laptop.subscribe(routed, None).unwrap();
    let pinned = laptop.subscribe(pinned, None).unwrap();
    for id in [&followed, &pinned] {
        assert_eq!(laptop.reading(id).unwrap().unwrap()["body"], expected);
    }
    fs::write(flags.join("down"), "").unwrap();
    drop(mini);
    for id in [&followed, &pinned] {
        let unavailable = laptop.reading(id).unwrap().unwrap();
        assert!(unavailable["body"].is_null(), "{unavailable}");
        assert!(
            unavailable["unavailable"]
                .as_str()
                .unwrap()
                .contains("mini"),
            "{unavailable}"
        );
    }
}

#[test]
fn cross_machine_session_transcript_and_steer_route_to_the_owner() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow::server::wire::{ClientMessage, Operation};
    use loopflow_execution::engine::steer::SteerReceipt;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_execution::store::{machines, ownership};
    use loopflow_model::durable::Author;
    use loopflow_model::id::SteerId;
    use serde_json::json;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let laptop = machines::local_machine(&plan.local).unwrap();
    git(&plan.local_path, &["config", "user.name", "Phone caller"]);
    git(&plan.remote_path, &["config", "user.name", "Mini resident"]);

    let id = "session_00000000000040008000000000000000";
    let seed_session = |machine: &str,
                        store: &loopflow_storage::sqlite::SqliteStore,
                        thread: &str,
                        text: &str| {
        store.test_session(id, &loopflow_storage::session_record::new_artifact_key());
        let home = fixture.root.path().join(machine);
        // The test stamps delivery itself, so the server must not reopen the Session.
        rusqlite::Connection::open(store.path().unwrap())
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET provider='claude', provider_thread=?1, task_id=?2, agent_exit_code=0, interactive=0 WHERE id=?3",
                [thread, task.as_str(), id],
            )
            .unwrap();
        let path = home.join(format!(".claude/projects/-fixture/{thread}.jsonl"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            format!(
                "{}\n",
                json!({"type":"user","userType":"external","uuid":"opening",
                "message":{"content":text}})
            ),
        )
        .unwrap();
        path
    };
    let remote_thread = "0199a213-81c0-7800-8aa1-bbab2a035a53";
    let local_thread = "0199a213-81c0-7800-8aa1-bbab2a035a54";
    let path = seed_session("remote", &plan.remote, remote_thread, "opening on mini");
    let append = |index: usize, text: &str| {
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"assistant","uuid":format!("a{index}"),"message":{
                "id":format!("m{index}"),"content":[{"type":"text","text":text}]}})
        )
        .unwrap();
    };
    for index in 0..68 {
        append(index, "progress on mini");
    }
    let long = "from mini ".repeat(800);
    append(68, &long);
    assert!(plan.local.session(id).unwrap().is_none());

    let flags = fixture.root.path().join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let mini = served_mini(&fixture);
    let (_laptop, socket) = served(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let mut phone = PairedPhone::pair(&fixture, &mut client);
    let tail = Read::SessionTranscript {
        session: id.into(),
        work: Some(task.to_string()),
        before: None,
        machine: None,
    };
    let page = phone.request(Operation::Read(tail.clone()));
    assert_eq!(
        page["conversation"]["agent_session_id"], remote_thread,
        "{page}"
    );
    let before = page["conversation"]["window"]["older"].as_str().unwrap();
    let earlier = phone.request(Operation::Read(Read::SessionTranscript {
        session: id.into(),
        work: Some(task.to_string()),
        before: Some(before.into()),
        machine: None,
    }));
    assert_eq!(
        earlier["conversation"]["content"]["turns"][0]["items"][0]["content"]["body"]["text"],
        "opening on mini"
    );
    let cut = &page["conversation"]["content"]["turns"][0]["items"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()["content"]["body"];
    let chunk = phone.request(Operation::Read(Read::SessionTranscriptChunk {
        session: id.into(),
        work: Some(task.to_string()),
        more: cut["more"].as_str().unwrap().into(),
        machine: None,
    }));
    assert_eq!(chunk["text"], &long[cut["text"].as_str().unwrap().len()..]);

    let cli = fixture
        .command(&[
            "--work",
            task.as_str(),
            "session",
            "transcript",
            id,
            "--subscribe",
            "--json",
        ])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&cli);
    let cli: Value = serde_json::from_slice(&cli.stdout).unwrap();
    assert_eq!(cli["body"], page);

    let steer = |task, message: &str| Write::SessionSteer {
        directory: plan.local_path.clone(),
        session: Some(id.into()),
        wave: None,
        work: task,
        message: message.into(),
        delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
        machine: None,
    };
    let mut steer_there = |message, request_id| {
        phone.request_frame(
            Operation::Write(steer(Some(task.to_string()), message)),
            Some(request_id),
        )
    };
    let (message, request_id) = (
        "Keep the remote conversation on course",
        "session-steer-on-mini",
    );
    let drop_reply = flags.join("drop-session-steer");
    // Cut both the original reply and the pool's reconnect retry, after mini saves.
    fs::write(&drop_reply, "").unwrap();
    let unconfirmed = steer_there(message, request_id);
    assert_eq!(unconfirmed["code"], "outcome_unknown", "{unconfirmed}");
    assert!(plan.local.command_answer(request_id).unwrap().is_none());
    let remembered = plan.remote.command_answer(request_id).unwrap().unwrap();
    let receipt: SteerReceipt = serde_json::from_value(remembered.outcome.unwrap()).unwrap();
    let steers = plan.remote.session_steers(id, 0, 32).unwrap().items;
    assert_eq!(steers.len(), 1);
    assert_eq!(steers[0].steer.id, receipt.steer_id);
    assert_eq!(steers[0].steer.text, message);
    assert_eq!(steers[0].steer.author, Author::Named("Phone caller".into()));

    let delivery = |steer: SteerId, task| Read::SteerGet {
        steer,
        work: task,
        machine: None,
    };
    let delivery_there = || delivery(receipt.steer_id.clone(), Some(task.to_string()));
    // Use a separate connection for delivery so receipt updates don't depend on
    // the phone's transcript subscription or its request/reply traffic.
    let mut deliveries = Connection::open_at(Path::new(&socket)).unwrap();
    deliveries
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let delivery_id = deliveries.subscribe(delivery_there(), None).unwrap();
    let saved = deliveries.reading(&delivery_id).unwrap().unwrap()["body"].clone();
    assert_eq!(saved["id"], receipt.steer_id.to_string());
    assert_eq!(saved["body"], message);
    assert_eq!(saved["deliveries"], json!(receipt.delivery.sessions));
    assert_eq!(saved["sentence"], receipt.delivery.sentence);

    // Change what a live reading says. Resend returns the original saved receipt.
    plan.remote
        .deliver_session_steers(id, std::slice::from_ref(&receipt.steer_id))
        .unwrap();
    fs::remove_file(drop_reply).unwrap();
    let resent = steer_there(message, request_id);
    assert_eq!(resent["type"], "response", "{resent}");
    assert_eq!(resent["result"], json!(receipt));
    assert_eq!(
        plan.remote.session_steers(id, 0, 32).unwrap().items.len(),
        1
    );
    let delivered = phone.request(Operation::Read(delivery_there()));
    assert_eq!(
        deliveries.reading(&delivery_id).unwrap().unwrap()["body"],
        delivered
    );
    assert_eq!(delivered["deliveries"][0]["session"], id, "{delivered}");
    assert!(
        delivered["sentence"]
            .as_str()
            .unwrap()
            .contains("already received it"),
        "{delivered}"
    );

    let subscribe = |phone: &mut PairedPhone, stream: &str, query: Read| {
        PairedPhone::send(
            &mut phone.control,
            ClientMessage::Subscribe {
                id: stream.into(),
                operation: query,
                select: None,
                resume: None,
                sender: None,
            },
        );
        tailscale::text(&mut phone.control)
    };
    let missing = subscribe(
        &mut phone,
        "missing",
        Read::SessionTranscript {
            session: "missing".into(),
            work: Some(task.to_string()),
            before: None,
            machine: None,
        },
    );
    assert_eq!(missing["code"], "not_found", "{missing}");
    let open = subscribe(&mut phone, "live", tail.clone());
    assert_eq!(open["type"], "response", "{open}");
    let live = |phone: &mut PairedPhone| {
        let frame = tailscale::text(&mut phone.control);
        assert_eq!(frame["type"], "reading", "{frame}");
        assert_eq!(frame["id"], "live");
        frame["frame"].clone()
    };
    assert_eq!(live(&mut phone)["body"], page);
    append(69, "new words on mini");
    assert!(live(&mut phone)["body"]
        .to_string()
        .contains("new words on mini"));

    let offline = flags.join("down");
    fs::write(&offline, "").unwrap();
    drop(mini);
    let outage = live(&mut phone);
    assert!(outage["body"].is_null());
    assert!(
        outage["unavailable"].as_str().unwrap().contains("mini"),
        "{outage}"
    );
    let delivery_outage = deliveries.reading(&delivery_id).unwrap().unwrap();
    assert!(delivery_outage["body"].is_null(), "{delivery_outage}");
    assert!(
        delivery_outage["unavailable"]
            .as_str()
            .unwrap()
            .contains("mini"),
        "{delivery_outage}"
    );
    let refused = client
        .request(&tail)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(refused.code, ErrorCode::Unavailable);
    assert!(refused.message.contains("mini"), "{refused}");
    let refused = client
        .query(delivery_there())
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(refused.code, ErrorCode::Unavailable);
    assert!(refused.message.contains("mini"), "{refused}");

    let local_text = "on laptop ".repeat(800);
    seed_session("local", &plan.local, local_thread, &local_text);
    let local = Read::SessionTranscript {
        session: id.into(),
        work: None,
        before: None,
        machine: None,
    };
    let local_page = client.request(local).unwrap().result;
    assert_eq!(local_page["conversation"]["agent_session_id"], local_thread);
    let cut = &local_page["conversation"]["content"]["turns"][0]["items"][0]["content"]["body"];
    let local_chunk = client
        .request(Read::SessionTranscriptChunk {
            session: id.into(),
            work: None,
            more: cut["more"].as_str().unwrap().into(),
            machine: None,
        })
        .unwrap()
        .result;
    assert_eq!(
        local_chunk["text"],
        &local_text[cut["text"].as_str().unwrap().len()..]
    );
    let local_receipt: SteerReceipt = serde_json::from_value(
        client
            .request(steer(None, "Keep this steer here"))
            .unwrap()
            .result,
    )
    .unwrap();
    let local_delivery = client
        .query(delivery(local_receipt.steer_id.clone(), None))
        .unwrap()
        .result;
    assert_eq!(
        local_delivery["deliveries"][0]["session"], id,
        "{local_delivery}"
    );
    let local_steers = plan.local.session_steers(id, 0, 32).unwrap().items;
    assert_eq!(local_steers.len(), 1);
    assert_eq!(local_steers[0].steer.id, local_receipt.steer_id);

    let _mini = served_mini(&fixture);
    fs::remove_file(offline).unwrap();
    let recovered = live(&mut phone);
    assert_eq!(
        recovered["body"]["conversation"]["agent_session_id"], remote_thread,
        "{recovered}"
    );
    ownership::move_claim(&plan.remote, &task, &laptop.id).unwrap();
    plan.exchange();
    let moved = live(&mut phone);
    assert_eq!(
        moved["body"]["conversation"]["agent_session_id"], local_thread,
        "{moved}"
    );
}

#[test]
fn server_routed_task_workspace() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;

    let fixture = preview_machines();
    let offline = fixture.root.path().join("bin/ssh.offline");
    let plan = SharedPlan::new(&fixture);
    let issue = uuid::Uuid::new_v4().to_string();
    let task = loopflow_execution::durable::TaskId::from_issue(&issue);
    SharedPlan::create_task(&plan.local, &plan.local_path, task.clone());
    SharedPlan::create_task(&plan.remote, &plan.remote_path, task.clone());
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote).unwrap();
    loopflow_execution::store::ownership::claim_task(&plan.remote, &task).unwrap();
    loopflow_execution::store::ownership::claim_task(&plan.local, &task).unwrap();
    let database = |path| rusqlite::Connection::open(fixture.root.path().join(path)).unwrap();
    let local = database("local/loopflow.db");
    let peer = database("remote/store/loopflow.db");
    for db in [&local, &peer] {
        db.execute(
            "UPDATE tasks SET external_issue_id=?2, issue_identifier='WORK-42' WHERE id=?1",
            [task.as_str(), &issue],
        )
        .unwrap();
    }
    let checkout = |db: &rusqlite::Connection, id: &str, path: &Path| {
        db.execute(
            "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,?2,(SELECT repository_id FROM tasks WHERE id=?1))",
            [id, path.to_str().unwrap()],
        )
        .unwrap();
    };
    checkout(&local, task.as_str(), &plan.local_path);
    let file = "document.txt";
    fs::write(plan.local_path.join(file), "old laptop copy").unwrap();
    let server_on_mini = served_mini(&fixture);
    let (_server, socket) = served(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let read_file = Read::TaskFile {
        issue: task.to_string(),
        path: file.into(),
        at: None,
        max_bytes: None,
    };
    let before_move = client.request(&read_file).unwrap().result;
    assert_eq!(before_move["content"], "old laptop copy");
    loopflow_execution::store::ownership::begin_task_move(&plan.local, &task, &mini.id).unwrap();
    let absent = client
        .request(&read_file)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(absent.code, ErrorCode::NotFound);
    assert_eq!(
        absent.data.as_ref().unwrap(),
        &serde_json::json!({"reason":"not_started","task_id":task})
    );

    // The file watch follows the Task, not a checkout: it waits on mini.
    let mut unstarted = Connection::open_at(Path::new(&socket)).unwrap();
    unstarted
        .set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    let unstarted_id = unstarted
        .subscribe(
            Read::TaskFilesWatch {
                issue: task.to_string(),
            },
            None,
        )
        .unwrap();
    let waiting = available_reading(&mut unstarted, &unstarted_id);
    assert_eq!(
        waiting["body"],
        serde_json::json!({
            "task_id": task,
            "machine_id": mini.id,
            "machine_label": "mini",
            "checkout": null,
            "revision": null,
            "scratch_files": [],
        })
    );

    let board = client
        .request(Read::PlanList {
            directory: plan.local_path.clone(),
            wave: None,
            task: Some(task.to_string()),
            all: false,
        })
        .unwrap()
        .result;
    let row = &board["tasks"]["items"][0];
    assert_eq!(row["task"]["id"], task.as_str(), "{board}");
    assert_eq!(row["runtime"]["owner"]["machine"]["id"], mini.id.as_str());
    assert_eq!(row["reference"].get("workspace"), Some(&Value::Null));
    let waited = client
        .request(Read::TaskWait {
            issue: task.to_string(),
            until: loopflow_execution::ops::task::TaskWaitUntil::Terminal,
        })
        .unwrap()
        .result;
    assert_eq!(waited["task"]["task_id"], task.as_str());
    for field in ["machine_id", "worktree", "branch", "base_commit"] {
        assert_eq!(waited["task"].get(field), Some(&Value::Null), "{field}");
    }

    checkout(&peer, task.as_str(), &plan.remote_path);
    let mut live = available_reading(&mut unstarted, &unstarted_id);
    while live["body"]["checkout"].is_null() {
        live = available_reading(&mut unstarted, &unstarted_id);
    }
    assert_eq!(live["body"]["checkout"], plan.remote_path.to_str().unwrap());
    assert!(live["body"]["revision"].is_string(), "{live}");
    drop(unstarted);
    fs::write(plan.remote_path.join(file), "from mini\n").unwrap();
    git(&plan.remote_path, &["add", file]);
    git(&plan.remote_path, &["commit", "-qm", "File on mini"]);
    let tree = client
        .request(Read::TaskFiles {
            issue: task.to_string(),
            path: String::new(),
            cursor: None,
            show_ignored: false,
        })
        .unwrap()
        .result;
    assert!(tree["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["path"] == file));
    let original = client.request(&read_file).unwrap().result;
    assert_eq!(original["content"], "from mini\n");
    let graph = support::record_graph(
        &fixture.root.path().join("remote/store"),
        &plan.remote_path,
        "remote-run",
        "inspect",
        "succeeded",
    );
    let remote = fixture.root.path().join("remote");
    let thread = "0199a213-81c0-7800-8aa1-bbab2a035a65";
    let session = import_claude_conversation(
        &remote,
        &plan.remote_path,
        thread,
        mini_command(&fixture, &[]),
    );
    let session = session.as_str();
    peer.execute(
        "UPDATE agent_sessions SET cwd=?2,repo=?2,task_id=?3,wave_id=?4 WHERE id=?1",
        rusqlite::params![
            session,
            plan.remote_path.to_str().unwrap(),
            task.as_str(),
            plan.remote.task(&task).unwrap().unwrap().wave_id,
        ],
    )
    .unwrap();
    let peer_client = || {
        let output = mini_command(&fixture, &["server", "status"])
            .output()
            .unwrap();
        assert_success(&output);
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        let clients: Vec<_> = status["clients"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| {
                row["client"]["kind"] == loopflow_execution::machine::wire::MACHINE_CLIENT
            })
            .collect();
        assert_eq!(clients.len(), 1, "{status}");
        (
            clients[0]["id"].clone(),
            clients[0]["requests"].as_u64().unwrap(),
        )
    };
    let (connection_id, requests) = peer_client();
    let directory = plan.local_path.clone();
    let pane = client
        .request(Read::TaskGet {
            directory: directory.clone(),
            issue: task.to_string(),
        })
        .unwrap()
        .result;
    // Mini answers; the reading names the Task, its repository and mini as
    // this Machine does. The files stay in mini's checkout.
    let workspace = &pane["row"]["reference"]["workspace"];
    assert_eq!(workspace["machine_id"], mini.id.as_str());
    assert_eq!(workspace["machine_label"], "mini");
    assert_eq!(workspace["worktree"], plan.remote_path.to_str().unwrap());
    assert_eq!(pane["row"]["task"]["id"], task.as_str());
    assert_eq!(
        pane["row"]["task"]["repo"],
        plan.local_path.to_str().unwrap()
    );
    let detail = client
        .request(Read::TaskDetail {
            directory: directory.clone(),
            issue: task.to_string(),
        })
        .unwrap()
        .result;
    assert_eq!(detail["task"]["id"], task.as_str());
    let runs = client
        .request(Read::TaskRuns {
            directory: directory.clone(),
            task: task.to_string(),
            after: None,
        })
        .unwrap()
        .result;
    assert_eq!(runs["entries"][0]["id"], graph);
    let sessions = |task| Read::SessionList {
        directory: directory.clone(),
        task,
        headless: true,
        after: None,
        limit: Some(1),
    };
    let scoped = client
        .request(sessions(Some(task.to_string())))
        .unwrap()
        .result;
    assert_eq!(scoped["entries"][0]["id"], session);
    // Read here, mini's record names this Machine's Task and opens with `lf open`.
    let record = &scoped["entries"][0];
    assert_eq!(record["task_ids"][0], task.as_str(), "{record}");
    assert_eq!(record["work"], task.as_str(), "{record}");
    assert!(!record.to_string().contains("lf resume"), "{record}");
    let argv = record["open_argv"].as_array().unwrap();
    assert_eq!(argv[1..3], ["open", "--task"], "{record}");
    // `lf session list --task` here lists what mini runs, not this store's none.
    let listed = fixture
        .command(&["session", "list", "--headless", "--task", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.contains(session), "{listed}");
    assert!(!listed.contains("lf resume"), "{listed}");
    let local_sessions = client.request(sessions(None)).unwrap().result;
    assert!(local_sessions["entries"].as_array().unwrap().is_empty());
    // Both repositories use WORK-42. The next request on this same pipe
    // resolves the label in its own repository on each Machine.
    let (other, other_task) = task_on_mini(&fixture);
    for db in [&local, &peer] {
        db.execute(
            "UPDATE tasks SET issue_identifier='WORK-42' WHERE id=?1",
            [other_task.as_str()],
        )
        .unwrap();
    }
    let detail = client
        .request(Read::TaskDetail {
            directory: other.local_path.clone(),
            issue: "WORK-42".into(),
        })
        .unwrap()
        .result;
    assert_eq!(detail["task"]["repo"], other.local_path.to_str().unwrap());
    // A Reset sent to mini keeps its receipt there; naming the Task reads it.
    peer.execute(
        "INSERT INTO creation_receipts
            (request_id,kind,fingerprint,task_id,session_id,artifact_key,milestone,result,created_at,updated_at,run)
            VALUES ('reset-on-mini','session.new','fingerprint',NULL,'session_1',NULL,'stopping',NULL,1,1,0)",
        [],
    )
    .unwrap();
    let mut receipt = |task: Option<String>| {
        client
            .request(Read::CreationGet {
                request_id: "reset-on-mini".into(),
                work: task,
            })
            .unwrap()
            .result
    };
    assert_eq!(receipt(None), Value::Null);
    let routed = receipt(Some(task.to_string()));
    assert_eq!(routed["request_id"], "reset-on-mini", "{routed}");
    assert_eq!(routed["session_id"], "session_1");
    assert_eq!(peer_client(), (connection_id.clone(), requests + 6));

    let save = |base: &Value| Write::TaskSave {
        directory: plan.local_path.clone(),
        issue: task.to_string(),
        path: file.into(),
        revision: base["revision"].as_str().unwrap().into(),
        content: "edited on mini\n".into(),
    };
    let conflict = client.request(save(&before_move)).unwrap().result;
    assert_eq!(conflict["published"], false);
    assert_eq!(conflict["file"]["content"], "from mini\n");
    assert_eq!(
        client
            .request_with_id(save(&original), "save-on-mini")
            .unwrap()
            .result["published"],
        true
    );
    assert_eq!(
        fs::read_to_string(plan.remote_path.join(file)).unwrap(),
        "edited on mini\n"
    );
    assert_eq!(
        fs::read_to_string(plan.local_path.join(file)).unwrap(),
        "old laptop copy"
    );
    assert_eq!(peer_client(), (connection_id, requests + 8));
    assert!(plan
        .remote
        .command_answer("save-on-mini")
        .unwrap()
        .is_some());
    let changes = client
        .request(Read::TaskChanges {
            issue: task.to_string(),
            base: "head".into(),
            head: None,
        })
        .unwrap()
        .result;
    assert!(changes["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["path"] == file));
    let diff = client
        .request(Read::TaskDiff {
            issue: task.to_string(),
            path: Some(file.into()),
            base: "head".into(),
            head: None,
            draft: None,
        })
        .unwrap()
        .result;
    assert!(diff["patch"].as_str().unwrap().contains("+edited on mini"));

    // The draft fits the file limit, but its JSON escapes need an upload ticket.
    let draft = "\"".repeat(loopflow_execution::machine::wire::MAX_MESSAGE / 2);
    let preview = client
        .request(Read::TaskDiff {
            issue: task.to_string(),
            path: Some(file.into()),
            base: "head".into(),
            head: None,
            draft: Some(draft),
        })
        .unwrap()
        .result;
    assert!(preview["patch"].as_str().unwrap().contains("-from mini"));
    // Subscribe once on the laptop. Mini's checkout changes without any
    // laptop write, then the same streams follow the claim back home.
    checkout(&local, other_task.as_str(), &other.local_path);
    checkout(&peer, other_task.as_str(), &other.remote_path);
    let laptop = loopflow_execution::store::machines::local_machine(&other.local).unwrap();
    {
        let mut watches = Connection::open_at(Path::new(&socket)).unwrap();
        watches
            .set_read_timeout(Some(std::time::Duration::from_secs(20)))
            .unwrap();
        let pane_id = watches
            .subscribe(
                Read::TaskGet {
                    directory: other.local_path.clone(),
                    issue: other_task.to_string(),
                },
                Some(vec!["row.reference.workspace.machine_id".into()]),
            )
            .unwrap();
        let workspace_machine =
            |frame: Value| frame["body"]["row"]["reference"]["workspace"]["machine_id"].clone();
        assert_eq!(
            workspace_machine(available_reading(&mut watches, &pane_id)),
            mini.id.as_str()
        );
        let files_id = watches
            .subscribe(
                Read::TaskFilesWatch {
                    issue: other_task.to_string(),
                },
                None,
            )
            .unwrap();
        let initial = available_reading(&mut watches, &files_id);
        assert_eq!(
            initial["body"]["checkout"],
            other.remote_path.to_str().unwrap()
        );
        fs::write(other.remote_path.join("from-mini.txt"), "hello").unwrap();
        let modified = available_reading(&mut watches, &files_id);
        assert_ne!(modified["body"]["revision"], initial["body"]["revision"]);

        let status_id = watches
            .subscribe(
                Read::TaskStatus {
                    directory: other.local_path.clone(),
                    issue: other_task.to_string(),
                },
                Some(vec!["task.title".into()]),
            )
            .unwrap();
        let _ = available_reading(&mut watches, &status_id);
        peer.execute(
            "UPDATE tasks SET issue_title='An edit on mini' WHERE id=?1",
            [other_task.as_str()],
        )
        .unwrap();
        assert_eq!(
            available_reading(&mut watches, &status_id)["body"]["task"]["title"],
            "An edit on mini"
        );
        watches.checkpoint(&pane_id, 17).unwrap();
        assert_eq!(available_reading(&mut watches, &pane_id)["answers"], 17);

        // A shell stays on the Machine that started it. Attach follows the
        // Task; Close names the starting Machine.
        let moving_shell = || TaskShellAttach {
            issue: other_task.to_string(),
            shell_id: "moving-shell".into(),
        };
        let moving = client
            .request(TaskShellStart {
                issue: other_task.to_string(),
                shell_id: "moving-shell".into(),
                rows: 24,
                cols: 80,
                bootstrap: None,
                command: Vec::new(),
            })
            .unwrap()
            .result;
        client.request(moving_shell()).unwrap();

        loopflow_execution::store::ownership::move_claim(&other.remote, &other_task, &laptop.id)
            .unwrap();
        // Mini has released the checkout. The laptop still subscribes there
        // until its plan learns the move.
        assert!(workspace_machine(available_reading(&mut watches, &pane_id)).is_null());
        other.exchange();
        assert_eq!(
            workspace_machine(available_reading(&mut watches, &pane_id)),
            laptop.id.as_str()
        );
        let elsewhere = client
            .request(moving_shell())
            .unwrap_err()
            .downcast::<Error>()
            .unwrap();
        assert_eq!(elsewhere.code, ErrorCode::NotFound, "{elsewhere:?}");
        assert_eq!(elsewhere.data.unwrap()["shell_id"], "moving-shell");
        client
            .request(TaskShellClose {
                issue: other_task.to_string(),
                shell_id: "moving-shell".into(),
                machine: Some(mini.id.clone()),
            })
            .unwrap();
        held_ended(&peer, &moving["terminal_id"]);
        // The laptop may read the Task before its checkout there is recorded.
        let mut frame = available_reading(&mut watches, &files_id);
        while frame["body"]["machine_id"] == mini.id.as_str() || frame["body"]["checkout"].is_null()
        {
            frame = available_reading(&mut watches, &files_id);
        }
        assert_eq!(
            frame["body"]["machine_label"],
            laptop.label.clone().map_or(Value::Null, Value::from)
        );
        assert_eq!(
            frame["body"]["checkout"],
            other.local_path.to_str().unwrap()
        );
        local
            .execute(
                "UPDATE tasks SET issue_title='An edit on laptop' WHERE id=?1",
                [other_task.as_str()],
            )
            .unwrap();
        while available_reading(&mut watches, &status_id)["body"]["task"]["title"]
            != "An edit on laptop"
        {}
        // The fresh SSH handshake on re-route fails until mini is reachable.
        fs::write(&offline, "").unwrap();
        loopflow_execution::store::ownership::move_claim(&other.local, &other_task, &mini.id)
            .unwrap();
        for id in [&pane_id, &files_id] {
            // Drain readings from before the move until each stream has tried mini.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let frame = watches
                    .reading(id)
                    .unwrap()
                    .expect("subscription stays open");
                if let Some(reason) = frame["unavailable"].as_str() {
                    assert!(
                        reason.contains("mini") && frame["body"].is_null(),
                        "{frame}"
                    );
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "missing peer outage: {frame}"
                );
            }
        }
        other.exchange();
        fs::remove_file(&offline).unwrap();
        assert_eq!(
            workspace_machine(available_reading(&mut watches, &pane_id)),
            mini.id.as_str()
        );
        let mut frame = available_reading(&mut watches, &files_id);
        while frame["body"]["checkout"].is_null() {
            frame = available_reading(&mut watches, &files_id);
        }
        assert_eq!(
            frame["body"]["checkout"],
            other.remote_path.to_str().unwrap()
        );
        // Back on mini, the shell Close ended there has ended.
        let ended = client
            .request(moving_shell())
            .unwrap_err()
            .downcast::<Error>()
            .unwrap();
        assert!(
            ended.data.as_ref().unwrap()["terminal_id"].is_string(),
            "{ended:?}"
        );
    }
    // Only mini has this provider thread. It prints its cwd only when lf resumes it.
    fs::write(
        remote.join(".claude.json"),
        r#"{"projects":{"/":{"hasTrustDialogAccepted":true}}}"#,
    )
    .unwrap();
    executable(
        &remote.join(".local/bin/claude"),
        &format!(
            r#"#!/bin/bash
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
for arg in "$@"; do
    if [ "$arg" = --dangerously-skip-permissions ]; then exit 2; fi
done
while [ "$#" -ge 2 ]; do
    if [ "$1" = --resume ] && [ "$2" = "{thread}" ]; then
        printf 'on mini: %s\n' "$(pwd -P)"
        if read -r -t 60 answer < /dev/tty; then
            printf 'received %s on mini: %s\n' "$answer" "$(pwd -P)"
        fi
        exit
    fi
    shift
done
exit 1
"#
        ),
    );
    let _ended = EndRecorded(vec![remote.join("store")]);
    let resume = loopflow::server::wire::ServerOperation::SessionOpen {
        session: session.into(),
        work: Some(task.to_string()),
        machine: None,
        settings: Some("yolo: false\n".into()),
        request: "resume-on-mini".into(),
        rows: 24,
        cols: 400,
        placement: None,
    };
    let mut phone = PairedPhone::pair(&fixture, &mut client);
    let held = client.request(&resume).unwrap().result["terminal_id"].clone();
    assert!(held.is_string());
    assert_eq!(
        phone.request(loopflow::server::wire::Operation::Server(resume))["terminal_id"],
        held
    );
    let attach = |task| loopflow::server::wire::ServerOperation::SessionAttach {
        session: session.into(),
        terminal_id: None,
        work: task,
        machine: None,
    };
    let unrouted = client
        .request(attach(None))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(unrouted.code, ErrorCode::NotFound, "{unrouted:?}");
    let issued = client
        .request(attach(Some(task.to_string())))
        .unwrap()
        .result;
    assert_eq!(issued["terminal_id"], held);
    let expected = format!(
        "on mini: {}",
        plan.remote_path.canonicalize().unwrap().display()
    );
    bridged_terminal(
        Path::new(&socket),
        issued["ticket"].as_str().unwrap(),
        &expected,
    );

    let mut viewer = phone.attach(attach(Some(task.to_string())), &held);
    use loopflow_execution::transport::wire::{frame, Tag};
    viewer
        .send(tokio_tungstenite::tungstenite::Message::binary(frame(
            Tag::Input,
            b"hello\r",
        )))
        .unwrap();
    phone_terminal_shows(viewer, &format!("received hello {expected}"));

    // A Task shell starts in mini's checkout, once, and attaches the same way.
    use loopflow::server::wire::ServerOperation::{
        TaskShellAttach, TaskShellClose, TaskShellStart,
    };
    let start = TaskShellStart {
        issue: task.to_string(),
        shell_id: "laptop-shell".into(),
        rows: 24,
        cols: 400,
        bootstrap: None,
        command: [
            "/bin/sh",
            "-c",
            "printf 'shell on mini: %s\\n' \"$(pwd -P)\"",
        ]
        .map(str::to_owned)
        .to_vec(),
    };
    let started = client.request(&start).unwrap().result;
    assert_eq!(client.request(&start).unwrap().result, started);
    let shell_attach = || TaskShellAttach {
        issue: task.to_string(),
        shell_id: "laptop-shell".into(),
    };
    let issued = client.request(shell_attach()).unwrap().result;
    assert_eq!(issued["terminal_id"], started["terminal_id"]);
    let expected = format!(
        "shell on mini: {}",
        plan.remote_path.canonicalize().unwrap().display()
    );
    bridged_terminal(
        Path::new(&socket),
        issued["ticket"].as_str().unwrap(),
        &expected,
    );
    phone_terminal_shows(
        phone.attach(shell_attach(), &started["terminal_id"]),
        &expected,
    );
    client
        .request(TaskShellClose {
            issue: task.to_string(),
            shell_id: "laptop-shell".into(),
            machine: None,
        })
        .unwrap();
    held_ended(&peer, &started["terminal_id"]);
    let ended = client
        .request(shell_attach())
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(ended.code, ErrorCode::NotFound, "{ended:?}");

    // Losing an established stream also leaves its subscription alive. A
    // checkpoint during the outage must receive a reading from a fresh attempt.
    let mut watches = Connection::open_at(Path::new(&socket)).unwrap();
    watches
        .set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    let files = watches
        .subscribe(
            Read::TaskFilesWatch {
                issue: task.to_string(),
            },
            None,
        )
        .unwrap();
    let initial = available_reading(&mut watches, &files);
    watches.checkpoint(&files, 41).unwrap();
    while available_reading(&mut watches, &files)["answers"] != 41 {}
    fs::write(&offline, "").unwrap();
    drop(server_on_mini);
    loop {
        let frame = watches.reading(&files).unwrap().unwrap();
        if let Some(reason) = frame["unavailable"].as_str() {
            assert!(
                reason.contains("mini") && frame["body"].is_null(),
                "{frame}"
            );
            break;
        }
        assert_eq!(frame["body"]["checkout"], initial["body"]["checkout"]);
    }
    watches.checkpoint(&files, 42).unwrap();
    loop {
        let retry = watches.reading(&files).unwrap().unwrap();
        assert!(
            retry["unavailable"].as_str().unwrap().contains("mini"),
            "{retry}"
        );
        if retry["answers"] == 42 {
            break;
        }
    }
    let restarted = served_mini(&fixture);
    fs::remove_file(&offline).unwrap();
    let recovered = available_reading(&mut watches, &files);
    assert_eq!(recovered["body"]["checkout"], initial["body"]["checkout"]);
    assert_ne!(recovered["body"]["revision"], initial["body"]["revision"]);
    drop(watches);
    // Restarting under the idle request pipe also reconnects the next read.
    assert_eq!(
        client.request(&read_file).unwrap().result["content"],
        "edited on mini\n"
    );
    // Keep background peer watches from racing `ensure()` against `served_mini`.
    fs::write(&offline, "").unwrap();
    drop(restarted);
    let restarted = served_mini(&fixture);
    fs::remove_file(&offline).unwrap();
    let saved = client
        .request_with_id(save(&original), "save-after-restart")
        .unwrap();
    assert_eq!(saved.result["published"], false);
    assert!(plan
        .remote
        .command_answer("save-after-restart")
        .unwrap()
        .is_some());
    fs::write(offline, "").unwrap();
    drop(restarted);
    let unknown = client
        .request(save(&original))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(unknown.code, ErrorCode::OutcomeUnknown);
    let offline = client
        .request(&read_file)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(offline.code, ErrorCode::Unavailable);
    let data = offline.data.unwrap();
    assert_eq!(data["resource"], "machine");
    assert_eq!(data["machine_label"], "mini");
    assert!(offline.message.contains("mini"));
}

#[test]
fn served_ownership_routes_to_its_writer_and_never_falls_back_locally() {
    use loopflow::lf::commands::write::Write as Mutation;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;
    use std::io::Read;
    use std::time::{Duration, Instant};

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let _mini = served_mini(&fixture);
    let (server, socket) = served(&fixture);
    let send = |claimed| {
        let mut connection = Connection::open_at(Path::new(&socket)).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        connection.request(Operation::Write(if claimed {
            Mutation::TaskClaim {
                directory: plan.local_path.clone(),
                issue: task.to_string(),
            }
        } else {
            Mutation::TaskUnassign {
                directory: plan.local_path.clone(),
                issue: task.to_string(),
            }
        }))
    };
    let local = loopflow_execution::store::ownership::task_ownership(&plan.local, &task).unwrap();
    let ownership = send(true).unwrap().result;
    assert_eq!(
        ownership["owner"]["machine"]["id"],
        loopflow_execution::store::machines::local_machine(&plan.remote)
            .unwrap()
            .id
            .as_str()
    );
    assert_eq!(
        loopflow_execution::store::ownership::task_ownership(&plan.local, &task).unwrap(),
        local
    );
    // A CLI mutation that takes no body must finish with stdin still open,
    // as it is at a terminal. Sharing request I/O must not wait for EOF.
    let mut cli = Child(
        fixture
            .command(&["task", "claim", task.as_str(), "--json"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let _input = cli.0.stdin.take().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = cli.0.try_wait().unwrap() {
            let mut error = String::new();
            cli.0
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut error)
                .unwrap();
            assert!(status.success(), "{error}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "remote claim waited for stdin EOF"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(cli);
    executable(
        &fixture.root.path().join("bin/ssh"),
        "#!/bin/sh\necho 'peer unavailable' >&2\nexit 255\n",
    );
    let refused = send(false)
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
    assert!(
        refused.message.contains("peer unavailable") || refused.message.contains("unavailable"),
        "{refused:?}"
    );
    assert_eq!(
        loopflow_execution::store::ownership::task_ownership(&plan.local, &task).unwrap(),
        local
    );
    assert!(
        loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
            .unwrap()
            .owner
            .is_some()
    );
    drop(server);
}

#[test]
fn served_pause_preserves_the_remote_cursor_and_lists_the_task_as_idle() {
    use loopflow::lf::commands::write::Write as Mutation;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;
    use loopflow_execution::task_graph::CapturedGraph;
    use loopflow_storage::sqlite::task_work::SavedTaskGraphRecord;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let graph = CapturedGraph::load("code", &plan.remote_path)
        .unwrap()
        .unwrap();
    let cursor = graph.find("implement").unwrap().cursor();
    plan.remote
        .place_moved_task_graph(
            &task,
            &SavedTaskGraphRecord {
                graph: serde_json::to_string(&graph).unwrap(),
                step: "start".into(),
                run_start: Some(serde_json::to_string(&cursor).unwrap()),
                breakpoint: None,
            },
            Some(&plan.remote.test_lf_process()),
        )
        .unwrap();

    let _mini = served_mini(&fixture);
    let (_server, socket) = served(&fixture);
    let send = |write| {
        Connection::open_at(Path::new(&socket))
            .unwrap()
            .request(Operation::Write(write))
    };
    let pause = |issue: &str| Mutation::TaskPause {
        directory: plan.local_path.clone(),
        issue: issue.to_owned(),
    };
    let missing = send(pause("MISSING-9999"))
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
    assert_eq!(
        missing.code,
        loopflow_execution::engine::ErrorCode::NotFound
    );

    let receipt = send(pause(task.as_str())).unwrap().result;
    let status = fixture
        .command(&["task", "status", task.as_str(), "--json"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&status);
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    let issue = status["task"]["identifier"].as_str().unwrap();
    let held = format!("Task is paused. `lf run {issue}` continues it.");
    assert_eq!(receipt, format!("{issue} paused"));
    assert_eq!(status["lifecycle"], "idle");
    assert_eq!(status["reason"], held);
    assert_eq!(
        status["graph"]["sentence"],
        "Paused in build at implement. `lf run` continues it."
    );
    assert_eq!(status["graph"]["position"]["at"], "implement");

    let remote = fixture.root.path().join("remote");
    let rows = Command::new(remote.join(".local/bin/lf"))
        .env_clear()
        .env("HOME", &remote)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(&plan.remote_path)
        .args(["task", "list", "--state", "idle", "--json"])
        .output()
        .unwrap();
    assert_success(&rows);
    let rows: Vec<Value> = serde_json::from_slice(&rows.stdout).unwrap();
    let row = rows
        .iter()
        .find(|r| r["task"]["id"] == task.as_str())
        .unwrap();
    assert_eq!(row["section"], "working");
    assert_eq!(row["lifecycle"], "idle");
    assert_eq!(row["held"], true);
    assert!(plan.local.task_pause(&task).unwrap().is_none());

    let run = Mutation::TaskRun {
        directory: plan.local_path.clone(),
        issue: task.to_string(),
        request: loopflow_execution::engine::task::TaskRunRequest {
            graph: None,
            from: None,
            agent: None,
            approve: false,
            at_arrival: None,
            decision: None,
            reason: None,
        },
    };
    executable(
        &fixture.root.path().join("bin/ssh"),
        "#!/bin/sh\necho 'peer unavailable' >&2\nexit 255\n",
    );
    let error = send(run).unwrap_err();
    assert!(error.to_string().contains("unavailable"), "{error}");
    assert!(plan.remote.task_pause(&task).unwrap().is_some());
    assert!(plan.local.task_pause(&task).unwrap().is_none());
}

/// Wait until the Machine whose store `sql` opens records that `terminal` ended.
fn held_ended(sql: &rusqlite::Connection, terminal: &Value) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while sql
        .query_row(
            "SELECT ended_at IS NULL FROM held_terminals WHERE id=?1",
            [terminal.as_str().unwrap()],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "{terminal} kept running"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// A Task mini runs and mini's records claim, read back to the laptop.
fn task_on_mini(fixture: &Machines) -> (SharedPlan, loopflow_execution::durable::TaskId) {
    let plan = SharedPlan::new(fixture);
    let task = plan.task();
    loopflow_execution::store::ownership::claim_task(&plan.remote, &task)
        .unwrap()
        .unwrap();
    plan.exchange();
    (plan, task)
}

fn mini_command(fixture: &Machines, args: &[&str]) -> Command {
    let remote = fixture.root.path().join("remote");
    let mut command = Command::new(remote.join(".local/bin/lf"));
    command
        .env_clear()
        .env("HOME", &remote)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(&remote)
        .args(args);
    command
}

/// Mini's own server, ready with its Machine identity, as `lf server connect` there finds it.
fn served_mini(fixture: &Machines) -> Child {
    use loopflow_execution::machine::client::Connection;
    use std::time::{Duration, Instant};
    let server = Child(mini_command(fixture, &["server", "run"]).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(20);
    let socket = loop {
        let status: Value = serde_json::from_slice(
            &mini_command(fixture, &["server", "status"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        if status["ready"] == true {
            break std::path::PathBuf::from(status["socket"].as_str().unwrap());
        }
        assert!(
            Instant::now() < deadline,
            "mini's server did not become ready: {status}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    // The server answers status and hellos before its background identity read finishes.
    // Peer verification rejects a welcome whose `machine` is still null.
    loop {
        if Connection::open_at(&socket)
            .ok()
            .is_some_and(|connection| connection.welcome().machine.is_some())
        {
            return server;
        }
        assert!(
            Instant::now() < deadline,
            "mini's server did not read its Machine identity"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Mini's `lf server connect` stood in: it welcomes the connection, records
/// the hello and the request it reads, and answers with `result`.
fn answering_entry(fixture: &Machines, record: &Path, result: &Value) {
    let mut response: Value = serde_json::from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/response.json"
    ))
    .unwrap();
    response["result"] = result.clone();
    reply_from_mini(fixture, record, response);
}

fn reply_from_mini(fixture: &Machines, record: &Path, mut response: Value) {
    let welcome: Value = serde_json::from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/welcome.json"
    ))
    .unwrap();
    response["id"] = "@ID@".into();
    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    executable(
        &remote_lf,
        &working.replacen(
            "#!/bin/sh\n",
            &format!(
                r#"#!/bin/sh
case "$*" in *'server connect'*)
cat <<'WELCOME'
{welcome}
WELCOME
read -r hello; read -r request
printf '%s\n%s\n' "$hello" "$request" > '{input}'
id=$(printf '%s' "$request" | sed 's/^{{"type":"request","id":"\([^"]*\)".*/\1/')
sed "s/@ID@/$id/" <<'ANSWER'
{response}
ANSWER
exit 0;; esac
"#,
                input = record.join("input").display(),
            ),
            1,
        ),
    );
}

/// What a stood-in entry read: the hello, then the request.
fn entry_input(record: &Path) -> (Value, Value) {
    let input = fs::read_to_string(record.join("input")).unwrap();
    let mut lines = input
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    (lines.next().unwrap(), lines.next().unwrap())
}

fn run_pool_task(
    fixture: &Machines,
    plan: &SharedPlan,
    task: &loopflow_model::durable::TaskId,
    args: &[&str],
) -> Output {
    fixture
        .command(&["-b", "task", "run", task.as_str()])
        .args(args)
        .current_dir(&plan.local_path)
        .output()
        .unwrap()
}

fn mini_task_status(
    fixture: &Machines,
    plan: &SharedPlan,
    task: &loopflow_model::durable::TaskId,
) -> Value {
    let output = mini_command(fixture, &["task", "status", task.as_str(), "--json"])
        .current_dir(&plan.remote_path)
        .output()
        .unwrap();
    assert_success(&output);
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn pooled_tasks_run_from_base_release_failed_launches_and_honor_slots() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let graph = ".lf/graphs/coverage.yaml";
    let config = ".lf/config.yaml";
    fs::create_dir_all(plan.local_path.join(".lf/graphs")).unwrap();
    let publish = |message| {
        git(&plan.local_path, &["add", graph, config]);
        git(&plan.local_path, &["commit", "-qm", message]);
        git(&plan.local_path, &["push", "-q", "origin", "main"]);
        git(&plan.local_path, &["rev-parse", "HEAD"])
    };
    let retired = "- loop: plan\n";
    fs::write(plan.local_path.join(graph), retired).unwrap();
    fs::write(plan.local_path.join(config), "graph: stale\n").unwrap();
    let stale = publish("Old Machine checkout");
    git(&plan.remote_path, &["fetch", "-q", "origin", "main"]);
    git(&plan.remote_path, &["reset", "--hard", &stale]);
    fs::write(plan.local_path.join(graph), "- cmd: graph show coverage\n").unwrap();
    fs::write(plan.local_path.join(config), "graph: coverage\n").unwrap();
    let current = publish("Current Task definitions");

    let (first, second, third) = (plan.local_task(), plan.local_task(), plan.local_task());
    plan.exchange();
    assert_success(&fixture.run(&["machine", "pool", "add", "minis"]));
    assert_success(&fixture.run(&[
        "machine",
        "add",
        "mini",
        "--pool",
        "minis",
        "--slots",
        "2",
        "--expires-at",
        "2099-01-01T00:00:00Z",
    ]));
    assert_success(&fixture.run(&["machine", "add", "mini", "--cost-usd", "5"]));
    let list = || fixture.json(&["machine", "pool", "list", "--json"])[0]["machines"][0].clone();
    assert_eq!(
        list()["ownership"],
        serde_json::json!({
            "pool": "minis", "slots": 2, "expires_at": "2099-01-01T00:00:00Z", "cost_usd": "5.00"
        })
    );

    let _mini = served_mini(&fixture);
    let run = |task, args: &[&str]| run_pool_task(&fixture, &plan, task, args);
    let failed = run(&first, &["nonexistent", "--pool", "minis"]);
    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        stderr.contains("nonexistent") && stderr.contains("now unowned"),
        "{stderr}"
    );
    let free = fixture.run(&["pool", "list"]);
    assert_success(&free);
    assert!(
        String::from_utf8_lossy(&free.stdout).contains("0/2 slots · free"),
        "{free:?}"
    );
    let status = fixture
        .command(&["task", "status", first.as_str(), "--json"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&status);
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status.get("runs_on"), Some(&Value::Null), "{status}");
    assert_success(&run(&first, &["coverage", "--pool", "minis"]));
    assert_eq!(list()["tasks"], serde_json::json!([first]));
    assert_success(&run(&second, &["--pool", "minis"]));
    assert_eq!(list()["tasks"].as_array().unwrap().len(), 2);
    let full = run(&third, &["coverage", "--pool", "minis"]);
    assert!(!full.status.success(), "{full:?}");
    let stderr = String::from_utf8_lossy(&full.stderr);
    assert!(
        stderr.contains("pool minis has no free machine: mini holds") && stderr.contains("(2/2)"),
        "{stderr}"
    );

    let offline = fixture.root.path().join("bin/ssh.offline");
    fs::write(&offline, []).unwrap();
    assert_success(&fixture.run(&["pool", "slots", "mini", "3"]));
    fs::remove_file(offline).unwrap();
    assert_eq!(
        list()["ownership"],
        serde_json::json!({
            "pool": "minis", "slots": 3, "expires_at": "2099-01-01T00:00:00Z", "cost_usd": "5.00"
        })
    );
    assert_success(
        &fixture
            .command(&[
                "--work",
                third.as_str(),
                "config",
                "set",
                "machine.capacity",
                "minis",
            ])
            .current_dir(&plan.local_path)
            .output()
            .unwrap(),
    );
    assert_success(&run(&third, &["coverage"]));
    assert_eq!(list()["tasks"].as_array().unwrap().len(), 3);

    for task in [&first, &second, &third] {
        let status = mini_task_status(&fixture, &plan, task);
        assert_eq!(status["graph"]["name"], "coverage", "{status}");
        let checkout = plan.remote.task(task).unwrap().unwrap().worktree.unwrap();
        assert_eq!(git(&checkout, &["rev-parse", "HEAD"]), current);
    }
    assert_eq!(git(&plan.remote_path, &["rev-parse", "HEAD"]), stale);
    assert_eq!(
        fs::read_to_string(plan.remote_path.join(graph)).unwrap(),
        retired
    );
}

#[test]
fn pooled_tasks_reach_the_hub_before_launch() {
    use loopflow_execution::machine::{client::Connection, wire::ServerOperation};
    use loopflow_execution::{ops::plan_hub, store::machines};

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let graph = ".lf/graphs/coverage.yaml";
    fs::create_dir_all(plan.local_path.join(".lf/graphs")).unwrap();
    fs::write(plan.local_path.join(graph), "- cmd: graph show coverage\n").unwrap();
    git(&plan.local_path, &["add", graph]);
    git(&plan.local_path, &["commit", "-qm", "Add coverage graph"]);
    git(&plan.local_path, &["push", "-q", "origin", "main"]);
    assert_success(&fixture.run(&["pool", "add", "lab"]));
    assert_success(&fixture.run(&["machine", "add", "mini", "--pool", "lab"]));
    let task = plan.local_task();

    let _mini = served_mini(&fixture);
    let (_laptop, socket) = served(&fixture);
    // Load the local hub first, then select mini without waking the background
    // exchange. The launch must ask for an exchange instead of waiting for one.
    Connection::open_at(Path::new(&socket))
        .unwrap()
        .request(ServerOperation::PlanSync {
            directory: Some(plan.local_path.clone()),
        })
        .unwrap();
    let mini = machines::local_machine(&plan.remote).unwrap().id;
    plan_hub::set_hub(&plan.local, Some(&mini)).unwrap();
    assert!(plan.remote.task(&task).unwrap().is_none());

    assert_success(&run_pool_task(
        &fixture,
        &plan,
        &task,
        &["coverage", "--pool", "lab"],
    ));
    let detail = mini_task_status(&fixture, &plan, &task);
    assert_eq!(detail["graph"]["name"], "coverage", "{detail}");
}

#[test]
fn pooled_tasks_restore_a_local_claim_when_the_launch_never_arrived() {
    use loopflow_execution::store::{machines, ownership};

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let task = plan.local_task();
    let laptop = machines::local_machine(&plan.local).unwrap().id;
    ownership::claim_task(&plan.local, &task).unwrap();
    plan.exchange();
    let owner = |store| {
        ownership::task_ownership(store, &task)
            .unwrap()
            .owner
            .unwrap()
    };
    assert_eq!(owner(&plan.remote).machine.id.as_ref(), Some(&laptop));
    assert_success(&fixture.run(&["pool", "add", "lab"]));
    assert_success(&fixture.run(&["machine", "add", "mini", "--pool", "lab"]));
    let _mini = served_mini(&fixture);

    let failed = run_pool_task(&fixture, &plan, &task, &["nonexistent", "--pool", "lab"]);
    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("ownership restored here"), "{stderr}");
    assert_eq!(owner(&plan.local).machine.id.as_ref(), Some(&laptop));
    assert_eq!(
        fixture.json(&["pool", "list", "--json"])[0]["machines"][0]["tasks"],
        serde_json::json!([])
    );
    plan.exchange();
    assert_eq!(owner(&plan.remote).machine.id.as_ref(), Some(&laptop));
}

#[test]
fn a_placed_task_releases_only_when_the_owner_confirms_nothing_started() {
    use loopflow_execution::store::{machines, ownership};

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let task = plan.local_task();
    plan.exchange();
    assert_success(&fixture.run(&["pool", "add", "lab"]));
    assert_success(&fixture.run(&["machine", "add", "mini", "--pool", "lab"]));
    let _mini = served_mini(&fixture);
    // Both an idle Task and a Task missing from mini's plan free the slot.
    for task in [&task, &plan.local_task()] {
        let failed = run_pool_task(&fixture, &plan, task, &["nonexistent", "--pool", "lab"]);
        assert!(!failed.status.success(), "{failed:?}");
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(stderr.contains("now unowned"), "{stderr}");
        assert!(ownership::task_ownership(&plan.local, task)
            .unwrap()
            .owner
            .is_none());
        assert_eq!(
            fixture.json(&["pool", "list", "--json"])[0]["machines"][0]["tasks"],
            serde_json::json!([])
        );
    }

    // A failed step after the Graph was taken up leaves the claim in place.
    let graphs = plan.local_path.join(".lf/graphs");
    fs::create_dir_all(&graphs).unwrap();
    fs::write(
        graphs.join("fails.yaml"),
        "- cmd: graph show no-such-graph\n",
    )
    .unwrap();
    git(&plan.local_path, &["add", ".lf/graphs/fails.yaml"]);
    git(
        &plan.local_path,
        &["commit", "-qm", "Fail after the graph starts"],
    );
    git(&plan.local_path, &["push", "-q", "origin", "main"]);
    plan.exchange();
    let failed = run_pool_task(&fixture, &plan, &task, &["fails", "--pool", "lab"]);
    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        stderr.contains("Flow \"no-such-graph\" was not found"),
        "{stderr}"
    );
    let detail = mini_task_status(&fixture, &plan, &task);
    assert_eq!(detail["graph"]["name"], "fails", "{detail}");
    assert_eq!(detail["graph"]["position"]["running"], false, "{detail}");
    let mini = machines::local_machine(&plan.remote).unwrap().id;
    let owner = ownership::task_ownership(&plan.local, &task)
        .unwrap()
        .owner
        .unwrap();
    assert_eq!(owner.machine.id, Some(mini));
    assert_eq!(
        fixture.json(&["pool", "list", "--json"])[0]["machines"][0]["tasks"],
        serde_json::json!([task])
    );
}

#[test]
fn a_placed_task_retries_on_its_owner_after_the_launch_connection_breaks() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let task = plan.local_task();
    plan.exchange();
    assert_success(&fixture.run(&["pool", "add", "lab"]));
    let route = "ssh://worker@mini.example.invalid:2222";
    assert_success(&fixture.run(&["machine", "add", route, "--label", "mini", "--pool", "lab"]));
    let ssh = fixture.root.path().join("bin/ssh");
    let working = fs::read_to_string(&ssh).unwrap();
    executable(
        &ssh,
        "#!/bin/sh\necho 'connect: Connection refused' >&2\nexit 255\n",
    );
    let run = |placement: &[&str]| {
        let mut args = vec!["task", "run", task.as_str()];
        args.extend(placement);
        fixture
            .command(&args)
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let failed = run(&["--pool", "lab"]);
    assert!(!failed.status.success());
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        stderr.contains(&format!("ssh -o ControlPath=none -- '{route}'")),
        "{stderr}"
    );
    let owner = loopflow_execution::store::ownership::task_ownership(&plan.local, &task).unwrap();
    assert_eq!(owner.log.len(), 1);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    assert_eq!(owner.log[0].machine_id.as_ref(), Some(&mini));

    let unreachable = run(&["--rent", "modal"]);
    assert!(!unreachable.status.success());
    assert!(
        String::from_utf8_lossy(&unreachable.stderr).contains("could not read"),
        "{unreachable:?}"
    );

    executable(&ssh, &working);
    let record = fixture.root.path().join("entry");
    fs::create_dir(&record).unwrap();
    let mut detail: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/dto/task_detail.json")).unwrap();
    detail["task"]["id"] = task.to_string().into();
    answering_entry(&fixture, &record, &detail);
    assert_success(&run(&["--rent", "modal"]));
    let (_, request) = entry_input(&record);
    assert_eq!(request["operation"]["kind"], "task.status");
    assert_eq!(request["operation"]["issue"], task.as_str());
    assert_eq!(
        loopflow_execution::store::ownership::task_ownership(&plan.local, &task).unwrap(),
        owner
    );
}

#[test]
fn a_hold_for_a_task_mini_runs_is_answered_by_minis_server() {
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let _mini = served_mini(&fixture);
    let remote = fixture.root.path().join("remote");
    let record = fixture.root.path().join("ssh-record");
    fs::create_dir_all(&record).unwrap();
    executable(
        &fixture.root.path().join("bin/ssh"),
        &format!(
            r#"#!/bin/sh
for arg in "$@"; do remote_command="$arg"; done
printf '%s\n' "$remote_command" >> '{record}/commands'
cd '{remote}' || exit 1
tee -a '{record}/input' | env -i HOME='{remote}' PATH=/usr/bin:/bin bash -c "$remote_command"
"#,
            record = record.display(),
            remote = remote.display(),
        ),
    );
    let held = fixture.json(&["task", "auto", "off", task.as_str(), "--json"]);
    assert_eq!(
        held,
        serde_json::json!({"issue": plan.remote.task(&task).unwrap().unwrap().identifier, "was_on": false})
    );

    let commands = fs::read_to_string(record.join("commands")).unwrap();
    assert!(
        commands
            .lines()
            .any(|line| line == "exec 'lf' 'server' 'connect'"),
        "{commands}"
    );
    assert!(!commands.contains("auto"), "{commands}");
    let (hello, request) = entry_input(&record);
    assert_eq!(hello["client"]["kind"], "machine");
    assert_eq!(request["sender"]["repository"], plan.repository.as_str());
    assert_eq!(request["operation"]["kind"], "task.auto.off");
    assert_eq!(request["operation"]["issue"], task.as_str());
}

/// `lf task status --subscribe` for a Task mini runs prints the readings of
/// mini's server, over the same pipe a write takes.
#[test]
fn a_status_subscription_for_a_task_mini_runs_reads_minis_server() {
    use std::io::BufRead;
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let _mini = served_mini(&fixture);
    let remote = fixture.root.path().join("remote");
    let record = fixture.root.path().join("ssh-record");
    fs::create_dir_all(&record).unwrap();
    executable(
        &fixture.root.path().join("bin/ssh"),
        &format!(
            r#"#!/bin/sh
for arg in "$@"; do remote_command="$arg"; done
printf '%s\n' "$remote_command" >> '{record}/commands'
cd '{remote}' || exit 1
exec env -i HOME='{remote}' PATH=/usr/bin:/bin bash -c "$remote_command"
"#,
            record = record.display(),
            remote = remote.display(),
        ),
    );
    let mut watching = Child(
        fixture
            .command(&[
                "task",
                "status",
                task.as_str(),
                "--subscribe",
                "--select",
                "task.id,task.runs_on.machine.id,reading.kind",
            ])
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    std::io::BufReader::new(watching.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let frame: Value = serde_json::from_str(&line).unwrap();
    let owner = plan.remote.saved_local_machine().unwrap().id;
    assert_eq!(
        frame["body"],
        serde_json::json!({
            "task": {"id": task.as_str(), "runs_on": {"machine": {"id": owner.as_str()}}},
            "reading": {"kind": "owner"}
        }),
        "{frame}"
    );
    // Its stdin is closed, so it ends after that first reading, as a local one does.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let status = loop {
        if let Some(status) = watching.0.try_wait().unwrap() {
            break status;
        }
        assert!(std::time::Instant::now() < deadline, "still subscribed");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(status.success(), "{status}");
    let commands = fs::read_to_string(record.join("commands")).unwrap();
    assert!(
        commands
            .lines()
            .any(|line| line == "exec 'lf' 'server' 'connect'"),
        "{commands}"
    );
    assert!(!commands.contains("status"), "{commands}");
}

/// Wave placement chooses where a new run starts. Status and direction
/// stay here until a Machine has claimed this Task.
#[test]
fn a_status_read_and_steer_for_unowned_work_ignore_wave_placement() {
    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    let task = plan.local_task();
    let run = |args: &[&str]| {
        let output = fixture
            .command(args)
            .current_dir(&plan.local_path)
            .output()
            .unwrap();
        assert_success(&output);
        output.stdout
    };
    run(&["--wave", "owners", "set", "machine", "mini"]);
    let dialed = fixture.root.path().join("dialed");
    executable(
        &fixture.root.path().join("bin/ssh"),
        &format!("#!/bin/sh\ntouch '{}'\nexit 255\n", dialed.display()),
    );
    let status: Value =
        serde_json::from_slice(&run(&["task", "status", task.as_str(), "--json"])).unwrap();
    assert_eq!(status["reading"]["kind"], "here");
    assert_eq!(status["lifecycle"], "unstarted");
    assert!(status["runs_on"].is_null());
    let scoped: Value =
        serde_json::from_slice(&run(&["--task", task.as_str(), "task", "status", "--json"]))
            .unwrap();
    assert_eq!(scoped["task"]["id"], status["task"]["id"]);
    assert_eq!(scoped["reading"]["kind"], "here");
    let receipt: Value =
        serde_json::from_slice(&run(&["steer", task.as_str(), "Check timeout", "--json"])).unwrap();
    assert_eq!(receipt["delivery"]["reached"], "owner");
    assert!(receipt["delivery"]["runs_on"].is_null());
    assert!(receipt["delivery"]["sentence"]
        .as_str()
        .unwrap()
        .contains("nothing reads it"));
    assert!(!dialed.exists());
}

/// A one-shot `lf task status` for a Task mini runs is mini's reading: a
/// rename there shows before the laptop's planning copy hears of it.
#[test]
fn a_status_read_for_a_task_mini_runs_shows_a_rename_made_there() {
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    plan.link_tracker_on_laptop(&task);
    let current = plan.remote.task(&task).unwrap().unwrap();
    plan.remote
        .edit_task(
            &task,
            current.revision,
            &loopflow_execution::work::task::TaskUpdate {
                title: Some("Renamed on mini".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let _mini = served_mini(&fixture);
    let remote = fixture.root.path().join("remote");
    let record = fixture.root.path().join("ssh-record");
    fs::create_dir_all(&record).unwrap();
    executable(
        &fixture.root.path().join("bin/ssh"),
        &format!(
            r#"#!/bin/sh
for arg in "$@"; do remote_command="$arg"; done
printf '%s\n' "$remote_command" >> '{record}/commands'
cd '{remote}' || exit 1
exec env -i HOME='{remote}' PATH=/usr/bin:/bin bash -c "$remote_command"
"#,
            record = record.display(),
            remote = remote.display(),
        ),
    );
    let status = |args: &[&str]| {
        let mut argv = vec!["task", "status", task.as_str()];
        argv.extend(args);
        let output = fixture
            .command(&argv)
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };

    let json: Value =
        serde_json::from_str(&status(&["--json", "--select", "task.title,reading"])).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"task": {"title": "Renamed on mini"}, "reading": {"kind": "owner"}})
    );
    let human = status(&[]);
    assert!(human.starts_with("Renamed on mini · "), "{human}");
    assert!(human.contains("Runs on mini"), "{human}");

    let commands = fs::read_to_string(record.join("commands")).unwrap();
    assert_eq!(
        commands
            .lines()
            .filter(|line| *line == "exec 'lf' 'server' 'connect'")
            .count(),
        2,
        "{commands}"
    );
    assert_eq!(
        plan.local.task(&task).unwrap().unwrap().title,
        "Ownership demo"
    );
}

/// A Task mini runs, read on a laptop that cannot ask mini, says where it
/// runs and why mini was not read, and offers nothing to run here.
#[test]
fn a_status_read_mini_cannot_answer_says_where_the_task_runs_and_why() {
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let owner = plan.remote.saved_local_machine().unwrap().id;
    let flags = fixture.root.path().join("flags");
    hub_ssh(&fixture, &flags);
    fs::write(flags.join("down"), "").unwrap();
    let run = |argv: &[&str]| {
        let output = fixture
            .command(argv)
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_success(&output);
        String::from_utf8(output.stdout).unwrap()
    };
    let status = || -> Value {
        serde_json::from_str(&run(&["task", "status", task.as_str(), "--json"])).unwrap()
    };

    let offline = status();
    assert_eq!(offline["reading"]["kind"], "unobserved", "{offline}");
    assert!(
        offline["reading"]["reason"]
            .as_str()
            .unwrap()
            .contains("unreachable"),
        "{offline}"
    );
    assert_eq!(offline["runs_on"]["machine"]["id"], owner.as_str());
    assert_eq!(offline["lifecycle"], Value::Null, "{offline}");
    assert_eq!(offline["next"], Value::Null, "{offline}");
    assert_eq!(offline["graph"], Value::Null, "{offline}");
    let reason = offline["reason"].as_str().unwrap();
    assert!(reason.starts_with("Runs on mini since "), "{reason}");
    assert!(
        reason.ends_with(", so its Graph and Sessions are not read here"),
        "{reason}"
    );
    let human = run(&["task", "status", task.as_str()]);
    assert!(
        human.contains("so its Graph and Sessions are not read here"),
        "{human}"
    );

    // A sibling that never registered mini reads the same way, without SSH.
    fs::remove_file(flags.join("down")).unwrap();
    forget_mini_route(&fixture, &owner);
    let sibling = status();
    assert_eq!(
        sibling["reading"]["reason"],
        format!("machine {owner} is not added; run `lf machine add {owner}` first"),
        "{sibling}"
    );
    assert_eq!(sibling["runs_on"]["machine"]["id"], owner.as_str());
    assert_eq!(sibling["next"], Value::Null);

    let tasks: Value = serde_json::from_str(&run(&["task", "list", "--json"])).unwrap();
    let listed = tasks
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task"]["id"] == task.as_str())
        .unwrap();
    assert_eq!(listed["runs_on"]["machine"]["id"], owner.as_str());
    assert_eq!(listed["section"], "working", "{listed}");
    assert_eq!(listed["execution"], Value::Null, "{listed}");
    assert_eq!(listed["lifecycle"], Value::Null, "{listed}");
    let unstarted: Vec<Value> =
        serde_json::from_str(&run(&["task", "list", "--state", "unstarted", "--json"])).unwrap();
    assert!(!unstarted
        .iter()
        .any(|row| row["task"]["id"] == task.as_str()));
    let list = run(&["task", "list"]);
    assert!(
        list.contains(&format!("Runs on {} since ", owner.as_str())),
        "{list}"
    );

    plan.local
        .abandon(
            &loopflow_model::durable::WorkRef::Task(task.clone()),
            "Finished elsewhere",
        )
        .unwrap();
    let terminal = status();
    assert_eq!(terminal["reading"]["kind"], "unobserved", "{terminal}");
    assert_eq!(terminal["lifecycle"], "abandoned", "{terminal}");
    let human = run(&["task", "status", task.as_str()]);
    assert!(
        human.contains("abandoned") && !human.contains("Runs on "),
        "{human}"
    );
}

#[test]
fn cross_machine_steer_reaches_the_owner_and_never_replays_a_lost_reply() {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::Operation;
    use loopflow_execution::{
        engine::{Error, ErrorCode},
        machine::client::Connection,
    };
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    plan.link_tracker_on_laptop(&task);
    let _mini = served_mini(&fixture);
    let flags = fixture.root.path().join("flags");
    hub_ssh(&fixture, &flags);
    let send = |message: &str| {
        fixture
            .command(&["steer", task.as_str(), message, "--json"])
            .current_dir(&plan.local_path)
            .output()
            .unwrap()
    };
    let output = send("Use the existing parser");
    assert_success(&output);
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(receipt["delivery"]["reached"], "owner");
    assert_eq!(receipt["delivery"]["runs_on"]["label"], "mini");
    assert!(receipt["delivery"]["sentence"]
        .as_str()
        .unwrap()
        .contains("nothing reads it"));
    assert!(plan
        .remote
        .task_steers(&task)
        .unwrap()
        .iter()
        .any(|s| s.id.as_str() == receipt["steer_id"].as_str().unwrap()));
    let (_server, socket) = served(&fixture);
    fs::write(flags.join("drop-steer"), "").unwrap();
    let error = Connection::open_at(Path::new(&socket))
        .unwrap()
        .request(Operation::Write(Write::TaskSteer {
            directory: plan.local_path.clone(),
            issue: task.to_string(),
            message: "Keep the saved parser".into(),
        }))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(error.code, ErrorCode::OutcomeUnknown, "{error}");
    assert_eq!(
        plan.remote
            .task_steers(&task)
            .unwrap()
            .iter()
            .filter(|s| s.text.contains("Keep the saved parser"))
            .count(),
        1
    );
    assert!(!plan
        .local
        .task_steers(&task)
        .unwrap()
        .iter()
        .any(|s| s.text.contains("parser")));
}

#[test]
fn cross_machine_steer_validates_before_ssh_and_keeps_the_owners_refusal() {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::Operation;
    use loopflow_execution::{
        engine::{Error, ErrorCode},
        machine::client::Connection,
    };

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let record = fixture.root.path().join("entry");
    fs::create_dir_all(&record).unwrap();
    let refusal: Value = serde_json::from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/not_found.json"
    ))
    .unwrap();
    reply_from_mini(&fixture, &record, refusal.clone());
    let (_server, socket) = served(&fixture);
    let send = |message: &str| {
        Connection::open_at(Path::new(&socket))
            .unwrap()
            .request(Operation::Write(Write::TaskSteer {
                directory: plan.local_path.clone(),
                issue: task.to_string(),
                message: message.into(),
            }))
            .unwrap_err()
            .downcast::<Error>()
            .unwrap()
    };
    let ssh = fixture.root.path().join("bin/ssh");
    let original = fs::read_to_string(&ssh).unwrap();
    let dialed = record.join("dialed");
    executable(
        &ssh,
        &original.replacen(
            "#!/bin/sh",
            &format!("#!/bin/sh\ntouch '{}'", dialed.display()),
            1,
        ),
    );
    assert_eq!(send("   ").code, ErrorCode::Invalid);
    assert!(!dialed.exists());
    let error = send("Check the parser");
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.data, Some(refusal["data"].clone()));
    assert!(plan.local.task_steers(&task).unwrap().is_empty());
}

#[test]
fn cross_machine_steer_returns_the_carrier_acknowledgement_or_here() {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let owner = plan.remote.saved_local_machine().unwrap().id;
    assert_success(&fixture.run(&["machine", "hub", "mini"]));
    let (_server, socket) = served(&fixture);
    let flags = fixture.root.path().join("flags");
    hub_ssh(&fixture, &flags);
    fs::write(flags.join("down"), "").unwrap();
    let receipt = Connection::open_at(Path::new(&socket))
        .unwrap()
        .request(Operation::Write(Write::TaskSteer {
            directory: plan.local_path.clone(),
            issue: task.to_string(),
            message: "Check the fallback".into(),
        }))
        .unwrap()
        .result;
    assert_eq!(receipt["delivery"]["reached"], "here", "{receipt}");
    assert_eq!(receipt["delivery"]["runs_on"]["id"], owner.as_str());
    assert!(
        receipt["delivery"]["sentence"]
            .as_str()
            .unwrap()
            .contains("unreachable"),
        "{receipt}"
    );
    assert_success(&fixture.run(&["machine", "hub", "--clear"]));
    forget_mini_route(&fixture, &owner);
    let steer = |message: &str| {
        let output = fixture
            .command(&["steer", task.as_str(), message, "--json"])
            .current_dir(&plan.local_path)
            .output()
            .unwrap();
        assert_success(&output);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let receipt = steer("Sent by a sibling");
    assert_eq!(receipt["delivery"]["reached"], "here", "{receipt}");
    assert_eq!(receipt["delivery"]["runs_on"]["id"], owner.as_str());
    assert!(receipt["delivery"]["sentence"]
        .as_str()
        .unwrap()
        .contains("is not added"));
    let receipt = steer("Keep for later");
    assert_eq!(receipt["delivery"]["reached"], "here", "{receipt}");
    assert!(plan
        .local
        .task_steers(&task)
        .unwrap()
        .iter()
        .any(|s| s.id.as_str() == receipt["steer_id"].as_str().unwrap()));
}

fn forget_mini_route(fixture: &Machines, owner: &loopflow_model::durable::MachineId) {
    assert_success(&fixture.run(&["machine", "remove", "mini"]));
    let config = fixture.root.path().join("local/config.yaml");
    loopflow_execution::config::files::update(&config, |document| {
        document["connections"]
            .as_mapping_mut()
            .unwrap()
            .remove(owner.as_str());
        Ok(())
    })
    .unwrap();
}

/// A served `task.status` for a Task mini runs, asked on the laptop's socket,
/// is mini's answer.
#[test]
fn a_served_status_for_a_task_mini_runs_is_minis_answer() {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    // Status follows the claim even when the person asking cannot write ownership.
    git(
        &plan.local_path,
        &["config", "user.email", "reader@example.test"],
    );
    plan.link_tracker_on_laptop(&task);
    let mut answer: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/dto/task_detail.json")).unwrap();
    answer["parent"]["identifier"] = "LOO-1".into();
    let mut child = answer["task"].clone();
    for key in ["lifecycle", "reason", "position", "pr", "next", "runs_on"] {
        child[key] = answer[key].clone();
    }
    answer["children"] = serde_json::json!([child]);
    answer["children"][0]["identifier"] = "LOO-3".into();
    let record = fixture.root.path().join("entry");
    fs::create_dir_all(&record).unwrap();
    answering_entry(&fixture, &record, &answer);

    let (server, socket) = served(&fixture);
    let mut connection = Connection::open_at(Path::new(&socket)).unwrap();
    connection
        .set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    let read = connection
        .request(Operation::Read(Read::TaskStatus {
            directory: plan.local_path.clone(),
            issue: task.to_string(),
        }))
        .unwrap()
        .result;
    drop(server);

    // Mini's reading, saying it is mini's and where the Task runs as the laptop names it.
    let output = fixture
        .command(&["task", "status", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&output);
    let text = String::from_utf8(output.stdout).unwrap();
    for line in [
        "At breakpoint after-demo.",
        "manual  Checkout conversation  closed",
    ] {
        assert!(text.contains(line), "{text}");
    }
    let mut expected = answer;
    expected["reading"] = serde_json::json!({"kind": "owner"});
    expected["runs_on"] = read["runs_on"].clone();
    assert_eq!(read, expected);
    assert_eq!(read["runs_on"]["machine"]["label"], "mini", "{read}");
    let (_, request) = entry_input(&record);
    assert_eq!(request["operation"]["issue"], task.as_str());
    assert_eq!(request["operation"]["kind"], "task.status");
    assert_eq!(request["sender"]["repository"], plan.repository.as_str());
}

/// A served `task.run` for a Task mini runs is mini's `task.run`: the laptop
/// starts nothing and returns mini's answer.
#[test]
fn a_served_run_for_a_task_mini_runs_starts_it_there() {
    use loopflow::lf::commands::write::Write as Mutation;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let mut running: Value = serde_json::from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/task_running.json"
    ))
    .unwrap();
    running["result"]["issue"] = task.as_str().into();
    let record = fixture.root.path().join("entry");
    fs::create_dir_all(&record).unwrap();
    answering_entry(&fixture, &record, &running["result"]);

    let (server, socket) = served(&fixture);
    let mut connection = Connection::open_at(Path::new(&socket)).unwrap();
    connection
        .set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    let started = connection
        .request(Operation::Write(Mutation::TaskRun {
            directory: plan.local_path.clone(),
            issue: task.to_string(),
            request: loopflow_execution::engine::task::TaskRunRequest {
                graph: None,
                from: None,
                agent: None,
                approve: false,
                at_arrival: None,
                decision: None,
                reason: None,
            },
        }))
        .unwrap()
        .result;
    drop(server);

    assert_eq!(started, running["result"]);
    let (_, request) = entry_input(&record);
    assert_eq!(request["operation"]["kind"], "task.run");
    assert_eq!(request["operation"]["issue"], task.as_str());
    assert_eq!(
        request["sender"]["selection"]["participant"], "Jack",
        "{request}"
    );
    assert_eq!(
        live_graph(&fixture.root.path().join("local/loopflow.db"), &task),
        None
    );
}

#[test]
fn an_lf_without_the_entry_names_its_version_and_update() {
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let ran = fixture.root.path().join("ran-locally");
    executable(
        &fixture.root.path().join("remote/.local/bin/lf"),
        &format!(
            r#"#!/bin/sh
case "$*" in
*"server connect"*) echo "error: unrecognized subcommand 'connect'" >&2; exit 2;;
esac
case "$1" in
--version) echo 'lf 0.15.2';;
machine) echo '{mini}';;
*) touch '{}';;
esac
"#,
            ran.display()
        ),
    );
    let output = fixture.run(&["task", "auto", "off", task.as_str(), "--json"]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("mini runs lf 0.15.2, which cannot take this operation; update it with `ssh -- 'mini' 'lf install'`"),
        "{error}"
    );
    assert!(!ran.exists());
}

#[test]
fn an_lf_that_dies_before_answering_says_so_and_what_it_printed() {
    let fixture = preview_machines();
    let (_plan, task) = task_on_mini(&fixture);
    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    executable(
        &remote_lf,
        &working.replacen(
            "exec ",
            "case \"$*\" in *\"server connect\"*) echo 'panicked at main.rs' >&2; exit 101;; esac\nexec ",
            1,
        ),
    );
    let output = fixture.run(&["task", "auto", "off", task.as_str(), "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains(
            "lf on mini exited with status 101 before answering; the destination said: panicked at main.rs; check `ssh mini lf server status`"
        ),
        "{error}"
    );
}

/// `lf task file`, `files` and `save` on the laptop reach mini's checkout,
/// never the one left on the laptop.
#[test]
fn task_file_commands_read_and_save_on_the_owning_machine() {
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let local = fixture.root.path().join("local");
    let stale = local.join("former checkout");
    fs::create_dir(&stale).unwrap();
    fs::write(stale.join("notes.txt"), "stale on the laptop\n").unwrap();
    fs::write(plan.remote_path.join("notes.txt"), "written on mini\n").unwrap();
    for (db, path) in [
        (
            &fixture.root.path().join("remote/store/loopflow.db"),
            &plan.remote_path,
        ),
        (&local.join("loopflow.db"), &stale),
    ] {
        rusqlite::Connection::open(db)
            .unwrap()
            .execute(
                "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,?2,(SELECT repository_id FROM tasks WHERE id=?1))",
                [task.as_str(), path.to_str().unwrap()],
            )
            .unwrap();
    }
    let _peer = served_mini(&fixture);
    let _ended = EndRecorded(vec![fixture.root.path().join("remote/store")]);

    let listed = fixture.run(&["task", "files", task.as_str()]);
    assert!(listed.status.success(), "{listed:?}");
    assert!(String::from_utf8_lossy(&listed.stdout)
        .lines()
        .any(|path| path == "notes.txt"));
    let read = fixture.run(&["task", "file", task.as_str(), "notes.txt", "--json"]);
    assert!(read.status.success(), "{read:?}");
    let read: Value = serde_json::from_slice(&read.stdout).unwrap();
    assert_eq!(read["content"], "written on mini\n");

    let mut save = fixture.command(&[
        "task",
        "save",
        task.as_str(),
        "notes.txt",
        "--revision",
        read["revision"].as_str().unwrap(),
    ]);
    let mut child = save
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"saved from the laptop\n")
        .unwrap();
    let saved = child.wait_with_output().unwrap();
    assert!(saved.status.success(), "{saved:?}");
    assert_eq!(
        fs::read_to_string(plan.remote_path.join("notes.txt")).unwrap(),
        "saved from the laptop\n"
    );
    assert_eq!(
        fs::read_to_string(stale.join("notes.txt")).unwrap(),
        "stale on the laptop\n"
    );
}

#[test]
fn an_unreachable_destination_names_the_ssh_check_not_its_server() {
    let fixture = preview_machines();
    let (_plan, task) = task_on_mini(&fixture);
    let remote_lf = fixture.root.path().join("remote/.local/bin/lf");
    let working = fs::read_to_string(&remote_lf).unwrap();
    executable(
        &remote_lf,
        &working.replacen(
            "exec ",
            "case \"$*\" in *\"server connect\"*) echo 'ssh: connect to host mini port 22: Connection refused' >&2; exit 255;; esac\nexec ",
            1,
        ),
    );
    let output = fixture.run(&["task", "auto", "off", task.as_str(), "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains(
            "unreachable: run `ssh -o ControlPath=none -- 'mini'` to check the address, network and SSH service; ssh: connect to host mini port 22: Connection refused"
        ),
        "{error}"
    );
    assert!(!error.contains("destination said"), "{error}");
    assert!(!error.contains("lf server status"), "{error}");
}

#[test]
fn a_served_resume_opens_the_session_on_your_session_machine_as_a_typed_operation() {
    use loopflow::lf::commands::write::Write as Mutation;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;

    let fixture = Machines::new();
    let machine = fixture.json(&["machine", "add", "mini", "--json"]);
    let repo = loopflow_test_support::TestRepo::new();
    let path = repo.path().canonicalize().unwrap();
    let identity = fixture
        .command(&["config", "repository"])
        .current_dir(&path)
        .output()
        .unwrap();
    assert_success(&identity);
    let repository = String::from_utf8(identity.stdout).unwrap();
    let set = fixture
        .command(&["set", "machine.session", "mini"])
        .current_dir(&path)
        .output()
        .unwrap();
    assert_success(&set);

    let mut record: Value = serde_json::from_str::<Vec<Value>>(include_str!(
        "../../../tests/fixtures/dto/sessions.json"
    ))
    .unwrap()
    .remove(0);
    record["workspace"]["machine_id"] = machine["id"].clone();
    let record_dir = fixture.root.path().join("entry");
    fs::create_dir_all(&record_dir).unwrap();
    answering_entry(&fixture, &record_dir, &record);

    let (_server, socket) = served(&fixture);
    let mut connection = Connection::open_at(Path::new(&socket)).unwrap();
    connection
        .set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    let opened = connection
        .request(Operation::Write(Mutation::SessionResume {
            directory: path.clone(),
            id: None,
            task: None,
            wave: None,
            agent: None,
        }))
        .unwrap()
        .result;

    let (_, request) = entry_input(&record_dir);
    assert_eq!(request["sender"]["repository"], repository.trim());
    assert_eq!(request["operation"]["kind"], "session.resume");
    let argv: Vec<&str> = opened["open_argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    assert_eq!(
        argv,
        [
            env!("CARGO_BIN_EXE_lf"),
            "open",
            "--machine",
            machine["id"].as_str().unwrap(),
            "--session",
            record["id"].as_str().unwrap(),
            "--here",
        ]
    );
    assert_eq!(opened["workspace"], record["workspace"]);
}

/// A served `session.new` or a resume naming a Session and its Task, for a
/// Task mini runs, is prepared on mini and read here under this Machine's Task.
#[test]
fn a_served_task_conversation_write_is_prepared_where_the_task_runs() {
    use loopflow::lf::commands::write::Write as Mutation;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;

    let answer: Value = serde_json::from_str::<Vec<Value>>(include_str!(
        "../../../tests/fixtures/dto/sessions.json"
    ))
    .unwrap()
    .remove(0);
    let session = answer["id"].as_str().unwrap().to_owned();
    for (kind, write) in [
        (
            "session.new",
            (|directory, task, id| Mutation::SessionNew {
                directory,
                request_id: "reset-on-mini".into(),
                id,
                task: Some(task),
                agent: None,
            }) as fn(std::path::PathBuf, String, String) -> Mutation,
        ),
        ("session.resume", |directory, task, id| {
            Mutation::SessionResume {
                directory,
                id: Some(id),
                task: Some(task),
                wave: None,
                agent: None,
            }
        }),
    ] {
        let fixture = preview_machines();
        let (plan, task) = task_on_mini(&fixture);
        let mut answer = answer.clone();
        answer["task_ids"] = serde_json::json!([task.as_str()]);
        answer["work"] = task.as_str().into();
        answer["workspace"]["task_id"] = task.as_str().into();
        answer["workspace"]["machine_id"] =
            loopflow_execution::store::machines::local_machine(&plan.remote)
                .unwrap()
                .id
                .as_str()
                .into();
        let record = fixture.root.path().join("entry");
        fs::create_dir_all(&record).unwrap();
        answering_entry(&fixture, &record, &answer);
        let (server, socket) = served(&fixture);
        let mut connection = Connection::open_at(Path::new(&socket)).unwrap();
        connection
            .set_read_timeout(Some(std::time::Duration::from_secs(20)))
            .unwrap();
        let opened = connection
            .request(Operation::Write(write(
                plan.local_path.clone(),
                task.to_string(),
                session.clone(),
            )))
            .unwrap()
            .result;
        drop(server);

        let (_, request) = entry_input(&record);
        assert_eq!(request["operation"]["kind"], kind);
        assert_eq!(request["operation"]["task"], task.as_str(), "{request}");
        assert_eq!(opened["task_ids"][0], task.as_str(), "{kind}: {opened}");
        assert_eq!(opened["work"], task.as_str(), "{kind}");
        assert_eq!(opened["workspace"]["task_id"], task.as_str(), "{kind}");
        let argv: Vec<&str> = opened["open_argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap())
            .collect();
        assert_eq!(argv[1..3], ["open", "--task"], "{kind}: {opened}");
        assert_eq!(
            argv[4..],
            ["--session", session.as_str(), "--here"],
            "{kind}"
        );
    }
}

/// The held terminal of `owner` under `home`, as the owner names its socket.
fn server_socket(home: &Path, name: &str) -> std::path::PathBuf {
    use sha2::Digest;
    let digest = hex::encode(sha2::Sha256::digest(
        home.canonicalize().unwrap().as_os_str().as_encoded_bytes(),
    ));
    // SAFETY: geteuid has no preconditions.
    let euid = unsafe { libc::geteuid() };
    std::path::PathBuf::from(format!("/tmp/lf-{euid}-{}/{name}.sock", &digest[..16]))
}

/// Watch held `terminal` through the server's entrance as a viewer without
/// input control until its stream shows `line`, returning everything it showed.
fn watch_for(home: &Path, terminal: &str, line: String) -> std::thread::JoinHandle<String> {
    use std::io::Read;
    let mut socket = std::os::unix::net::UnixStream::connect(server_socket(home, "held")).unwrap();
    socket
        .write_all(
            format!(
                "{}\n",
                serde_json::json!({"terminal": terminal, "revision": loopflow_execution::transport::registry::REVISION})
            )
            .as_bytes(),
        )
        .unwrap();
    let mut answer = Vec::new();
    let mut byte = [0];
    while socket.read(&mut byte).unwrap() == 1 && byte[0] != b'\n' {
        answer.push(byte[0]);
    }
    let answer: serde_json::Value = serde_json::from_slice(&answer).unwrap();
    assert_eq!(answer["answer"], "hosted", "{terminal}: {answer}");
    let request = serde_json::json!({"id":1,"kind":"attach","rows":24,"cols":80}).to_string();
    let mut frame = vec![0x11];
    frame.extend((request.len() as u32).to_be_bytes());
    frame.extend(request.as_bytes());
    socket.write_all(&frame).unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(1)))
        .unwrap();
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut shown = Vec::new();
        let mut buffer = Vec::new();
        let mut chunk = [0; 8192];
        while std::time::Instant::now() < deadline
            && !String::from_utf8_lossy(&shown).contains(&line)
        {
            match socket.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(error) => panic!("viewer read failed: {error}"),
            }
            // Frames: a tag, a big-endian length, the payload. 0x02 and 0x03
            // carry terminal bytes; 0x06 carries lf's own lines, such as a
            // departure notice.
            while buffer.len() >= 5 {
                let length = u32::from_be_bytes(buffer[1..5].try_into().unwrap()) as usize;
                if buffer.len() < 5 + length {
                    break;
                }
                if matches!(buffer[0], 0x02 | 0x03 | 0x06) {
                    shown.extend_from_slice(&buffer[5..5 + length]);
                }
                buffer.drain(..5 + length);
            }
        }
        String::from_utf8_lossy(&shown).into_owned()
    })
}

/// Ends what the fixture's homes recorded, also when an assertion fails.
struct EndRecorded(Vec<std::path::PathBuf>);

impl Drop for EndRecorded {
    fn drop(&mut self) {
        for home in &self.0 {
            loopflow_test_support::end_recorded_processes(
                home,
                Path::new(env!("CARGO_BIN_EXE_lf")),
            );
        }
    }
}

/// The laptop terminal showing the Task's conversation is told where it went
/// and how to open it there.
#[test]
fn the_terminal_showing_a_moved_task_says_how_to_open_it_on_mini() {
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let lf = env!("CARGO_BIN_EXE_lf");
    let local_home = fixture.root.path().join("local");
    let remote_home = fixture.root.path().join("remote/store");
    let path = format!(
        "{}:/usr/bin:/bin",
        fixture.root.path().join("bin").display()
    );
    let _laptop = loopflow_test_support::MachineServer::start_with_path(lf, &local_home, &path);
    let _mini = loopflow_test_support::MachineServer::start(lf, &remote_home);
    let _ended = EndRecorded(vec![local_home.clone(), remote_home]);
    let (task, worktree) = placed_task(&plan, "viewed-task");
    let identifier = plan.local.task(&task).unwrap().unwrap().identifier;
    // A stand-in Claude that waits on its terminal; it never asks about trust.
    fs::write(
        local_home.join(".claude.json"),
        serde_json::json!({"projects": {"/": {"hasTrustDialogAccepted": true}}}).to_string(),
    )
    .unwrap();
    executable(
        &fixture.root.path().join("bin/claude"),
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
printf '%s\n' "$*" > "$HOME/claude-args"
stty -echo < /dev/tty
printf 'ready\r\n'
read -r answer < /dev/tty
"#,
    );
    // Start the Task's conversation in a held terminal before moving it.
    let prepared = fixture
        .command(&[
            "-a",
            "claude",
            "resume",
            "--task",
            &identifier,
            "--prepare",
            "--json",
        ])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_success(&prepared);
    let prepared: serde_json::Value = serde_json::from_slice(&prepared.stdout).unwrap();
    let session = prepared["id"].as_str().unwrap();
    let started = loopflow_execution::machine::client::Connection::open_at(&server_socket(
        &local_home,
        "machine",
    ))
    .unwrap()
    .request(loopflow::server::wire::Operation::Server(
        loopflow::server::wire::ServerOperation::SessionOpen {
            session: session.into(),
            request: uuid::Uuid::new_v4().to_string(),
            rows: 24,
            cols: 80,
            work: None,
            machine: None,
            settings: None,
            placement: None,
        },
    ))
    .unwrap();
    let terminal = started.result["terminal_id"].as_str().unwrap().to_owned();
    let args = local_home.join("claude-args");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while fs::read_to_string(&args).map_or(true, |text| text.is_empty()) {
        assert!(
            std::time::Instant::now() < deadline,
            "Claude never started in {terminal}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let local_db = rusqlite::Connection::open(local_home.join("loopflow.db")).unwrap();
    let task_of: String = local_db
        .query_row(
            "SELECT task_id FROM agent_sessions WHERE held_terminal_id=?1 AND id=?2",
            [terminal.as_str(), session],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(task_of, task.as_str());
    // The transcript Claude would have written for the conversation lf named.
    let args = fs::read_to_string(&args).unwrap();
    let words: Vec<&str> = args.split_whitespace().collect();
    let thread = words
        .windows(2)
        .find(|pair| matches!(pair[0], "--session-id" | "--resume"))
        .map(|pair| pair[1])
        .unwrap_or_else(|| panic!("no conversation id in Claude's arguments: {args}"));
    let project = local_home
        .join(".claude/projects")
        .join(claude_project(&worktree));
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join(format!("{thread}.jsonl")),
        format!(
            "{{\"type\":\"user\",\"sessionId\":\"{thread}\",\"cwd\":\"{}\",\"message\":{{\"role\":\"user\",\"content\":\"keep going\"}}}}\n",
            worktree.display()
        ),
    )
    .unwrap();
    let notice = format!("This conversation moved to mini: lf resume --task {identifier}");
    let viewer = watch_for(&local_home, &terminal, notice.clone());

    let moved = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    let shown = viewer.join().unwrap();

    assert_success(&moved);
    assert!(shown.contains(&notice), "{notice:?} missing from:\n{shown}");
}

#[test]
fn ending_a_rental_its_provider_terminated_settles_and_leaves_the_default_listings() {
    use loopflow_execution::rental::{RentalId, RentalState};
    use loopflow_execution::store::{machines, open_sqlite};
    use serde_json::json;

    let fixture = preview_machines();
    let root = fixture.root.path();
    assert_success(&fixture.run(&[
        "ondemand",
        "add",
        "modal",
        "--provider",
        "modal",
        "--vcpus",
        "2",
        "--memory-gb",
        "4",
        "--max",
        "1",
        "--max-usd-per-hour",
        "1.00",
    ]));
    let local = open_sqlite(&root.join("local/loopflow.db")).unwrap();
    let pod = open_sqlite(&root.join("remote/store/loopflow.db")).unwrap();
    let origin = machines::local_machine(&pod).unwrap().id;
    drop(pod);
    let rental = RentalId::new();
    let created = chrono::Utc::now().timestamp() - 3600;
    local
        .conn
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO rentals(id,ondemand,provider,provider_name,provider_id,by_hand,hardware,
            usd_per_hour,cap_usd,deadline,state,created_at,machine_id)
         VALUES(?1,'modal','modal',?1,'sb-fixture',1,
            '{\"vcpus\":2,\"memory_gb\":4,\"disk_gb\":8,\"spot\":false,\"modal_sizing\":\"burst\"}',
            '0.24','1.00',?3,'running',?4,?2)",
            rusqlite::params![
                rental.as_str(),
                origin.as_str(),
                created + 4 * 3600,
                created
            ],
        )
        .unwrap();

    // Modal terminated the sandbox: SSH reaches nothing and the provider knows no such sandbox.
    fs::rename(root.join("remote"), root.join("unreachable")).unwrap();
    executable(
        &root.join("bin/uv"),
        "#!/bin/sh\ncat >/dev/null\nprintf 'null\\n'\n",
    );
    let ended = fixture
        .command(&["machine", "end", "mini"])
        .env("MODAL_TOKEN_ID", "fixture")
        .env("MODAL_TOKEN_SECRET", "fixture")
        .output()
        .unwrap();
    assert_success(&ended);
    let said = String::from_utf8_lossy(&ended.stdout);
    assert!(
        said.contains("mini was already gone (ended; ceiling estimate $0.24"),
        "{said}"
    );
    assert_eq!(local.rental(&rental).unwrap().state, RentalState::Ended);

    // The Machine list only shows the local hub; the ended rental's label still resolves.
    let listed = fixture.json(&["machine", "list", "--json"]);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["route"], "local");
    assert_eq!(listed[0]["hub"], true);
    assert_eq!(fixture.json(&["machine", "status", "--json"]), json!([]));
    let listed = fixture.command(&["machine", "list"]).output().unwrap();
    assert_success(&listed);
    assert!(String::from_utf8_lossy(&listed.stdout).ends_with("  hub\n"));
    assert_eq!(
        fixture.json(&["machine", "list", "mini", "--json"])[0]["label"],
        "mini"
    );
    assert_eq!(
        fixture.json(&["machine", "status", "mini", "--json"])[0]["state"],
        "ended_rental"
    );
    let ondemands = fixture.json(&["ondemand", "list", "--json"]);
    let rentals = &ondemands[0]["rentals"];
    assert_eq!(rentals[0]["machine"], "mini", "{ondemands}");
    assert_eq!(rentals[0]["state"], "ended");
}

#[test]
fn scratch_notes_seed_a_rental_and_are_copied_before_give_back() {
    use loopflow_execution::rental::{RentalId, RentalState};
    use loopflow_execution::store::{machines, ownership};

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    fs::create_dir_all(plan.local_path.join(".lf/graphs")).unwrap();
    fs::write(
        plan.local_path.join(".lf/graphs/notes.yaml"),
        "- interactive: demo\n",
    )
    .unwrap();
    git(&plan.local_path, &["add", ".lf/graphs/notes.yaml"]);
    git(&plan.local_path, &["commit", "-m", "Wait for review"]);
    git(&plan.local_path, &["push", "origin", "main"]);
    git(&plan.remote_path, &["pull", "--ff-only", "origin", "main"]);
    let (task, laptop) = placed_task(&plan, "rent-scratch");
    fs::create_dir_all(laptop.join(".lf/scratch")).unwrap();
    fs::write(laptop.join(".lf/scratch/plan.md"), "from laptop").unwrap();
    // Carry more than one Linux argv can hold.
    let binary = vec![0xa5; 160 * 1024];
    fs::write(laptop.join(".lf/scratch/shot.png"), &binary).unwrap();

    let home = fixture.root.path().join("remote/store");
    let _server = loopflow_test_support::MachineServer::start(env!("CARGO_BIN_EXE_lf"), &home);
    let mini = machines::local_machine(&plan.remote).unwrap().id;
    let rental = RentalId::new();
    plan.local
        .conn
        .lock()
        .unwrap()
        .execute(
            r#"INSERT INTO rentals(id,ondemand,provider,provider_name,provider_id,by_hand,hardware,
           usd_per_hour,cap_usd,deadline,state,created_at,machine_id)
         VALUES(?1,'modal','modal',?1,'sb-fixture',1,
           '{"vcpus":2,"memory_gb":4,"disk_gb":8,"spot":false}',
           '0.24','1.00',4000000000,'running',1,?2)"#,
            [rental.as_str(), mini.as_str()],
        )
        .unwrap();
    // Exercise the same SSH run that follows renting and handing the Task off.
    ownership::move_claim(&plan.local, &task, &mini).unwrap();
    plan.exchange();
    let launched = fixture
        .command(&["task", "run", task.as_str(), "notes"])
        .current_dir(&plan.local_path)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_success(&launched);
    let pod = plan.remote.task_checkout(&task).unwrap().unwrap().worktree;
    assert_eq!(
        fs::read_to_string(pod.join(".lf/scratch/plan.md")).unwrap(),
        "from laptop"
    );
    assert_eq!(fs::read(pod.join(".lf/scratch/shot.png")).unwrap(), binary);

    fs::remove_file(pod.join(".lf/scratch/shot.png")).unwrap();
    fs::write(pod.join(".lf/scratch/plan.md"), "from rental").unwrap();
    fs::write(pod.join(".lf/scratch/review.html"), "<p>Rental review</p>").unwrap();
    assert_eq!(git(&pod, &["status", "--porcelain"]), "");

    let review = laptop.join(".lf/scratch/review.html");
    let at_deletion = fixture.root.path().join("review-at-deletion");
    executable(
        &fixture.root.path().join("bin/uv"),
        r#"#!/bin/sh
cat >/dev/null
for op; do :; done
case "$op" in
    get) echo '{"id":"sb-fixture","gone":false,"route":null}' ;;
    delete) cat "$REVIEW_FILE" > "$AT_DELETION" && echo null ;;
esac
"#,
    );
    let end = || {
        fixture
            .command(&["machine", "end", "mini"])
            .env("MODAL_TOKEN_ID", "fixture")
            .env("MODAL_TOKEN_SECRET", "fixture")
            .env("REVIEW_FILE", &review)
            .env("AT_DELETION", &at_deletion)
            .output()
            .unwrap()
    };
    std::os::unix::fs::symlink(laptop.join("outside"), &review).unwrap();
    let refused = end();
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("checkout notes could not be copied"),
        "{refused:?}"
    );
    assert_eq!(
        plan.local.rental(&rental).unwrap().state,
        RentalState::Running
    );

    assert!(!at_deletion.exists());
    fs::remove_file(&review).unwrap();
    assert_success(&end());
    assert_eq!(
        plan.local.rental(&rental).unwrap().state,
        RentalState::Ended
    );
    assert_eq!(
        fs::read_to_string(laptop.join(".lf/scratch/plan.md")).unwrap(),
        "from rental"
    );
    assert_eq!(
        fs::read_to_string(at_deletion).unwrap(),
        "<p>Rental review</p>"
    );
    assert!(!laptop.join(".lf/scratch/shot.png").exists());
}

#[test]
fn interactive_transcript_usage_includes_open_sessions_in_repo_and_task_reports() {
    use loopflow_execution::transcript::facts::{record_session, Moment};
    use serde_json::json;

    let fixture = Machines::new();
    let repo = loopflow_test_support::TestRepo::new();
    let checkout = repo.path().canonicalize().unwrap();
    let home = fixture.root.path().join("local");
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    let task = SharedPlan::create_task(
        &store,
        &checkout,
        loopflow_execution::durable::TaskId::new(),
    );
    let session = store.test_session(
        "interactive",
        &loopflow_storage::session_record::new_artifact_key(),
    );
    let transcript = home.join("pi.jsonl");
    let now = chrono::Utc::now().timestamp();
    let timestamp = |seconds| {
        chrono::DateTime::from_timestamp(seconds, 0)
            .unwrap()
            .to_rfc3339()
    };
    let rows = [
        json!({"type":"session","version":3,"id":"s","cwd":checkout}),
        json!({"type":"message","id":"u1","parentId":"s","timestamp":timestamp(now-180),
            "message":{"role":"user","content":"List files"}}),
        json!({"type":"message","id":"a1","parentId":"u1","timestamp":timestamp(now-175),
            "message":{"role":"assistant","model":"gemini","stopReason":"stop",
                "usage":{"input":10,"output":5,"cacheRead":0,"cacheWrite":0},
                "content":[{"type":"text","text":"Two files."}]}}),
        json!({"type":"message","id":"u2","parentId":"a1","timestamp":timestamp(now-90),
            "message":{"role":"user","content":"Which files?"}}),
        json!({"type":"message","id":"a2","parentId":"u2","timestamp":timestamp(now-85),
            "message":{"role":"assistant","model":"gemini","stopReason":"stop",
                "usage":{"input":13,"output":7,"cacheRead":0,"cacheWrite":0},
                "content":[{"type":"text","text":"Cargo.toml and Cargo.lock."}]}}),
    ];
    let transcript_text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    fs::write(&transcript, transcript_text).unwrap();
    store.conn.lock().unwrap().execute(
        "UPDATE agent_sessions SET provider='pi',provider_thread=?2,cwd=?3,repo=?3,
            task_id=?4,bound_at=?5,work_source='bound',input_published=0,agent_started_at=?6 WHERE id=?1",
        rusqlite::params![session.id, transcript.to_str().unwrap(), checkout.to_str().unwrap(), task.as_str(), now-120, now-200],
    ).unwrap();

    let usage = |flags: &[&str], weekly: bool| {
        let mut command = fixture.command(&["usage", "--json"]);
        command.current_dir(&checkout).args(flags);
        if weekly {
            command.arg("--weekly");
        }
        let output = command.output().unwrap();
        assert_success(&output);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let (rows, key) = if weekly {
            (&report["weeks"], "total")
        } else {
            (&report, "usage")
        };
        rows.as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row[key]["output_tokens"].as_i64())
            .sum::<i64>()
    };
    for moment in [Moment::TurnEnd, Moment::Exit] {
        record_session(&store, &session.id, moment);
        assert_eq!(usage(&[], false), 12);
        assert_eq!(usage(&[], true), 12);
        assert_eq!(usage(&["--work", task.as_str()], false), 7);
        assert_eq!(usage(&["--work", task.as_str()], true), 7);
    }
}

#[test]
fn a_lost_rentals_transcript_and_usage_survive_on_its_collecting_machine() {
    use loopflow_execution::rental::{recovery, RentalId, RentalState};
    use loopflow_execution::store::{machines, open_sqlite};
    use serde_json::json;

    let fixture = preview_machines();
    let root = fixture.root.path();
    let remote = root.join("remote");
    let local = open_sqlite(&root.join("local/loopflow.db")).unwrap();
    let pod = open_sqlite(&remote.join("store/loopflow.db")).unwrap();
    let origin = machines::local_machine(&pod).unwrap().id;
    let rental = RentalId::new();
    local
        .conn
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO rentals(id,ondemand,provider,provider_name,provider_id,by_hand,hardware,
            usd_per_hour,cap_usd,deadline,state,created_at,machine_id)
         VALUES(?1,'modal','modal',?1,'sb-fixture',1,
            '{\"vcpus\":2,\"memory_gb\":4,\"disk_gb\":8,\"spot\":false}',
            '0.24','1.00',4000000000,'running',1,?2)",
            [rental.as_str(), origin.as_str()],
        )
        .unwrap();

    let id = "ee47b779adc741ca89d6c3ae288cc68c";
    let thread = "0199a213-81c0-4800-8aa1-bbab2a035a01";
    let started = chrono::Utc::now().timestamp() - 3600;
    let session = pod.test_session_at(id, "64f34281b74d4594ac53ec251cb05619", started - 5);
    pod.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET provider='claude',provider_thread=?2,
                start_failure='Waiting for a harness: codex has no usable login' WHERE id=?1",
            [id, thread],
        )
        .unwrap();
    let request = r#"Count the marbles in "jar A""#;
    let project = remote.join(".claude/projects/-fixture");
    fs::create_dir_all(&project).unwrap();
    let transcript = project.join(format!("{thread}.jsonl"));
    fs::write(
        &transcript,
        json!({"type":"user","userType":"external","uuid":"first-turn",
        "timestamp":"2026-10-16T10:00:00Z","message":{"role":"user","content":request}})
        .to_string(),
    )
    .unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let local_repo = repo.path().canonicalize().unwrap();
    let task_id = SharedPlan::create_task(
        &local,
        &local_repo,
        loopflow_execution::durable::TaskId::new(),
    );
    let local_repo = local_repo.to_str().unwrap().to_owned();
    let task = local.task(&task_id).unwrap().unwrap();
    let project = local
        .project(task.project_id.as_ref().unwrap())
        .unwrap()
        .unwrap();
    pod.record_turn_start(id, &thread.into(), "first-turn", started);
    let turn_origin = loopflow_storage::session::SessionTurnOrigin {
        session_id: id.into(),
        lf_process_id: loopflow_model::id::LfProcessId::new(),
        agent_process_id: loopflow_model::id::AgentProcessId::new(),
        captured_event: None,
        task_id: Some(task_id.to_string()),
        wave_id: None,
        project_id: None,
        repository: None,
        skill: None,
        provider: Some("claude".into()),
        route: None,
        graph: None,
        step: None,
    };
    pod.record_session_turn_origin(&thread.into(), "first-turn", &turn_origin);
    // The Session's captured input ran two more turns, one before it joined the Task.
    let input = session.artifact_key.clone().unwrap();
    let captured = pod.captured_sequence(&input).unwrap().unwrap();
    for (turn, at, task, input_tokens, output_tokens) in [
        ("unscoped-turn", started + 10, None, 13, 4),
        (
            "captured-turn",
            started + 20,
            Some(task_id.to_string()),
            11,
            2,
        ),
    ] {
        pod.record_turn_start(id, &thread.into(), turn, at);
        pod.record_session_turn_origin(
            &thread.into(),
            turn,
            &loopflow_storage::session::SessionTurnOrigin {
                lf_process_id: loopflow_model::id::LfProcessId::new(),
                agent_process_id: loopflow_model::id::AgentProcessId::new(),
                captured_event: Some(captured),
                task_id: task,
                ..turn_origin.clone()
            },
        );
        pod.record_turn_completion(
            id,
            &thread.into(),
            turn,
            at + 1,
            &json!({"status":"completed","context":{"first_request_tokens":input_tokens,
                "peak_request_tokens":input_tokens,"tool_results":0,"tool_output_tokens":0,
                "compactions":0,"compaction_tokens":null}}),
        );
        assert!(pod.record_turn_usage(
            id,
            &thread.into(),
            turn,
            at + 1,
            &json!({"final":true,"usage":{"input_tokens":input_tokens,"output_tokens":output_tokens}})
        ));
    }
    pod.retain_session_observation(
        &session,
        &loopflow_storage::session::SessionObservation {
            artifact_key: session.artifact_key.clone().unwrap(),
            source: "silence:sample".into(),
            observed_at: started + 1,
            task_id: None,
            wave_id: None,
            payload: json!({"source":"silence","detail":"waiting for the count"}),
        },
    )
    .unwrap();

    // The rental assembled the input's context; collection copies its capture.
    let capture =
        loopflow_execution::session_record::record_dir(&remote.join("store"), &input).unwrap();
    fs::create_dir_all(&capture).unwrap();
    fs::write(
        capture.join("context.json"),
        json!({"context":{"system":null,"task":{"assets":[]},"decisions":[]}}).to_string(),
    )
    .unwrap();

    let _env = support::ambient::EnvGuard::clear(&["PATH", "MODAL_TOKEN_ID", "MODAL_TOKEN_SECRET"]);
    std::env::set_var(
        "PATH",
        format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    let (server, _) = served(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let first = loop {
        if let Some(cursor) = local.copied_cursor(&origin).unwrap() {
            break cursor;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the server did not collect its running rental"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    drop(server);
    let ssh = root.join("bin/ssh");
    let relay = fs::read_to_string(&ssh).unwrap();
    // SSH delivers valid lines, then loses the connection before confirming the export.
    executable(
        &ssh,
        &format!("{}\nexit 255\n", relay.replace("exec env -i", "env -i")),
    );
    assert!(pod.record_turn_usage(
        id,
        &thread.into(),
        "first-turn",
        started + 2,
        &json!({
            "final":true,"usage":{"input_tokens":31,"output_tokens":7,"cost_usd":0.25}
        })
    ));
    recovery::check(|_, _| Ok(())).unwrap();
    assert_eq!(local.copied_cursor(&origin).unwrap(), Some(first));
    // The first turn's late usage did not arrive; the input's turns did.
    assert_eq!(
        local
            .saved_copied_history(id)
            .unwrap()
            .unwrap()
            .usage
            .input_tokens,
        Some(24)
    );
    executable(&ssh, &relay);
    recovery::check(|_, _| Ok(())).unwrap();
    let latest = local.copied_cursor(&origin).unwrap().unwrap();
    assert!(latest.history > first.history);

    // Nothing on the origin can answer these reads, including after a server restart.
    let offline = ssh.with_extension("offline");
    fs::write(&offline, "").unwrap();
    let (server, socket) = served(&fixture);
    let history = fixture.json(&["session", "history", "show", id, "--json"]);
    assert_eq!(history["session"]["origin"], origin.as_str());
    assert_eq!(history["turns"].as_array().unwrap().len(), 3);
    assert!(history["events"]
        .to_string()
        .contains("waiting for the count"));
    let text = fixture.run(&["session", "history", "show", id, "--transcript"]);
    assert_success(&text);
    assert!(String::from_utf8_lossy(&text.stdout).contains("Count the marbles"));
    let search = |options: &[&str]| {
        let mut args = vec!["session", "history", "search", "MARBLES", "--json"];
        args.extend_from_slice(options);
        fixture.json(&args)["hits"].clone()
    };
    for scope in [
        ["--since", "1d"],
        ["--work", task.identifier.as_str()],
        ["--task", task.identifier.as_str()],
        ["--project", project.slug.as_str()],
        ["--work", "owners"],
        ["--wave", "owners"],
    ] {
        let hits = search(&scope);
        assert_eq!(hits.as_array().unwrap().len(), 1, "{scope:?}: {hits}");
        assert_eq!(hits[0]["session_id"], id);
        assert_eq!(hits[0]["snippet"], request);
        assert_eq!(
            hits[0]["origin"],
            json!({"machine_id":origin, "label":"mini"})
        );
    }
    for scope in [
        ["--project", "unrelated"],
        ["--since", "2099-01-01T00:00:00Z"],
        ["--limit", "0"],
    ] {
        assert_eq!(search(&scope), json!([]), "{scope:?}");
    }
    let unknown = fixture.run(&[
        "session",
        "history",
        "search",
        "MARBLES",
        "--work",
        "unrelated",
    ]);
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown Work"));
    assert_eq!(
        search(&["--task", &task.identifier, "--since", "30m"]),
        json!([]),
        "collecting an hour-old input now must not move it into the last half hour"
    );
    let result = fixture.run(&["session", "history", "search", r#""JAR A""#]);
    assert_success(&result);
    assert!(String::from_utf8_lossy(&result.stdout).contains("from mini"));
    let scoped_usage = |scope: &[&str]| {
        let mut args = vec!["session", "usage", "--json"];
        args.extend_from_slice(scope);
        fixture.json(&args)
    };
    // Work scopes count only the input's turns that ran for the Task.
    for (scope, input_usage) in [
        (["--task", task.identifier.as_str()], (11, 2)),
        (["--wave", "owners"], (11, 2)),
        (["--project", project.slug.as_str()], (11, 2)),
        (["--days", "1"], (24, 6)),
    ] {
        let rows = scoped_usage(&scope);
        let rows: Vec<_> = rows
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["session_id"] == id)
            .collect();
        assert_eq!(rows.len(), 2, "{scope:?}: {rows:?}");
        let (turn, captured_input) = (rows[0], rows[1]);
        for row in &rows {
            assert_eq!(row["origin"], json!({"machine_id":origin, "label":"mini"}));
        }
        assert_eq!(turn["artifact_key"], Value::Null);
        assert_eq!(turn["task_identifier"], task.identifier);
        assert_eq!(turn["observed_at"], started);
        assert_eq!(turn["usage"]["input_tokens"], 31);
        assert_eq!(turn["usage"]["output_tokens"], 7);
        assert_eq!(turn["usage"]["cost_usd"], 0.25);
        assert_eq!(captured_input["artifact_key"], input);
        assert_eq!(captured_input["observed_at"], started - 5);
        // The Task lives here, so its rows name this Machine's checkout.
        for row in &rows {
            assert_eq!(row["repo"], local_repo, "{scope:?} {row}");
        }
        assert_eq!(
            captured_input["usage"]["input_tokens"], input_usage.0,
            "{scope:?}"
        );
        assert_eq!(
            captured_input["usage"]["output_tokens"], input_usage.1,
            "{scope:?}"
        );
        assert_eq!(captured_input["usage"]["cost_usd"], Value::Null);
    }
    // An earlier collector may already hold the input under its legacy key.
    let mut legacy_input = pod
        .export_session_records(id)
        .unwrap()
        .into_iter()
        .find(|record| record.key == format!("input:{captured}"))
        .unwrap();
    legacy_input.key = captured.to_string();
    let scope = ["--task", task.identifier.as_str()];
    let usage = scoped_usage(&scope);
    local.import_records(&origin, &[legacy_input]).unwrap();
    assert_eq!(scoped_usage(&scope), usage);

    let mut connection =
        loopflow_execution::machine::client::Connection::open_at(Path::new(&socket)).unwrap();
    let desktop = connection
        .request(loopflow::server::wire::Operation::Read(
            loopflow::lf::commands::read::Read::SessionUsage {
                days: 0,
                wave: None,
                project: None,
                task: Some(task.identifier.clone()),
            },
        ))
        .unwrap()
        .result;
    assert_eq!(
        desktop,
        scoped_usage(&["--days", "0", "--task", &task.identifier])
    );
    // The copied capture and turn contexts explain the step with nothing missing.
    let context = scoped_usage(&["--context", "--task", &task.identifier]);
    let step = context["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["input"] == input)
        .unwrap_or_else(|| panic!("{context}"));
    assert_eq!(step["gaps"], json!([]), "{step}");
    assert_eq!(step["first_request_tokens"], 13);
    assert_eq!(step["peak_request_tokens"], 13);
    // The Session's own history view reads the same copied step.
    let shown = fixture.json(&["session", "history", "show", id, "--context", "--json"]);
    assert_eq!(shown, *step);
    // Why the rental could not start it outlives the rental.
    let listed = fixture.run(&["session", "list"]);
    assert_success(&listed);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.contains("from mini\n  could not start: codex has no usable login\n"),
        "{listed}"
    );
    let human = fixture.run(&["session", "usage", "--task", &task.identifier]);
    assert_success(&human);
    assert!(String::from_utf8_lossy(&human.stdout).contains("from mini"));
    let weekly = scoped_usage(&["--weekly", "--task", &task.identifier]);
    let weekly_input: i64 = weekly["weeks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|week| week["total"]["input_tokens"].as_i64().unwrap())
        .sum();
    assert_eq!(weekly_input, 42);
    let usage = || fixture.json(&["session", "usage", "--session", id, "--json"]);
    let before = usage();
    assert_eq!(before["origin_machine_id"], origin.as_str());
    assert!(before["collected_at"].is_number());
    assert_eq!(before["usage"]["input_tokens"], 55);
    assert_eq!(before["usage"]["output_tokens"], 13);
    assert_eq!(before["usage"]["cost_usd"], 0.25);
    assert_eq!(local.rental(&rental).unwrap().state, RentalState::Running);
    drop(server);

    // Restore the route to exercise ordinary give-back on the same records.
    fs::remove_file(offline).unwrap();
    recovery::check(|_, _| Ok(())).unwrap();
    // The provider still runs it until the give-back deletes it.
    executable(
        &root.join("bin/uv"),
        "#!/bin/sh\ncat >/dev/null\nfor op; do :; done\n\
         [ \"$op\" = get ] && echo '{\"id\":\"sb-fixture\",\"gone\":false,\"route\":null}' || echo null\n",
    );
    let ended = fixture
        .command(&["machine", "end", "mini"])
        .env("MODAL_TOKEN_ID", "fixture")
        .env("MODAL_TOKEN_SECRET", "fixture")
        .output()
        .unwrap();
    assert_success(&ended);
    assert!(String::from_utf8_lossy(&ended.stdout).contains("Returned mini"));
    assert_eq!(local.rental(&rental).unwrap().state, RentalState::Ended);
    assert_eq!(usage()["usage"], before["usage"]);
    let transcript = fixture.json(&["session", "history", "show", id, "--transcript", "--json"]);
    assert_eq!(transcript["turns"].as_array().unwrap().len(), 1);
    assert_eq!(transcript["origin_machine_id"], origin.as_str());

    // Continuing the provider thread locally re-observes the first turn's
    // transcript. Its dispatch, Work and usage were recorded on the rental.
    local.test_session(id, "14208d263a454517a4e9eb974ed4dc93");
    local.record_turn_start(id, &thread.into(), "first-turn", started);
    let second = started + 120;
    local.record_turn_start(id, &thread.into(), "second-turn", second);
    local.record_session_turn_origin(
        &thread.into(),
        "second-turn",
        &loopflow_storage::session::SessionTurnOrigin {
            lf_process_id: loopflow_model::id::LfProcessId::new(),
            agent_process_id: loopflow_model::id::AgentProcessId::new(),
            ..turn_origin
        },
    );
    local.record_turn_completion(
        id,
        &thread.into(),
        "second-turn",
        second + 1,
        &json!({"status":"completed"}),
    );
    assert!(local.record_turn_usage(
        id,
        &thread.into(),
        "second-turn",
        second + 1,
        &json!({"final":true,"usage":{"input_tokens":5,"output_tokens":3}})
    ));
    let combined = scoped_usage(&["--task", &task.identifier]);
    let rows = combined.as_array().unwrap();
    assert_eq!(rows.len(), 3, "{combined}");
    assert_eq!(rows[0]["origin"], Value::Null);
    assert_eq!(rows[0]["usage"]["input_tokens"], 5);
    assert_eq!(rows[0]["usage"]["cost_usd"], Value::Null);
    assert_eq!(rows[1]["origin"]["machine_id"], origin.as_str());
    assert_eq!(rows[1]["usage"]["input_tokens"], 31);
    assert_eq!(rows[2]["origin"]["machine_id"], origin.as_str());
    assert_eq!(rows[2]["artifact_key"], input);
    assert_eq!(rows[2]["usage"]["input_tokens"], 11);
    let mixed = usage();
    assert!(mixed["origin_machine_id"].is_null());
    assert_eq!(mixed["origins"].as_array().unwrap().len(), 2);
    assert_eq!(mixed["usage"]["streams"], 4);
    assert_eq!(mixed["usage"]["input_tokens"], 60);
    assert_eq!(mixed["usage"]["output_tokens"], 16);
    assert_eq!(mixed["usage"]["cost_usd"], 0.25);
    let recent = |since| {
        loopflow_execution::store::sessions::recent_conversation_history(
            &local,
            None,
            None,
            Some(&task.identifier),
            since,
            1,
        )
        .unwrap()
    };
    let (rows, truncated) = recent(started);
    assert!(truncated);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].origin.as_ref().unwrap().machine_id, origin);
    let (rows, truncated) = recent(second);
    assert!(!truncated);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].origin.is_none());
}
