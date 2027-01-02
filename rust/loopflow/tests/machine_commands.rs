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
        ssh_to_home(&root.path().join("bin/ssh"), &remote);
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
        fs::remove_file(self.root.path().join("remote/.local/bin/lf")).unwrap();
        // A confirmation can reach the platform probe, never a real promotion.
        executable(
            &self.root.path().join("remote/bin/uname"),
            "#!/bin/sh\necho SunOS\n",
        );
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert_success(&output);
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn ssh_to_home(path: &Path, remote: &Path) {
    // Put transport doubles on the incoming PATH. The remote preamble
    // appends .local/bin to find lf, after the system tools.
    executable(
        path,
        &format!(
            r#"#!/bin/sh
[ -e "$0.offline" ] && exit 255
for arg in "$@"; do remote_command="$arg"; done
cd '{remote}' || exit 1
# Keep the host's Homebrew and local executables out of the simulated remote PATH.
remote_command=$(printf '%s' "$remote_command" | /usr/bin/sed -E '/^export PATH=/s@:(/opt/homebrew|/usr/local)/s?bin@@g')
exec env -i HOME='{remote}' PATH='{remote}/bin:/usr/bin:/bin' bash -c "$remote_command"
"#,
            remote = remote.display(),
        ),
    );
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

    let before = login_states(&fixture, &["machine", "auth", "ls", "mini", "--json"]);
    assert_eq!(before[0].0, "claude");
    assert_ne!(before[0].1, "forwarded");
    assert_eq!(
        before[1],
        ("codex".into(), "signed_out".into(), Value::Null)
    );
    assert!(before[2..]
        .iter()
        .all(|(_, state, _)| state == "signed_out"));

    let codex = fixture.run(&["machine", "auth", "login", "codex", "mini"]);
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
    let unset = login_states(&fixture, &["machine", "auth", "ls", "mini", "--json"]);
    assert_eq!(unset[0].1, before[0].1);
    assert_eq!(
        unset[0].2,
        Value::from("CLAUDE_CODE_OAUTH_TOKEN has no value here")
    );
    let output = fixture
        .command(&["machine", "auth", "ls", "mini", "--json"])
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
        login_states(&fixture, &["machine", "auth", "ls", "--json"])[1].1,
        "signed_out"
    );
    let here = fixture.run(&["machine", "auth", "login", "codex"]);
    assert_success(&here);
    assert!(String::from_utf8_lossy(&here.stdout)
        .trim()
        .ends_with(": Codex signed in (ChatGPT)"));
    assert_eq!(
        login_states(&fixture, &["machine", "auth", "ls", "--json"])[1].1,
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
        let output = fixture.run(&["machine", "auth", "login", "codex", "--refused"]);
        assert_success(&output);
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    assert_eq!(refused(&fixture), "No Machine needs a Codex login");

    let logout = fixture.run(&["machine", "auth", "logout", "codex", "mini"]);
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
    let rows = fixture.json(&["machine", "auth", "ls", "mini", "--json"]);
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
    let output = fixture.run(&["machine", "auth", "login", "asana", "mini"]);
    assert!(!output.status.success());
    let shown = String::from_utf8_lossy(&output.stderr);
    assert!(
        shown.contains(
            "Asana signs in on each Machine itself; run `lf machine auth login asana` there"
        ),
        "{shown}"
    );
    assert!(!reached.exists());

    // Claude reaches other Machines only as a forwarded token.
    let output = fixture.run(&["machine", "auth", "login", "claude", "mini"]);
    assert!(!output.status.success());
    let shown = String::from_utf8_lossy(&output.stderr);
    assert!(
        shown.contains(
            "Claude reaches mini as a forwarded token: run `claude setup-token`, store it with \
             `doppler secrets set CLAUDE_CODE_OAUTH_TOKEN`, and add CLAUDE_CODE_OAUTH_TOKEN to `forward.env`"
        ),
        "{shown}"
    );
    let output = fixture.run(&["machine", "auth", "login", "claude", "--refused"]);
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
    let output = fixture.run(&["machine", "auth", "login", "codex", "mini"]);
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
        .command(&["--machine", "mini", "work", "create", "Draft", "--json"])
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

/// Agent forwarding is opt-in per Machine and keyed by durable ID, so it survives a rename.
#[test]
fn forward_agent_follows_the_machine_id_through_renames() {
    let fixture = Machines::new();
    let ssh = fixture.root.path().join("bin/ssh");
    let log = fixture.root.path().join("ssh.log");
    let original = fs::read_to_string(&ssh).unwrap();
    executable(
        &ssh,
        &original.replacen(
            "\n",
            &format!("\nprintf '%s\\n' \"$*\" >> '{}'\n", log.display()),
            1,
        ),
    );
    let machine = fixture.json(&["machine", "add", "mini", "--forward-agent", "--json"]);
    let config = fs::read_to_string(fixture.root.path().join("local/config.yaml")).unwrap();
    assert!(config.contains(machine["id"].as_str().unwrap()), "{config}");
    assert_success(&fixture.run(&["machine", "add", "mini", "--label", "mini2"]));
    let used = |name: &str| {
        fs::write(&log, "").unwrap();
        assert_success(&fixture.run(&["--machine", name, "work", "ls"]));
        fs::read_to_string(&log).unwrap()
    };
    for name in ["mini2", machine["id"].as_str().unwrap()] {
        let args = used(name);
        assert!(args.starts_with("-A "), "{name}: {args:?}");
    }

    fixture.remote(
        loopflow::build_info::BUILD_VERSION,
        "home_22222222222222222222222222222222",
    );
    let other = fixture.json(&["machine", "add", "mini3", "--json"]);
    assert!(used(other["id"].as_str().unwrap()).starts_with("-a "));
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
        .command(&["repo"])
        .current_dir(&path)
        .output()
        .unwrap();
    assert_success(&identity);
    let repository = String::from_utf8(identity.stdout)
        .unwrap()
        .trim()
        .to_string();
    let set = fixture
        .command(&["set", "machine.session", "mini"])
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
            "#!/bin/sh\nprintf '%s\\n' \"$LF_REPO_ID\" \"$@\" >> '{}'\ncat <<'RECORD'\n{record}\nRECORD\n",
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
    assert_eq!(arguments.first().copied(), Some(repository.as_str()));
    assert!(!arguments.contains(&"--repo-id"));
    assert!(
        arguments
            .windows(2)
            .any(|pair| pair == ["session", "resume"]),
        "{arguments:?}"
    );
}

#[test]
fn listings_skip_blank_aliases_and_checks_can_still_target_the_id() {
    let fixture = Machines::new();
    let id = "home_11111111111111111111111111111111";
    let config = fixture.root.path().join("local/config.yaml");
    fs::write(&config, format!("machines:\n  '   ': {{id: {id}}}\n")).unwrap();
    let listed = fixture.run(&["machine", "ls", id]);
    assert_success(&listed);
    assert_eq!(String::from_utf8(listed.stdout).unwrap().trim_end(), id);

    let host = loopflow_execution::store::ownership::local_label();
    for (key, listing, check) in [("   ", "mini", id), (" Mini ", "Mini  mini", "Mini")] {
        fs::write(
            &config,
            format!("machines:\n  '{key}': {{id: {id}}}\nconnections:\n  {id}: mini\n"),
        )
        .unwrap();
        let listed = fixture.run(&["machine", "ls"]);
        assert_success(&listed);
        let text = String::from_utf8(listed.stdout).unwrap();
        assert!(text.starts_with(&format!("{listing}  {id}\n")), "{text}");
        assert!(
            text.contains(&format!("{host} (this machine)  local  ")),
            "{text}"
        );

        let checked = fixture.run(&["machine", "ls", "--check", id]);
        assert_success(&checked);
        let text = String::from_utf8(checked.stdout).unwrap();
        assert!(text.starts_with(&format!("{check}  reachable  ")), "{text}");
    }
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
        fixture.json(&["machine", "ls", "mini", "--json"])[0]["id"],
        added["id"]
    );
    let repeated = fixture.json(&["machine", "add", "mini", "--json"]);
    assert_eq!(added["id"], repeated["id"]);
    assert_eq!(added["created_at"], repeated["created_at"]);
    let statuses = fixture.json(&["machine", "ls", "--check", "mini", "--json"]);
    assert_eq!(
        statuses[0]["remote_version"],
        loopflow::build_info::BUILD_VERSION
    );
    assert_eq!(
        statuses[0]["local_version"],
        loopflow::build_info::BUILD_VERSION
    );
    assert!(statuses[0]["error"].is_null());
    assert_success(&fixture.run(&["machine", "add", "mini", "--label", "builder"]));
    let connected = fixture.run(&["--machine", "builder", "session", "list"]);
    assert_success(&connected);
    assert!(!String::from_utf8_lossy(&connected.stderr).contains("versions differ"));
    let text = String::from_utf8_lossy(&connected.stdout);
    assert!(text.contains("argument: session"), "{text}");
    assert_eq!(
        fixture.run(&["--machine", "builder", "fail"]).status.code(),
        Some(42)
    );
    assert_success(&fixture.run(&["machine", "rm", "builder"]));
    let listed = fixture.json(&["machine", "ls", "--json"]);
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
    let output = fixture.run(&["machine", "ls", "--check", "mini"]);
    assert_success(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("versions differ"), "{stderr}");
    let statuses = fixture.json(&["machine", "ls", "--check", "mini", "--json"]);
    assert_eq!(
        statuses[0]["remote_version"],
        loopflow::build_info::BUILD_VERSION
    );
}

#[test]
fn status_reports_version_mismatch_and_unreachable_without_prompting() {
    let fixture = Machines::new();
    let version = "0.0.1+e7966415a";
    fixture.remote(version, "home_11111111111111111111111111111111");
    let output = fixture.run(&["machine", "add", "ssh://jack@mini:2222"]);
    assert_success(&output);
    assert!(String::from_utf8_lossy(&output.stderr).contains("versions differ"));
    assert_success(&fixture.run(&["machine", "add", "mini", "--label", "builder"]));
    let output = fixture.run(&["machine", "ls", "--check", "builder"]);
    assert_success(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Update builder: lf machine update builder"),
        "{stderr}"
    );
    assert!(
        stderr.contains("Or install builder's build here: lf install --revision e7966415a"),
        "{stderr}"
    );
    assert!(!stderr.contains("ssh"), "{stderr}");
    let statuses = fixture.json(&["machine", "ls", "--check", "builder", "--json"]);
    assert_eq!(statuses[0]["remote_version"], version);
    assert_eq!(statuses[0]["update_command"], "lf machine update builder");
    executable(&fixture.root.path().join("remote/.local/bin/lf"), "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'lf 0.0.1'; else echo 'unknown machine command' >&2; exit 2; fi\n");
    let statuses = fixture.json(&["machine", "ls", "--check", "builder", "--json"]);
    assert_eq!(statuses[0]["remote_version"], "0.0.1");
    assert!(statuses[0]["error"]
        .as_str()
        .unwrap()
        .contains("identity probe failed"));
    let connect = fixture.run(&["--machine", "builder", "session", "list"]);
    assert!(!connect.status.success());
    assert!(String::from_utf8_lossy(&connect.stderr).contains("unknown machine command"));
    executable(
        &fixture.root.path().join("bin/ssh"),
        "#!/bin/sh\necho 'key unavailable' >&2\nexit 255\n",
    );
    let statuses = fixture.json(&["machine", "ls", "--check", "builder", "--json"]);
    let error = statuses[0]["error"].as_str().unwrap();
    assert!(error.contains("key unavailable"), "{error}");
    assert!(
        error.contains("ssh -o ControlPath=none -- 'ssh://jack@mini:2222'"),
        "{error}"
    );
    assert!(statuses[0]["remote_version"].is_null());
}

#[test]
fn machine_update_refuses_unregistered_local_and_changed_identities() {
    let fixture = Machines::new();
    for (label, expected) in [
        ("missing", "is not added"),
        ("local", "run `lf install` to update this Machine"),
    ] {
        let output = fixture.run(&["machine", "update", label]);
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected), "{error}");
    }
    assert_success(&fixture.run(&["machine", "add", "mini"]));
    fixture.remote("0.17.0+0c85961b13", "home_22222222222222222222222222222222");
    let entry = fixture.root.path().join("remote/.local/bin/lf");
    let previous = fs::read(&entry).unwrap();
    let output = fixture.run(&["machine", "update", "mini"]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("remote machine identity changed"), "{error}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(fs::read(&entry).unwrap(), previous);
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
    let status = fixture.json(&["machine", "ls", "--check", "--json"]);
    let error = status[0]["error"].as_str().unwrap();
    assert!(error.contains("needs-sign-in"), "{error}");
    assert!(error.contains("Permission denied (publickey)."), "{error}");
    let add = fixture.run(&["machine", "add", "other"]);
    assert!(!add.status.success());
    assert!(String::from_utf8_lossy(&add.stderr).contains("needs-sign-in"));
    assert_eq!(
        fixture
            .json(&["machine", "ls", "--json"])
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
    let status = fixture.json(&["machine", "ls", "--check", "--json"]);
    let error = status[0]["error"].as_str().unwrap();
    assert!(error.contains("no lf on the remote"), "{error}");
    assert!(error.contains("install.sh"), "{error}");
    for output in [
        fixture.run(&["machine", "add", "mini"]),
        fixture.terminal(&["-b", "machine", "add", "mini"], "\n"),
        fixture.terminal(&["machine", "add", "mini", "--json"], "\n"),
    ] {
        assert!(!output.status.success());
        let screen = String::from_utf8_lossy(&output.stderr);
        assert!(!screen.contains("[Y/n]"), "{screen}");
    }
    assert!(!fixture.root.path().join("remote/.local/bin/lf").exists());
}

#[test]
fn interactive_add_offers_this_build_and_declining_registers_nothing() {
    let fixture = Machines::new();
    fixture.missing_remote();
    let output = fixture.terminal(&["machine", "add", "mini"], "n\n");
    assert!(!output.status.success());
    let screen = String::from_utf8_lossy(&output.stderr);
    let version = loopflow::build_info::BUILD_VERSION;
    assert!(
        screen.contains(&format!("Install lf {version}? [Y/n]")),
        "{screen}"
    );
    let listed = fixture.json(&["machine", "ls", "--json"]);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["route"], "local");
}

#[test]
fn broken_existing_lf_and_failed_install_do_not_register_a_machine() {
    let fixture = Machines::new();
    executable(
        &fixture.root.path().join("remote/.local/bin/lf"),
        "#!/bin/sh\nexit 127\n",
    );
    let broken = fixture.terminal(&["machine", "add", "mini"], "\n");
    assert!(!broken.status.success());
    assert!(!String::from_utf8_lossy(&broken.stderr).contains("[Y/n]"));

    fixture.missing_remote();
    let failed = fixture.terminal(&["machine", "add", "mini"], "y\n");
    assert!(!failed.status.success());
    let screen = String::from_utf8_lossy(&failed.stderr);
    let version = loopflow::build_info::BUILD_VERSION;
    assert!(
        screen.contains(&format!("Installing lf {version} on mini…")),
        "{screen}"
    );
    assert!(screen.contains("could not install lf on mini"), "{screen}");
    assert!(
        screen.contains("remote must run macOS or Linux"),
        "{screen}"
    );
    let listed = fixture.json(&["machine", "ls", "--json"]);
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
            "work",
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
        .command(&["machine", "ls", "--json"])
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
    let local = fixture.json(&["machine", "ls", "--json"]);
    assert_eq!(local.as_array().unwrap().len(), 2);
    assert_eq!(local[0]["label"], "mini");
}

/// Two actual CLIs joined by the fixture's local-only SSH substitute.
fn preview_machines() -> Machines {
    let fixture = machines_without_default();
    assert_success(&fixture.run(&["set", "--global", "default_agent", "codex"]));
    fixture
}

fn machines_without_default() -> Machines {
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
    let output = fixture
        .command(&[
            "--machine",
            "mini",
            "--cwd",
            repo.to_str().unwrap(),
            "skill",
            "run",
            "probe",
            "literal 'draft'; $(false)",
            "--explain",
            "--json",
        ])
        .output()
        .unwrap();
    assert_success(&output);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["machine"]["value"], expected_id);
    assert_eq!(
        report["repository_path"]["value"],
        selected_path.to_str().unwrap()
    );
    assert_eq!(report["task"]["state"], "unbound");
    let missing = fixture.json(&[
        "--machine",
        "mini",
        "--cwd",
        repo.to_str().unwrap(),
        "--work",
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
        "--cwd",
        repo.to_str().unwrap(),
        "--work",
        "UNKNOWN-427",
        "--explain",
    ]);
    assert_success(&text);
    assert!(String::from_utf8_lossy(&text.stdout).contains("Work: unavailable:"));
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
        vec!["config", "show", "--json"],
        vec!["machine", "add", "mini", "--label", "changed"],
        vec!["machine", "doctor", "--json"],
        vec!["task", "run", "UNKNOWN-427"],
        vec!["--machine", "mini", "machine", "ls", "--json"],
    ] {
        let output = fixture
            .command(&args)
            .env("LF_REMOTE_REPO", "/unavailable")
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
    let output = fixture.run(&["--machine", "mini", "--explain", "skill", "run", "debug"]);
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
        let mut command = vec!["--machine", "mini", "--cwd", repo.path().to_str().unwrap()];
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
    fn link_tracker_on_laptop(&self, task: &loopflow_model::id::WorkId) {
        loopflow_storage::test_fixture::edit(
            &self.local,
            task.as_str(),
            &[loopflow_model::plan::WorkValue::TaskLinearId(Some(
                "1200000000000042".into(), // Asana assigns its own GID.
            ))],
        )
        .unwrap();
    }

    fn task(&self) -> loopflow_model::id::WorkId {
        Self::create_task(
            &self.remote,
            &self.remote_path,
            loopflow_model::id::WorkId::new(),
        )
    }

    /// A Task only the laptop knows: mini never synced its planning.
    fn local_task(&self) -> loopflow_model::id::WorkId {
        Self::create_task(
            &self.local,
            &self.local_path,
            loopflow_model::id::WorkId::new(),
        )
    }

    fn create_task(
        store: &loopflow_execution::store::sqlite::SqliteStore,
        path: &Path,
        id: loopflow_model::id::WorkId,
    ) -> loopflow_model::id::WorkId {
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
if os.path.exists(os.path.join(flags, "silent")):
    sys.stdin.buffer.read()
    sys.exit(0)
if any(os.path.exists(os.path.join(flags, flag)) for flag in ("down", "drop-apply.lost")):
    sys.stderr.write("ssh: connect to host mini port 22: Operation timed out\n")
    sys.exit(255)
if "'server' 'connect'" not in sys.argv[-1]:
    os.chdir(remote)
    os.execve("/bin/bash", ["bash", "-c", sys.argv[-1]], {{"HOME": remote, "PATH": "/usr/bin:/bin"}})
child = subprocess.Popen(["bash", "-c", sys.argv[-1]], cwd=remote,
    env={{"HOME": remote, "PATH": "/usr/bin:/bin"}},
    stdin=subprocess.PIPE, stdout=subprocess.PIPE)
drops = {{"plan.apply": "drop-apply", "steer.send:work": "drop-steer",
          "steer.send:session": "drop-session-steer"}}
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
        if kind == "plan.changes" and os.path.exists(os.path.join(flags, "slow-pages")):
            time.sleep(2.6)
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
        dropped = kind + ":" + operation["target"]["kind"] if kind == "steer.send" else kind
        if kind == "steer.send":
            with open(os.path.join(flags, "steer-frames"), "a") as f:
                print(json.dumps([message.get("idempotency_key"), operation["machine"]]), file=f)
        if dropped in drops:
            flag = os.path.join(flags, drops[dropped])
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
    if flag and flag.endswith("drop-session-steer"):
        with open(flag) as f:
            damage = f.read()
        if damage:
            reply = json.loads(line)
            reply[damage] = None
            print(json.dumps(reply), flush=True)
            continue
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
    use loopflow_model::id::WorkId;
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
    let task = WorkId::parse(created["task"]["id"].as_str().unwrap()).unwrap();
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
    laptop(&["machine", "hub", "sync"]);
    let mismatch = laptop(&["repo", "tracker"]);
    assert!(
        mismatch.contains("This checkout uses Linear, and mini reports no tracker."),
        "{mismatch}"
    );
    assert!(mismatch.contains("On mini, run `git pull`"), "{mismatch}");

    fs::create_dir_all(remote_config.parent().unwrap()).unwrap();
    fs::write(&remote_config, tracker_config).unwrap();
    laptop(&["machine", "hub", "sync"]);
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
        .contains("On mini, run `doppler run -- lf machine auth login linear`"));

    let revision = "2026-11-20T11:00:00Z";
    let issue = TrackerItem {
        revision: Some(revision.into()),
        id: uuid::Uuid::parse_str(task.as_str().trim_start_matches("task_"))
            .unwrap()
            .to_string(),
        identifier: Some("LOO-42".into()),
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
    laptop(&["machine", "hub", "sync"]);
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
    let status = laptop(&["work", "link", "sync", task.as_str()]);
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
    laptop(&["machine", "hub", "sync"]);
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
fn explicit_hub_sync_bounds_silence_but_allows_slow_pages() {
    use loopflow_model::id::WorkId;
    use loopflow_test_support::MachineServer;
    use std::time::{Duration, Instant};

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let root = fixture.root.path();
    let flags = root.join("ssh-flags");
    hub_ssh(&fixture, &flags);
    assert_success(&fixture.run(&["machine", "hub", "mini"]));
    let _mini = MachineServer::start(env!("CARGO_BIN_EXE_lf"), &root.join("remote/store"));
    fs::write(flags.join("silent"), "").unwrap();
    let _spoke = MachineServer::start_with_path(
        env!("CARGO_BIN_EXE_lf"),
        &root.join("local"),
        &format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    let run = |args: &[&str]| {
        fixture
            .command(args)
            .current_dir(&plan.local_path)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !flags.join("dialed").exists() {
        assert!(Instant::now() < deadline, "background sync never dialed");
        std::thread::sleep(Duration::from_millis(20));
    }
    let save = |args: &[&str]| {
        let output = run(args);
        assert_success(&output);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("Saved locally"));
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let created = save(&[
        "work",
        "create",
        "--wave",
        "new-wave",
        "Hanging save",
        "--json",
    ]);
    let task = WorkId::parse(created["task"]["id"].as_str().unwrap()).unwrap();
    save(&["work", "claim", task.as_str(), "--json"]);
    assert!(plan.local.task(&task).unwrap().is_some());
    assert!(plan.remote.task(&task).unwrap().is_none());

    let sync = &["machine", "hub", "sync"];
    let start = Instant::now();
    let failed = run(sync);
    assert!(!failed.status.success(), "{failed:?}");
    assert!(
        start.elapsed() < Duration::from_secs(6),
        "waited {:?}",
        start.elapsed()
    );

    // Reconnect and catch up both personal and repository channels.
    fs::write(flags.join("slow-pages"), "").unwrap();
    fs::remove_file(flags.join("silent")).unwrap();
    let start = Instant::now();
    let recovered = run(sync);
    fs::remove_file(flags.join("slow-pages")).unwrap();
    assert_success(&recovered);
    assert!(start.elapsed() > Duration::from_secs(5));
    assert!(plan.remote.task(&task).unwrap().is_some());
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
        "- cmd: flow show no-such-graph\n- cmd: flow show rental-check\n- breakpoint: rental-review\n- cmd: flow show quick\n",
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
  *'lf repo --bind'*|*'.lf/forward'*) exec /bin/sh -c "$2" ;;
  "uname -m") echo x86_64 ;;
  *'candidate=$(mktemp'*) cat >/dev/null ;;
  *'lf install server --profile-stdin'*) cat >/dev/null; exec '{lf}' server status ;;
  *'lf --version && lf machine id'*) '{lf}' --version && exec '{lf}' machine id ;;
  *"'server' 'connect'"*)
    [ ! -e '{pause_plan}' ] || [ "$RENTAL_FIXTURE_FINAL_DRAIN" = 1 ] || exit 255
    exec '{lf}' server connect ;;
  *"'session' 'export'"*)
    case "$2" in
      *"'--after'"*) [ ! -e '{pause_plan}' ] || exit 255 ;;
    esac
    exec /bin/sh -c "$2" ;;
  *"'machine' 'holdings'"*) exec /bin/sh -c "$2" ;;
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
    assert_success(&fixture.run(&["ondemand", "rm", "spare"]));
    assert_success(&fixture.run(&["ondemand", "max", "code", "2"]));
    let listings = fixture.json(&["ondemand", "list", "--json"]);
    assert_eq!(listings.as_array().unwrap().len(), 1);
    assert_eq!(listings[0]["name"], "code");
    assert_eq!(listings[0]["max_machines"], 2);

    let replay = Connection::open()
        .unwrap()
        .request_with_key(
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
    for args in [&["machine", "ls"][..], &["machine", "ls", "--json"][..]] {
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
    let failed_status = mini_cli(&["machine", "ls", "--check", "code-1", "--json"]);
    assert_success(&failed_status);
    let output = String::from_utf8(failed_status.stdout).unwrap();
    assert!(output.contains("needs-sign-in"), "{output}");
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
    let login = fixture.run(&["machine", "auth", "login", "github", "code-1"]);
    let refused = String::from_utf8_lossy(&login.stderr);
    assert!(!login.status.success());
    assert!(refused.contains("unreachable"), "{refused}");
    assert!(!refused.contains("is not added"), "{refused}");
    assert!(!refused.contains("fixture-lease-token"));

    // The laptop gives back a rental only the hub holds.
    assert_success(&fixture.run(&["machine", "ondemand", "end", "code-1"]));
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
        "flow show rental-check",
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
    let owned_by_rental = |store: &loopflow_storage::sqlite::SqliteStore,
                           task: &loopflow_model::id::WorkId| {
        store
            .saved_task_ownership(task)
            .unwrap()
            .1
            .owner
            .is_some_and(|owner| owner.machine.id.as_ref() == Some(&rented_id))
    };
    wait_for("the placement on the laptop", &|| {
        owned_by_rental(&local, &parent)
    });
    let resumed = fixture
        .command(&[
            "--agent",
            "claude",
            "--work",
            parent.as_str(),
            "resume",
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
                id: loopflow_model::id::WorkId::new(),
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

    // Both ownership transports must reach the rental without adding it locally.
    let tasks = [&in_wave, &standalone];
    for task in tasks {
        loopflow_execution::store::ownership::move_claim(&hub, task, &rented_id).unwrap();
    }
    wait_for("hub claims on the laptop and rental", &|| {
        tasks
            .into_iter()
            .all(|task| owned_by_rental(&local, task) && owned_by_rental(&rental_store, task))
    });
    assert!(local.saved_machine(&rented_id).unwrap().is_none());
    Connection::open()
        .unwrap()
        .request(loopflow::server::wire::Operation::Write(
            loopflow::lf::commands::write::Write::WorkUnassign {
                work_id: in_wave.clone(),
            },
        ))
        .unwrap();
    assert_success(&fixture.run(&["work", "unassign", standalone.as_str()]));
    for task in tasks {
        assert!(rental_store
            .saved_task_ownership(task)
            .unwrap()
            .1
            .owner
            .is_none());
    }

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
        .args(["machine", "ondemand", "end", "modal-1"])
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
        let listed = fixture.json(&["machine", "ls", "--json"]);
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
    assert_eq!(laptop(&["machine", "hub", "sync"]).trim(), "nothing unsent");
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
    laptop(&["machine", "hub", "sync"]);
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
    assert_eq!(laptop(&["machine", "hub", "sync"]).trim(), "nothing unsent");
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
    let mini = served_mini(&fixture);
    let _laptop = MachineServer::start_with_path(
        lf,
        &fixture.root.path().join("local"),
        &format!(
            "{}:/usr/bin:/bin",
            fixture.root.path().join("bin").display()
        ),
    );
    laptop(&["machine", "hub", "mini"]);
    laptop(&["machine", "hub", "sync"]);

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
            serde_json::json!({"number": 42, "url": url, "phase": phase, "merged_at": null}),
        );
        assert!(laptop(&["task", "list"]).contains(&format!(" · #42 {phase}")));
    };
    laptop(&["machine", "hub", "sync"]);
    shown("open");

    fs::write(flags.join("down"), "").unwrap();
    drop(mini);
    pr.merge_commit = Some("merged".into());
    plan.remote.update_task_pr(&pr).unwrap();
    shown("open");

    let _mini = served_mini(&fixture);
    fs::remove_file(flags.join("down")).unwrap();
    laptop(&["machine", "hub", "sync"]);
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
    plan.local.update_task_pr(&laptop_pr).unwrap();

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
                "phase": phase, "merged_at": null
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
    laptop(&["machine", "hub", "sync"]);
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
    laptop(&["machine", "hub", "sync"]);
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
        let result = laptop(&["machine", "hub", "sync"]);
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
    assert!(status.contains("lf repo --bind"), "{status}");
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
            run(&["machine", "hub", "sync"]);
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
            serde_json::from_str(&run(&["work", "pane", task.as_str(), "--json"])).unwrap();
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
        "- cmd: flow show offline-proof\n",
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
    let task = loopflow_model::id::WorkId::parse(created["task"]["id"].as_str().unwrap()).unwrap();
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
    let stopped = laptop(&["machine", "hub", "sync"]);
    assert!(!stopped.status.success());
    assert!(
        String::from_utf8_lossy(&stopped.stderr)
            .contains("only the Machine server syncs with a hub: Loopflow server unavailable"),
        "{}",
        String::from_utf8_lossy(&stopped.stderr)
    );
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
    ok(&["machine", "hub", "sync"]);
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
    assert!(!laptop(&["work", "link", "sync", &identifier])
        .status
        .success());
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
        serde_json::from_str(&ok(&["work", "pane", offline_task, "--json"])).unwrap();
    let execution = &local_work["execution"]["work"];
    assert_eq!(execution["graph"]["position"]["kind"], "at");
    assert_eq!(execution["graph"]["position"]["step"], "end");
    assert_eq!(execution["graph_processes"].as_array().unwrap().len(), 1);

    // The worker retries when mini answers again. Mini writes the page, but
    // the relay drops the reply and holds reconnects until we read the write.
    // An explicit failed exchange begins the retry window after the Graph.
    assert!(!laptop(&["work", "link", "sync", &identifier])
        .status
        .success());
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
    let offline_id = loopflow_model::id::WorkId::parse(offline_task).unwrap();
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

#[test]
fn teammate_held_task_refuses_run_until_claimed() {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::Operation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::RunAdmitRequest;

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let repo = &plan._repos[0];
    repo.create_file(".lf/graphs/demo.yaml", "- cmd: machine id\n");
    repo.stage_all();
    repo.commit("Report the executing Machine");
    repo.push();
    for (path, name, email) in [
        (&plan.remote_path, "Ada", "ada@test.com"),
        (&plan.local_path, "Grace", "grace@test.com"),
    ] {
        git(path, &["config", "user.name", name]);
        git(path, &["config", "user.email", email]);
    }
    let home = fixture.root.path().join("local");
    let mini = fixture.root.path().join("remote/store");
    let ada = |args: &[&str]| {
        fixture
            .command(args)
            .env("HOME", &mini)
            .env("LF_HOME", &mini)
            .current_dir(&plan.remote_path)
            .output()
            .unwrap()
    };
    let grace = |args: &[&str]| {
        fixture
            .command(args)
            .current_dir(&plan.local_path)
            .output()
            .unwrap()
    };
    let task = plan.task();
    let id = task.as_str();
    assert_success(&ada(&["work", "claim", id]));
    plan.exchange();
    let before = plan.local.saved_task_ownership(&task).unwrap();
    let work_id = loopflow_model::id::WorkId::parse(id).unwrap();
    let (_server, socket) = served(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    for write in [
        Write::RunAdmit(RunAdmitRequest {
            creation_id: "held".into(),
            work_id: work_id.clone(),
            machine: None,
            flow: None,
            from: None,
            agent: None,
            approve: false,
        }),
        Write::RunContinue {
            work_id: work_id.clone(),
            flow: None,
            from: None,
            agent: None,
            machine: None,
        },
        Write::WorkAuto {
            work_id,
            auto: true,
            reason: None,
            machine: None,
        },
    ] {
        let error = client
            .request(Operation::Write(write))
            .unwrap_err()
            .downcast::<Error>()
            .unwrap();
        assert_eq!(error.code, ErrorCode::Conflict, "{error:?}");
        let data = error.data.unwrap();
        assert_eq!(data["reason"], "held_by_another");
        assert_eq!(data["owner"]["person_key"], "ada@test.com");
    }
    let short = &id.trim_start_matches("task_")[..6];
    let claim = format!("lf work claim {short}");
    for args in [
        &["-b", "task", "run", id][..],
        &["run", id, "--request-id", "held"],
        &["run", id, "--pool", "lab"],
        &["run", id, "--rent", "lab"],
        &["task", "checkout", id],
        &["work", "update", id, "--auto", "on"],
    ] {
        let output = grace(args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && stderr.contains("Ada on mini") && stderr.contains(&claim),
            "{args:?}: {stderr}"
        );
    }
    for action in ["run", "checkout"] {
        let output = grace(&["task", action, id, "--explain", "--json"]);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(
            report["impediments"].to_string().contains(&claim),
            "{report}"
        );
    }
    assert_no_launch(&home, &plan.local_path);
    assert!(plan.local.task_auto(&task).unwrap().is_none());
    assert_eq!(plan.local.saved_task_ownership(&task).unwrap(), before);
    assert!(plan
        .remote
        .saved_task_ownership(&task)
        .unwrap()
        .1
        .superseded_by
        .is_none());
    assert_success(&grace(&["work", "claim", short]));
    plan.exchange();
    let output = ada(&["-b", "task", "run", id]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains("Grace on") && stderr.contains(&claim),
        "{stderr}"
    );
    assert!(plan
        .remote
        .task_steers(&task)
        .unwrap()
        .iter()
        .any(|s| s.text.contains(&claim)));
    let ran = grace(&["-b", "task", "run", id, "demo"]);
    assert_success(&ran);
    let laptop = plan.local.saved_local_machine().unwrap().id;
    assert!(String::from_utf8_lossy(&ran.stdout)
        .lines()
        .any(|line| line == laptop.as_str()));
    assert!(plan.local.task(&task).unwrap().unwrap().worktree.is_some());
    assert_success(&ada(&["work", "unassign", id]));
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
    grace(&["work", "link", "sync", &identifier]);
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
    grace(&["work", "link", "sync", &identifier]);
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
        "--cwd",
        plan.local_path.to_str().unwrap(),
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
        "--cwd",
        plan.local_path.to_str().unwrap(),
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
fn moving_from_an_unregistered_machine_names_the_owner_and_recovery_commands() {
    use loopflow_execution::store::{machines, ownership};
    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    let task = plan.local_task();
    let here = machines::local_machine(&plan.local).unwrap().id;
    let away = loopflow_execution::durable::MachineId::new();
    ownership::move_claim(&plan.local, &task, &away).unwrap();
    let before = ownership::task_ownership(&plan.local, &task).unwrap();
    let output = fixture.run(&[
        "--cwd",
        plan.local_path.to_str().unwrap(),
        "work",
        "move",
        task.as_str(),
        "--to",
        here.as_str(),
    ]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    for expected in [away.as_str(), "lf machine add", "lf work claim"] {
        assert!(error.contains(expected), "{error}");
    }
    assert_eq!(
        ownership::task_ownership(&plan.local, &task).unwrap(),
        before
    );
}

#[test]
fn machine_list_resolves_stored_and_local_defaults_and_reports_missing_machines() {
    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    let repo = plan.local_path.to_str().unwrap();
    loopflow_execution::test_support::seed_wave_project(&plan.local, repo, "owners").unwrap();
    let set = |args: &[&str]| {
        let mut command = vec!["--cwd", repo, "--work", "owners", "config", "set"];
        command.extend_from_slice(args);
        assert_success(&fixture.run(&command));
    };
    let list = || {
        let output = fixture.run(&["machine", "ls"]);
        assert_success(&output);
        String::from_utf8(output.stdout).unwrap()
    };
    let missing = loopflow_execution::durable::MachineId::new();
    set(&["machine.tasks", "mini"]);
    set(&["machine.session", missing.as_str()]);
    let text = list();
    assert!(text.contains("  Wave owners Tasks"), "{text}");
    assert!(
        text.contains(&format!(
            "Unregistered defaults\n  Wave owners Session  {missing}"
        )),
        "{text}"
    );
    let listed = fixture.json(&["machine", "ls", "--json"]);
    let machines = listed.as_array().unwrap();
    assert_eq!(machines.len(), 2);
    let mini = machines.iter().find(|m| m["label"] == "mini").unwrap();
    assert_eq!(mini["defaults"][0]["machine_id"], mini["id"]);
    assert_eq!(mini["defaults"][0]["setting"], "tasks");
    assert!(!listed.to_string().contains(missing.as_str()));
    set(&["--local", "machine.tasks", missing.as_str()]);
    let text = list();
    assert!(
        text.contains(&format!("  Wave owners Tasks  {missing}")),
        "{text}"
    );
    assert_eq!(text.matches("Wave owners Tasks").count(), 1);
    set(&["--local", "machine.tasks", "mini"]);
    let filtered = fixture.run(&["machine", "ls", "mini"]);
    assert_success(&filtered);
    let text = String::from_utf8(filtered.stdout).unwrap();
    assert!(text.contains("  Wave owners Tasks"), "{text}");
    assert!(!text.contains("Unregistered defaults"));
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
        "--cwd",
        plan.local_path.to_str().unwrap(),
        "--work",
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

fn move_session_to_mini(fixture: &Machines, worktree: &Path, id: &str) {
    let packet = fixture
        .command(&["session", "send", id, "--to", "mini"])
        .current_dir(worktree)
        .output()
        .unwrap();
    assert_success(&packet);
    let input = tempfile::tempfile().unwrap();
    let mut writer = input.try_clone().unwrap();
    writer.write_all(&packet.stdout).unwrap();
    use std::io::Seek;
    writer.rewind().unwrap();
    // Receive does not need a checkout. Its packet selects or clones the repository.
    let arrived = fixture
        .command(&["--machine", "mini", "session", "receive"])
        .stdin(input)
        .output()
        .unwrap();
    assert_success(&arrived);
}

#[test]
fn explicitly_moved_session_resumes_on_its_new_machine() {
    let fixture = preview_machines();
    let mini = fixture.json(&["machine", "ls", "--json"])[0]["id"]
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

    move_session_to_mini(&fixture, &worktree, &session);
    let moved = fixture.run(&[
        "--machine",
        "mini",
        "session",
        "resume",
        &session,
        "--prepare",
        "--json",
    ]);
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
        .args(["wt", "ls", "--json"])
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
        .command(&["session", "send", &session, "--to", "mini"])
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
) -> (loopflow_model::id::WorkId, std::path::PathBuf) {
    let task = plan.task();
    plan.exchange();
    let worktree = place(plan, &task, branch);
    (task, worktree)
}

/// Check `task` out on the laptop, owned there.
fn place(plan: &SharedPlan, task: &loopflow_model::id::WorkId, branch: &str) -> std::path::PathBuf {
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

/// The Task stopped at `explore` of a captured graph it took up.
fn at_explore(db: &Path, task: &loopflow_model::id::WorkId) {
    let graph = serde_json::json!({"name": "feature", "steps": [
        {"Skill": {"skill": {"name": "explore"}, "id": null, "sources": []}},
        {"Breakpoint":{"name":"after-explore","sources":[]}}
    ]});
    let db = rusqlite::Connection::open(db).unwrap();
    db.execute(
        "INSERT INTO runs(task_id,graph,step,run_start,lf_process_id,updated_at) VALUES(?1,?2,'explore','{\"index\":0}',?3,1)",
        rusqlite::params![task.as_str(), graph.to_string(), loopflow_model::id::LfProcessId::new()],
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
    plan.local.set_work_attended(&task, true, None).unwrap();
    let opened = plan.local.task_open_at(&task).unwrap();
    plan.local
        .save_steer(
            &loopflow_model::durable::WorkRef::Task(task.clone()),
            &loopflow_model::durable::Author::Named("Jack".into()),
            "keep existing session keys valid",
        )
        .unwrap();

    let selector = plan.local.task(&task).unwrap().unwrap().identifier;
    let output = fixture
        .command(&["work", "move", &selector, "--to", "mini", "--json"])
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
        .command(&["--work", task.as_str(), "resume", "--prepare", "--json"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&resumed);
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(resumed["id"], session.as_str());
    assert_eq!(resumed["workspace"]["machine_id"], mini.as_str());
}

#[test]
fn task_move_carries_unread_ancestor_direction() {
    use loopflow_model::durable::{Author, WorkRef};
    use loopflow_model::id::WorkId;
    use loopflow_storage::address::CanonicalRepo;
    use loopflow_storage::sqlite::SqliteStore;
    use loopflow_storage::steer::SteerDeliveryMode::Immediate;
    use loopflow_storage::test_fixture::{attach_steer_session, conversation};

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let sibling = plan.task();
    let (task, worktree) = placed_task(&plan, "carry-direction");
    at_explore(&fixture.root.path().join("local/loopflow.db"), &task);
    let wave = plan.remote.task(&task).unwrap().unwrap().wave_id.unwrap();
    let thread = "0199a213-81c0-7800-8aa1-bbab2a035a62";
    let session = claude_conversation(&fixture, &worktree, thread);
    let other = plan
        .remote
        .create_task(&loopflow_execution::work::task::NewTask {
            parent_task_id: None,
            repository_id: plan.repository.clone(),
            id: WorkId::new(),
            project_id: None,
            title: "Outside billing".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap();

    let worker = |store: &SqliteStore, repo: &Path, task: &WorkId| {
        let mut worker = conversation(None, Some(task.clone()), None);
        worker.repo = Some(repo.to_str().unwrap().into());
        worker.cwd = repo.into();
        worker.input_published = true;
        store.create_session_prepared(worker, None).unwrap().id
    };
    let local_sibling = worker(&plan.local, &plan.local_path, &sibling);
    let remote_sibling = worker(&plan.remote, &plan.remote_path, &sibling);
    let outside = worker(&plan.remote, &plan.remote_path, &other.id);
    let wave_steer = |text| {
        plan.local
            .save_wave_steer(&wave, "Jack", text, Immediate)
            .unwrap()
    };
    let seen = wave_steer("already delivered");
    assert_eq!(
        plan.local
            .take_session_steers(&session, "Jack", "next")
            .unwrap()[0],
        seen
    );
    let task_steer = |task: &WorkId, text| {
        plan.local
            .save_steer(&WorkRef::Task(task.clone()), &Author::User, text)
            .unwrap()
    };
    let withdrawn = wave_steer("withdrawn");
    let cancelled = task_steer(&task, "cancelled");
    for steer in [&withdrawn, &cancelled] {
        assert!(matches!(
            plan.local.retract_steer(&steer.id).unwrap(),
            Some(loopflow_storage::steer::SteerRetraction::Retracted { .. })
        ));
    }
    let private = plan
        .local
        .save_session_steer(&session, "Jack", "private", Immediate)
        .unwrap();
    let unrelated = task_steer(&sibling, "sibling only");
    let ancestor = wave_steer("invoices before refunds");
    let repo = plan
        .local
        .save_repository_steer(
            &CanonicalRepo::from_canonical_path(plan.local_path.clone()),
            "Jack",
            "keep receipts",
            Immediate,
        )
        .unwrap();
    let direct = task_steer(&task, "check totals");
    let packet = plan.local.pending_task_steers(&task).unwrap();
    assert_eq!(packet.len(), 3);
    assert!(plan.remote.pending_task_steers(&task).unwrap().is_empty());

    let frozen = retry_move_after_lost_reply(&fixture, &plan, &task, &session);
    assert_eq!(frozen.task.unwrap().steers, packet);
    let moved = plan.remote.session(&session).unwrap().unwrap();
    assert_eq!(moved.task_id.as_ref(), Some(&task));
    assert_eq!(plan.remote.pending_task_steers(&task).unwrap(), packet);
    for skipped in [&seen, &withdrawn, &cancelled, &private, &unrelated] {
        assert!(plan
            .remote
            .steer_by_source(&skipped.source, &skipped.revision)
            .unwrap()
            .is_none());
    }

    let started_at = loopflow_execution::process::OsProcess::read(std::process::id())
        .unwrap()
        .unwrap()
        .started_at;
    let deliver = |store: &SqliteStore, id: &str, thread: &str| {
        let adapter = attach_steer_session(store, id, thread, started_at);
        let (steers, remaining) = store.claim_session_steers(&adapter, thread).unwrap();
        assert_eq!(remaining, 0);
        let ids = steers.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        store.deliver_session_steers(id, &ids).unwrap();
        assert!(store
            .claim_session_steers(&adapter, thread)
            .unwrap()
            .0
            .is_empty());
        steers
            .into_iter()
            .map(|s| (s.source, s.revision))
            .collect::<Vec<_>>()
    };
    let key = |s: &loopflow_storage::steer::Steer| (s.source.clone(), s.revision.clone());
    assert_eq!(
        deliver(&plan.remote, &session, thread),
        [key(&ancestor), key(&repo), key(&direct)]
    );
    assert_eq!(
        deliver(&plan.local, &local_sibling, "local-sibling"),
        [key(&seen), key(&unrelated), key(&ancestor), key(&repo)]
    );
    assert!(!plan
        .remote
        .has_steers_to_wake(&remote_sibling, true)
        .unwrap());
    assert_eq!(
        deliver(&plan.remote, &remote_sibling, "remote-sibling"),
        [key(&ancestor), key(&repo)]
    );
    assert_eq!(deliver(&plan.remote, &outside, "outside"), [key(&repo)]);
}

fn retry_move_after_lost_reply(
    fixture: &Machines,
    plan: &SharedPlan,
    task: &loopflow_model::id::WorkId,
    session: &str,
) -> loopflow_execution::ops::work_move::packet::Move {
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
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
    let sent = plan.local.task_move_in_flight(task).unwrap().unwrap();
    let loopflow_storage::sqlite::work_moves::MoveStage::Sent { packet } = sent.stage else {
        panic!("the dropped reply should leave the sent packet frozen");
    };
    let first = plan.remote.task_arrival_on(task, &mini).unwrap().unwrap();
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
        plan.remote.task_arrival_on(task, &mini).unwrap(),
        Some(first)
    );
    assert!(plan.local.task_move_in_flight(task).unwrap().is_none());
    let remote_db =
        rusqlite::Connection::open(fixture.root.path().join("remote/store/loopflow.db")).unwrap();
    for (sql, key) in [
        (
            "SELECT count(*) FROM work_moves WHERE work_id=?1",
            task.as_str(),
        ),
        ("SELECT count(*) FROM runs WHERE task_id=?1", task.as_str()),
        (
            "SELECT count(*) FROM workspaces WHERE work_id=?1",
            task.as_str(),
        ),
        ("SELECT count(*) FROM agent_sessions WHERE id=?1", session),
    ] {
        let count: i64 = remote_db.query_row(sql, [key], |row| row.get(0)).unwrap();
        assert_eq!(count, 1, "{sql}");
    }
    serde_json::from_str(&packet).unwrap()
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
    let retry = format!("lf work move {name} --to mini");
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
    for args in [&["task", "list"][..], &["machine", "ls"][..]] {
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
    // Staging materialized the worktree on disk, but the transcript failure
    // aborted before atomic SQLite commit: zero stranded target rows.
    let staged_worktrees = git_worktree_paths(&plan.remote_path);
    assert_eq!(
        staged_worktrees.len(),
        2,
        "staged checkout worktree should exist on disk: {staged_worktrees:?}"
    );
    assert_eq!(plan.remote.task(&task).unwrap().unwrap().worktree, None);
    assert!(
        loopflow_execution::store::ownership::task_ownership(&plan.remote, &task)
            .unwrap()
            .owner
            .is_none()
    );
    assert_eq!(plan.remote.task_arrival_on(&task, &mini).unwrap(), None);
    assert!(plan.remote.session(&session).unwrap().is_none());
    let remote_db =
        rusqlite::Connection::open(fixture.root.path().join("remote/store/loopflow.db")).unwrap();
    assert_row_counts(
        &remote_db,
        0,
        &[
            (
                "SELECT count(*) FROM work_moves WHERE work_id=?1 AND state='arrived'",
                task.as_str(),
            ),
            ("SELECT count(*) FROM runs WHERE task_id=?1", task.as_str()),
            (
                "SELECT count(*) FROM workspaces WHERE work_id=?1",
                task.as_str(),
            ),
            (
                "SELECT count(*) FROM agent_sessions WHERE id=?1",
                session.as_str(),
            ),
        ],
    );

    fs::remove_file(&blocked).unwrap();
    let retried = fixture
        .command(&["task", "move", task.as_str(), "--machine", "mini"])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&retried);
    assert!(plan.remote.task_arrival_on(&task, &mini).unwrap().is_some());
    assert_eq!(
        git_worktree_paths(&plan.remote_path),
        staged_worktrees,
        "retry should reuse the staged git worktree on disk"
    );
    let arrived_worktree = plan
        .remote
        .task(&task)
        .unwrap()
        .unwrap()
        .worktree
        .expect("retry commits workspace placement");
    assert!(staged_worktrees.contains(&arrived_worktree));
    let arrived = plan.remote.session(&session).unwrap().unwrap();
    let project = fixture
        .root
        .path()
        .join("remote/.claude/projects")
        .join(claude_project(&arrived.cwd));
    assert!(project.join(format!("{conversation}.jsonl")).is_file());
    assert_row_counts(
        &remote_db,
        1,
        &[
            (
                "SELECT count(*) FROM work_moves WHERE work_id=?1",
                task.as_str(),
            ),
            (
                "SELECT count(*) FROM workspaces WHERE work_id=?1",
                task.as_str(),
            ),
            (
                "SELECT count(*) FROM agent_sessions WHERE id=?1",
                session.as_str(),
            ),
        ],
    );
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
        retry.starts_with(&format!("work move {identifier} --to ")),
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
    let machines = laptop(&["machine", "ls"]);
    assert!(
        machines.contains(&format!("  {identifier} since ")),
        "{machines}"
    );
    let listed = fixture.json(&["machine", "ls", "mini", "--json"]);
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

/// Run the command on mini itself, with a return SSH route to the laptop.
fn move_from_mini(
    fixture: &Machines,
    plan: &SharedPlan,
    task: &loopflow_model::id::WorkId,
) -> Output {
    mini_command(fixture, &["work", "move", task.as_str(), "--to", "laptop"])
        .env(
            "PATH",
            format!(
                "{}:/usr/bin:/bin",
                fixture.root.path().join("remote/bin").display()
            ),
        )
        .current_dir(&plan.remote_path)
        .output()
        .unwrap()
}

fn paired_machines() -> (Machines, SharedPlan) {
    use loopflow_execution::store::machines;
    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let laptop = machines::local_machine(&plan.local).unwrap();
    machines::add_machine(&plan.remote, &laptop.id, "laptop", "laptop").unwrap();
    let root = fixture.root.path();
    let home = root.join("local");
    fs::create_dir_all(home.join("bin")).unwrap();
    let lf = env!("CARGO_BIN_EXE_lf");
    executable(
        &home.join("bin/lf"),
        &format!(
            r#"#!/bin/sh
if [ -e "$0.refuse" ]; then
    case "$*" in *--check*) ;; *'session receive'*) exit 1;; esac
fi
export LF_HOME='{}' LF_BIN='{lf}'
exec '{lf}' "$@"
"#,
            home.display()
        ),
    );
    ssh_to_home(&root.join("remote/bin/ssh"), &home);
    (fixture, plan)
}

fn refuse_push_on_mini(fixture: &Machines, plan: &SharedPlan, task: &loopflow_model::id::WorkId) {
    let hook = plan.remote_path.join(".git/hooks/pre-push");
    executable(&hook, "#!/bin/sh\necho 'push refused' >&2\nexit 1\n");
    let failed = move_from_mini(fixture, plan, task);
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        !failed.status.success() && stderr.contains("push refused"),
        "{stderr}"
    );
    fs::remove_file(hook).unwrap();
}

fn assert_retry_arrives(
    fixture: &Machines,
    plan: &SharedPlan,
    task: &loopflow_model::id::WorkId,
    notes: &str,
) {
    assert_success(&move_from_mini(fixture, plan, task));
    assert!(plan.remote.task_move_in_flight(task).unwrap().is_none());
    assert!(plan.local.task_claimed_here(task).unwrap());
    assert_eq!(plan.local.latest_interrupt_id(task).unwrap(), 0);
    assert!(plan.local.pending_task_steers(task).unwrap().is_empty());
    assert_success(
        &fixture
            .command(&["work", "checkout", task.as_str()])
            .current_dir(&plan.local_path)
            .output()
            .unwrap(),
    );
    let here = plan.local.task(task).unwrap().unwrap().worktree.unwrap();
    assert_eq!(fs::read_to_string(here.join("notes.txt")).unwrap(), notes);
}

#[test]
fn a_move_from_peer_after_hand_back_arrives_without_hub_sync() {
    let (fixture, plan) = paired_machines();
    let (task, here) = placed_task(&plan, "bounce");
    fs::write(here.join("notes.txt"), "before bounce\n").unwrap();
    assert_success(
        &fixture
            .command(&["work", "move", task.as_str(), "--to", "mini"])
            .current_dir(&plan.local_path)
            .output()
            .unwrap(),
    );

    // A different commit would require an explicit sync of the existing checkout.
    refuse_push_on_mini(&fixture, &plan, &task);
    assert_retry_arrives(&fixture, &plan, &task, "before bounce\n");
}

fn sent_move_after_hand_back(fixture: &Machines, plan: &SharedPlan) -> loopflow_model::id::WorkId {
    let task = plan.task();
    assert_success(
        &mini_command(fixture, &["work", "checkout", task.as_str()])
            .current_dir(&plan.remote_path)
            .output()
            .unwrap(),
    );
    plan.exchange();
    let checkout = plan.remote.task(&task).unwrap().unwrap().worktree.unwrap();
    fs::write(checkout.join("notes.txt"), "from mini\n").unwrap();
    refuse_push_on_mini(fixture, plan, &task);

    let root = fixture.root.path();
    let refuse = root.join("local/bin/lf.refuse");
    fs::write(&refuse, "").unwrap();
    assert!(!move_from_mini(fixture, plan, &task).status.success());
    fs::remove_file(refuse).unwrap();
    task
}

#[test]
fn a_move_from_peer_distinguishes_missing_ancestry_from_lost_race() {
    use loopflow_storage::sqlite::{task_ownership, work_moves::MoveStage};
    use std::io::Seek;

    let (fixture, plan) = paired_machines();
    let task = sent_move_after_hand_back(&fixture, &plan);
    let before = plan.local.saved_task_ownership(&task).unwrap();
    let sent = plan.remote.task_move_in_flight(&task).unwrap().unwrap();
    let MoveStage::Sent { packet } = sent.stage else {
        panic!("expected a sent move")
    };
    let mut packet: Value = serde_json::from_str(&packet).unwrap();
    packet["task"]
        .as_object_mut()
        .unwrap()
        .remove("ownership_log");
    let mut claim =
        task_ownership::parse_marker(packet["task"]["ownership_marker"].as_str().unwrap()).unwrap();
    let receive = |packet: &Value| {
        let mut input = tempfile::tempfile().unwrap();
        serde_json::to_writer(&mut input, packet).unwrap();
        input.rewind().unwrap();
        let output = fixture
            .command(&["session", "receive", "--receipt"])
            .current_dir(&plan.local_path)
            .stdin(input)
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success(), "{stderr}");
        assert_eq!(plan.local.saved_task_ownership(&task).unwrap(), before);
        assert_eq!(plan.local.move_arrival(&sent.move_id).unwrap(), None);
        assert!(!plan.local.task_checkout_ready(&task).unwrap());
        stderr
    };
    let missing = claim.seen.as_ref().unwrap();
    let stderr = receive(&packet);
    assert!(
        stderr.contains(&format!("has not received ownership entry {missing}"))
            && stderr.contains("The move can arrive once"),
        "{stderr}"
    );

    // A concurrent root saw no claim at all.
    claim.seen = Some(claim.id.clone());
    packet["task"]["ownership_marker"] = task_ownership::marker(&claim).unwrap().into();
    let stderr = receive(&packet);
    assert!(
        stderr.contains("claimed it first")
            && stderr.contains("Running the move again cannot arrive"),
        "{stderr}"
    );
}

#[test]
fn a_move_from_peer_resends_the_full_log_after_upgrade() {
    let (fixture, plan) = paired_machines();
    let task = sent_move_after_hand_back(&fixture, &plan);
    // Leave the retry in sent with the marker-only packet a released sender saved.
    let root = fixture.root.path();
    let db = rusqlite::Connection::open(root.join("remote/store/loopflow.db")).unwrap();
    let changed = db.execute(
        "UPDATE work_moves SET packet_json=json_remove(packet_json,'$.task.ownership_log')
         WHERE work_id=?1 AND state='sent' AND json_array_length(packet_json,'$.task.ownership_log') > 1",
        [task.as_str()],
    ).unwrap();
    assert_eq!(changed, 1);
    assert_retry_arrives(&fixture, &plan, &task, "from mini\n");
}

#[test]
fn a_move_from_peer_pulls_a_new_task_on_the_destination() {
    use loopflow_test_support::MachineServer;
    let (fixture, plan) = paired_machines();
    let root = fixture.root.path();
    let lf = env!("CARGO_BIN_EXE_lf");
    let _mini = MachineServer::start(lf, &root.join("remote/store"));
    let _laptop = MachineServer::start_with_path(
        lf,
        &root.join("local"),
        &format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    // Configure the hub without waking the background poller. The first
    // explicit exchange should come from the destination's receive check.
    let mini = plan.remote.saved_local_machine().unwrap();
    loopflow_execution::ops::plan_hub::set_hub(&plan.local, Some(&mini.id)).unwrap();
    let task = plan.task();
    assert!(plan.local.task(&task).unwrap().is_none());
    assert_success(&move_from_mini(&fixture, &plan, &task));
    assert!(plan.local.task(&task).unwrap().is_some());
    assert!(plan.remote.task_move_in_flight(&task).unwrap().is_none());
}

/// A laptop whose plan is on mini, its hub, the same person on both
/// Machines, and a Task the laptop created. Mini has no checkout of the
/// repository yet, so the Task waits on the laptop to be sent.
fn hub_plan_task(
    fixture: &Machines,
) -> (
    loopflow_test_support::TestRepo,
    loopflow_model::id::WorkId,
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
    let task = loopflow_model::id::WorkId::parse(created["task"]["id"].as_str().unwrap()).unwrap();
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
    use loopflow_execution::process::os_process::run_evidence;
    use loopflow_execution::store::ProcessIdentityEvidence;

    let fixture = preview_machines();
    let lf = env!("CARGO_BIN_EXE_lf");
    let local_home = fixture.root.path().join("local");
    let remote_user_home = fixture.root.path().join("remote");
    let remote_home = remote_user_home.join("store");
    let _laptop = loopflow_test_support::MachineServer::start_with_path(
        lf,
        &local_home,
        &format!(
            "{}:/usr/bin:/bin",
            fixture.root.path().join("bin").display()
        ),
    );
    // The SSH command and the server run as the same Git user on mini.
    let _mini = loopflow_test_support::MachineServer::start_with_env(
        lf,
        &remote_home,
        "/usr/bin:/bin",
        &[("HOME", remote_user_home.as_os_str())],
    );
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

    let mini = loopflow_execution::store::open_sqlite(&remote_db).unwrap();
    assert!(
        !mini.task_claimed_here(&task).unwrap(),
        "mini still holds the claim required for recovery"
    );
    if let Some(row) = mini.task_graph_row(&task).unwrap() {
        assert_eq!(
            run_evidence(&row.open_processes),
            ProcessIdentityEvidence::Dead
        );
    }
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
    let retry = format!("lf work move {name} --to mini");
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
        let private = loopflow_execution::config::files::private_file(path)
            .unwrap()
            .path;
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
    use loopflow_execution::process::os_process::run_evidence;
    use loopflow_execution::store::ProcessIdentityEvidence;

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
    let evidence = plan
        .remote
        .task_graph_row(&task)
        .unwrap()
        .map_or(ProcessIdentityEvidence::Dead, |row| {
            run_evidence(&row.open_processes)
        });
    assert_eq!(
        evidence,
        ProcessIdentityEvidence::Dead,
        "mini's Graph must have stopped"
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
    task: &loopflow_model::id::WorkId,
    worktree: &Path,
) -> std::process::Child {
    start_gated_hold_run(fixture, task, task, worktree)
}

/// Run a 3-step route (`task status`, `task wait <gate>`, `breakpoint: demo`)
/// on the laptop and return once `task wait` (node 1) is live. Completing
/// `gate` on the destination lets node 1 finish immediately and park at `demo`.
fn start_gated_hold_run(
    fixture: &Machines,
    task: &loopflow_model::id::WorkId,
    gate: &loopflow_model::id::WorkId,
    worktree: &Path,
) -> std::process::Child {
    fs::create_dir_all(worktree.join(".lf/graphs")).unwrap();
    fs::write(
        worktree.join(".lf/graphs/hold.yaml"),
        // A first step that finishes, so restarting at the stopped step differs
        // from restarting the route.
        format!(
            "- cmd: task status {task}\n- cmd: task wait {gate} --timeout 120s\n- breakpoint: demo\n"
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

fn assert_row_counts(db: &rusqlite::Connection, expected: i64, checks: &[(&str, &str)]) {
    for &(sql, key) in checks {
        let count: i64 = db.query_row(sql, [key], |row| row.get(0)).unwrap();
        assert_eq!(count, expected, "{sql}");
    }
}

/// Wrap the remote `lf` shim so `session receive --receipt` commits on mini
/// then drops its reply; returns `(path, original_script)` to restore transport.
fn drop_remote_arrival_reply(fixture: &Machines) -> (std::path::PathBuf, String) {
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
    (remote_lf, working)
}

fn git_worktree_paths(repo: &Path) -> Vec<std::path::PathBuf> {
    git(repo, &["worktree", "list", "--porcelain"])
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(|path| std::path::PathBuf::from(path).canonicalize().unwrap())
        .collect()
}

fn step_executions(db: &Path, task: &loopflow_model::id::WorkId, node: i64) -> i64 {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM run_steps s
             JOIN run_attempts g ON g.lf_process_id=s.graph_lf_process_id
             WHERE g.task_id=?1 AND s.node=?2",
            rusqlite::params![task.as_str(), node],
            |row| row.get(0),
        )
        .unwrap()
}

fn wait_for_parked_breakpoint(
    store: &loopflow_storage::sqlite::SqliteStore,
    db: &Path,
    task: &loopflow_model::id::WorkId,
) -> loopflow_storage::sqlite::task_work::SavedTaskGraphRow {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        if let Some(row) = store.task_graph_row(task).unwrap() {
            if row.breakpoint.is_some() && live_graph(db, task).is_none() {
                return row;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!(
        "Task {task} never parked at a breakpoint; current row: {:?}, live_graph: {:?}",
        store.task_graph_row(task).unwrap(),
        live_graph(db, task)
    );
}

/// End-to-end Q4a proof: a Task with a live 3-step Run, bound Session, and
/// direct/Wave/repository unread steers plus consumed/retracted/private/unrelated
/// steers survives both an interrupted placement (before arrival receipt) and a
/// subsequent lost arrival reply after target progress. Retrying from the source
/// settles cleanly with a single owner, zero rewind, one Run execution of the
/// stopped step, one steer delivery, zero leaked or re-created steers, and
/// preserved sibling/outside steer scopes.
#[test]
fn moved_run_resumes_once_after_interrupted_placement_and_lost_reply() {
    use loopflow_execution::ops::work_move::packet::Move;
    use loopflow_execution::process::os_process::run_evidence;
    use loopflow_execution::store::{machines, ownership};
    use loopflow_model::durable::{Author, WorkRef};
    use loopflow_model::id::WorkId;
    use loopflow_storage::address::CanonicalRepo;
    use loopflow_storage::records::ProcessIdentityEvidence;
    use loopflow_storage::sqlite::work_moves::MoveStage;
    use loopflow_storage::sqlite::SqliteStore;
    use loopflow_storage::steer::SteerDeliveryMode::Immediate;
    use loopflow_storage::test_fixture::{attach_steer_session, conversation};

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let lf = env!("CARGO_BIN_EXE_lf");
    let local_home = fixture.root.path().join("local");
    let remote_home = fixture.root.path().join("remote/store");
    let remote_db_path = remote_home.join("loopflow.db");
    let _laptop = loopflow_test_support::MachineServer::start(lf, &local_home);
    let _mini = loopflow_test_support::MachineServer::start(lf, &remote_home);
    let _ended = EndRecorded(vec![local_home.clone(), remote_home.clone()]);

    let mini = machines::local_machine(&plan.remote).unwrap().id;
    let sibling = plan.task();
    let gate = plan.task();
    let (task, worktree) = placed_task(&plan, "q4a-resumes-once");
    let wave = plan.remote.task(&task).unwrap().unwrap().wave_id.unwrap();
    let thread = "0199a213-81c0-7800-8aa1-bbab2a035a71";
    let session = claude_conversation(&fixture, &worktree, thread);
    let other = plan
        .remote
        .create_task(&loopflow_execution::work::task::NewTask {
            parent_task_id: None,
            repository_id: plan.repository.clone(),
            id: WorkId::new(),
            project_id: None,
            title: "Outside billing".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap();

    let worker = |store: &SqliteStore, repo: &Path, work_task: &WorkId| {
        let mut worker = conversation(None, Some(work_task.clone()), None);
        worker.repo = Some(repo.to_str().unwrap().into());
        worker.cwd = repo.into();
        worker.input_published = true;
        store.create_session_prepared(worker, None).unwrap().id
    };
    let local_sibling = worker(&plan.local, &plan.local_path, &sibling);
    let remote_sibling = worker(&plan.remote, &plan.remote_path, &sibling);
    let outside = worker(&plan.remote, &plan.remote_path, &other.id);

    let wave_steer = |text| {
        plan.local
            .save_wave_steer(&wave, "Jack", text, Immediate)
            .unwrap()
    };
    let seen = wave_steer("already delivered");
    assert_eq!(
        plan.local
            .take_session_steers(&session, "Jack", "next")
            .unwrap()[0],
        seen
    );
    let task_steer = |work_task: &WorkId, text| {
        plan.local
            .save_steer(&WorkRef::Task(work_task.clone()), &Author::User, text)
            .unwrap()
    };
    let withdrawn = wave_steer("withdrawn");
    let cancelled = task_steer(&task, "cancelled");
    for steer in [&withdrawn, &cancelled] {
        assert!(matches!(
            plan.local.retract_steer(&steer.id).unwrap(),
            Some(loopflow_storage::steer::SteerRetraction::Retracted { .. })
        ));
    }
    let private = plan
        .local
        .save_session_steer(&session, "Jack", "private", Immediate)
        .unwrap();
    let unrelated = task_steer(&sibling, "sibling only");
    let ancestor = wave_steer("invoices before refunds");
    let repo = plan
        .local
        .save_repository_steer(
            &CanonicalRepo::from_canonical_path(plan.local_path.clone()),
            "Jack",
            "keep receipts",
            Immediate,
        )
        .unwrap();
    let direct = task_steer(&task, "check totals");
    let packet_steers = plan.local.pending_task_steers(&task).unwrap();
    assert_eq!(packet_steers.len(), 3);
    assert!(plan.remote.pending_task_steers(&task).unwrap().is_empty());

    // Start the 3-step live Run on the laptop; node 0 completes and node 1 holds.
    let mut run = start_gated_hold_run(&fixture, &task, &gate, &worktree);
    fs::write(worktree.join("step-edit.txt"), "halfway\n").unwrap();

    // Step 1: Interrupt after checkout placement, before arrival receipt (blocked `.claude`).
    let blocked = fixture.root.path().join("remote/.claude");
    fs::write(&blocked, "blocks the transcript directory").unwrap();
    let move_args = ["task", "move", task.as_str(), "--machine", "mini"];
    let run_move = || {
        fixture
            .command(&move_args)
            .current_dir(&plan.local_path)
            .output()
            .unwrap()
    };
    let failed_placement = run_move();
    assert!(
        exits_within_ten_seconds(&mut run),
        "laptop Run outlived its stop during move"
    );
    assert!(!failed_placement.status.success());
    let row = plan.local.task_graph_row(&task).unwrap().unwrap();
    assert_eq!(
        run_evidence(&row.open_processes),
        ProcessIdentityEvidence::Dead
    );

    let sent = plan.local.task_move_in_flight(&task).unwrap().unwrap();
    let MoveStage::Sent { packet } = &sent.stage else {
        panic!(
            "interrupted placement should leave frozen Sent packet: {:?}",
            sent.stage
        );
    };
    let frozen: Move = serde_json::from_str(packet).unwrap();
    let frozen_task = frozen.task.as_ref().expect("Task move payload");
    assert_eq!(frozen_task.steers, packet_steers);
    assert!(frozen_task.stopped.is_some());
    assert!(
        frozen_task
            .graph
            .as_ref()
            .and_then(|graph| graph.run_start.as_ref())
            .is_some(),
        "frozen move must carry run_start cursor"
    );

    // Checkout worktree was staged on disk, while target DB has zero stranded state.
    let staged_worktrees = git_worktree_paths(&plan.remote_path);
    assert_eq!(staged_worktrees.len(), 2, "{staged_worktrees:?}");
    assert_eq!(plan.remote.task(&task).unwrap().unwrap().worktree, None);
    assert!(ownership::task_ownership(&plan.remote, &task)
        .unwrap()
        .owner
        .is_none());
    assert_eq!(plan.remote.task_arrival_on(&task, &mini).unwrap(), None);
    assert_eq!(plan.remote.move_arrival(&sent.move_id).unwrap(), None);
    assert!(plan.remote.task_graph_record(&task).unwrap().is_none());
    assert!(plan.remote.pending_task_steers(&task).unwrap().is_empty());
    assert!(plan.remote.session(&session).unwrap().is_none());
    let remote_db = rusqlite::Connection::open(&remote_db_path).unwrap();
    assert_row_counts(
        &remote_db,
        0,
        &[
            (
                "SELECT count(*) FROM work_moves WHERE work_id=?1 AND state='arrived'",
                task.as_str(),
            ),
            ("SELECT count(*) FROM runs WHERE task_id=?1", task.as_str()),
            (
                "SELECT count(*) FROM run_attempts WHERE task_id=?1",
                task.as_str(),
            ),
            (
                "SELECT count(*) FROM workspaces WHERE work_id=?1",
                task.as_str(),
            ),
            (
                "SELECT count(*) FROM agent_sessions WHERE id=?1",
                session.as_str(),
            ),
        ],
    );
    let steer_rows_before: i64 = remote_db
        .query_row("SELECT count(*) FROM steers", [], |row| row.get(0))
        .unwrap();
    assert_eq!(steer_rows_before, 0);

    // Step 2: Unblock `.claude`, then drop the arrival reply AFTER target commits receipt.
    fs::remove_file(&blocked).unwrap();
    let (remote_lf, working) = drop_remote_arrival_reply(&fixture);
    let dropped_reply = run_move();
    assert!(!dropped_reply.status.success());

    let still_sent = plan.local.task_move_in_flight(&task).unwrap().unwrap();
    assert_eq!(still_sent.move_id, sent.move_id);
    assert_eq!(plan.local.move_arrival(&sent.move_id).unwrap(), None);
    let first = plan.remote.task_arrival_on(&task, &mini).unwrap().unwrap();
    assert_eq!(first.move_id, sent.move_id);
    assert_eq!(
        ownership::task_ownership(&plan.remote, &task)
            .unwrap()
            .owner
            .unwrap()
            .machine
            .id,
        Some(mini.clone())
    );
    assert_eq!(
        git_worktree_paths(&plan.remote_path),
        staged_worktrees,
        "retry reused staged git worktree"
    );
    let arrived_session = plan.remote.session(&session).unwrap().unwrap();
    assert_eq!(arrived_session.task_id.as_ref(), Some(&task));
    assert_eq!(
        plan.remote.pending_task_steers(&task).unwrap(),
        packet_steers
    );
    assert!(live_graph(&remote_db_path, &task).is_none());
    let arrived_graph = plan.remote.task_graph_record(&task).unwrap().unwrap();
    assert!(
        plan.remote
            .moved_run_awaiting_continuation(&task, &sent.move_id, &arrived_graph)
            .unwrap(),
        "untouched arrived Run should be awaiting single continuation"
    );
    assert_eq!(
        remote_db
            .query_row(
                "SELECT count(*) FROM run_attempts WHERE task_id=?1",
                [task.as_str()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        0
    );

    // Step 3: Target advances the Run once (node 1 completes and parks at `demo`)
    // and delivers steers once to the moved Session.
    executable(&remote_lf, &working);
    let remote_gate = plan.remote.task(&gate).unwrap().unwrap();
    plan.remote
        .complete_task_now(&remote_gate, None, None)
        .unwrap();
    let advance = fixture
        .command(&["--machine", "mini", "task", "run", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert_success(&advance);
    let parked = wait_for_parked_breakpoint(&plan.remote, &remote_db_path, &task);
    assert_eq!(parked.step, "demo", "expected parked demo step: {parked:?}");
    assert!(
        parked.breakpoint.is_some(),
        "expected parked demo breakpoint: {parked:?}"
    );
    assert_eq!(step_executions(&remote_db_path, &task, 0), 0);
    assert_eq!(step_executions(&remote_db_path, &task, 1), 1);
    assert!(
        !plan
            .remote
            .moved_run_awaiting_continuation(&task, &sent.move_id, &arrived_graph)
            .unwrap(),
        "progressed target Run must not be considered awaiting continuation"
    );

    let deliver_with = |store: &SqliteStore,
                        id: &str,
                        adapter: &loopflow_storage::steer::SteerAdapter,
                        thread_id: &str| {
        let (steers, remaining) = store.claim_session_steers(adapter, thread_id).unwrap();
        assert_eq!(remaining, 0);
        let ids = steers.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        store.deliver_session_steers(id, &ids).unwrap();
        assert!(store
            .claim_session_steers(adapter, thread_id)
            .unwrap()
            .0
            .is_empty());
        steers
            .into_iter()
            .map(|s| (s.source, s.revision))
            .collect::<Vec<_>>()
    };
    let started_at = loopflow_execution::process::OsProcess::read(std::process::id())
        .unwrap()
        .unwrap()
        .started_at;
    let deliver = |store: &SqliteStore, id: &str, thread_id: &str| {
        let adapter = attach_steer_session(store, id, thread_id, started_at);
        deliver_with(store, id, &adapter, thread_id)
    };
    let key = |s: &loopflow_storage::steer::Steer| (s.source.clone(), s.revision.clone());
    let session_adapter = attach_steer_session(&plan.remote, &session, thread, started_at);
    let delivered = deliver_with(&plan.remote, &session, &session_adapter, thread);
    assert_eq!(delivered.len(), 4, "{delivered:?}");
    assert_eq!(&delivered[..3], &[key(&ancestor), key(&repo), key(&direct)]);
    assert_eq!(delivered[3].0, format!("breakpoint:{task}"));
    assert!(plan.remote.pending_task_steers(&task).unwrap().is_empty());

    // Step 4: Retry `lf task move` from source after target progress.
    let retried = run_move();
    assert_success(&retried);
    let retry_stderr = String::from_utf8_lossy(&retried.stderr);
    assert!(retry_stderr.contains("Arrived on mini"), "{retry_stderr}");
    assert!(
        !retry_stderr.contains("Running on mini as Run"),
        "retry after target progress must not resume the Run again:\n{retry_stderr}"
    );

    // Source settles on the original receipt with a single owner (`mini`).
    assert_eq!(
        plan.local.move_arrival(&sent.move_id).unwrap(),
        Some(first.clone())
    );
    assert_eq!(
        plan.remote.task_arrival_on(&task, &mini).unwrap(),
        Some(first)
    );
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_none());
    for store in [&plan.local, &plan.remote] {
        assert_eq!(
            ownership::task_ownership(store, &task)
                .unwrap()
                .owner
                .unwrap()
                .machine
                .id,
            Some(mini.clone())
        );
    }

    // Zero rewind on mini: still parked at `demo`, node 0 ran 0 times, node 1 ran once.
    let after_retry = plan.remote.task_graph_row(&task).unwrap().unwrap();
    assert_eq!(after_retry.breakpoint, parked.breakpoint);
    assert_eq!(after_retry.step, parked.step);
    assert!(live_graph(&remote_db_path, &task).is_none());
    assert_eq!(step_executions(&remote_db_path, &task, 0), 0);
    assert_eq!(step_executions(&remote_db_path, &task, 1), 1);

    assert_row_counts(
        &remote_db,
        1,
        &[
            (
                "SELECT count(*) FROM work_moves WHERE work_id=?1",
                task.as_str(),
            ),
            ("SELECT count(*) FROM runs WHERE task_id=?1", task.as_str()),
            (
                "SELECT count(*) FROM run_attempts WHERE task_id=?1",
                task.as_str(),
            ),
            (
                "SELECT count(*) FROM workspaces WHERE work_id=?1",
                task.as_str(),
            ),
            (
                "SELECT count(*) FROM agent_sessions WHERE id=?1",
                session.as_str(),
            ),
        ],
    );

    // Zero re-created pending steers, 1 delivery per steer (3 carried + 1 target breakpoint),
    // zero leaked steers.
    assert!(plan.remote.pending_task_steers(&task).unwrap().is_empty());
    let delivered_count: i64 = remote_db
        .query_row(
            "SELECT count(*) FROM steer_delivered WHERE session_id=?1",
            [session.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(delivered_count, 4);
    let total_steers_on_mini: i64 = remote_db
        .query_row("SELECT count(*) FROM steers", [], |row| row.get(0))
        .unwrap();
    assert_eq!(total_steers_on_mini, 4);
    assert!(plan
        .remote
        .claim_session_steers(&session_adapter, thread)
        .unwrap()
        .0
        .is_empty());
    for skipped in [&seen, &withdrawn, &cancelled, &private, &unrelated] {
        assert!(plan
            .remote
            .steer_by_source(&skipped.source, &skipped.revision)
            .unwrap()
            .is_none());
    }

    // Preserved sibling and outside scopes (remote_sibling stays unwoken).
    assert_eq!(
        deliver(&plan.local, &local_sibling, "local-sibling"),
        [key(&seen), key(&unrelated), key(&ancestor), key(&repo)]
    );
    assert!(!plan
        .remote
        .has_steers_to_wake(&remote_sibling, true)
        .unwrap());
    assert_eq!(
        deliver(&plan.remote, &remote_sibling, "remote-sibling"),
        [key(&ancestor), key(&repo)]
    );
    assert_eq!(deliver(&plan.remote, &outside, "outside"), [key(&repo)]);
}

/// Companion to `moved_run_resumes_once_after_interrupted_placement_and_lost_reply`:
/// when the arrival reply drops BEFORE the destination touches the arrived Run,
/// retrying `lf task move` resumes the stopped Run automatically once (without
/// rewinding to step 0), and any further duplicate receive refuses to resume again.
#[test]
fn moved_run_resumes_once_when_lost_reply_preceded_target_progress() {
    use loopflow_execution::ops::work_move::packet::MoveReceipt;
    use loopflow_execution::store::machines;
    use loopflow_storage::sqlite::work_moves::MoveStage;
    use std::io::Seek;

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    let lf = env!("CARGO_BIN_EXE_lf");
    let local_home = fixture.root.path().join("local");
    let remote_home = fixture.root.path().join("remote/store");
    let remote_db_path = remote_home.join("loopflow.db");
    let _laptop = loopflow_test_support::MachineServer::start(lf, &local_home);
    let _mini = loopflow_test_support::MachineServer::start(lf, &remote_home);
    let _ended = EndRecorded(vec![local_home.clone(), remote_home.clone()]);

    let mini = machines::local_machine(&plan.remote).unwrap().id;
    let gate = plan.task();
    let (task, worktree) = placed_task(&plan, "lost-reply-before-progress");
    let mut run = start_gated_hold_run(&fixture, &task, &gate, &worktree);

    // Drop the arrival reply AFTER mini commits the arrival receipt.
    let (remote_lf, working) = drop_remote_arrival_reply(&fixture);
    let move_args = ["task", "move", task.as_str(), "--machine", "mini"];
    let run_move = || {
        fixture
            .command(&move_args)
            .current_dir(&plan.local_path)
            .output()
            .unwrap()
    };
    let dropped = run_move();
    assert!(
        exits_within_ten_seconds(&mut run),
        "laptop Run outlived its stop during move"
    );
    assert!(!dropped.status.success());

    let sent = plan.local.task_move_in_flight(&task).unwrap().unwrap();
    let MoveStage::Sent { packet } = sent.stage else {
        panic!("expected frozen Sent packet after lost reply");
    };
    let first = plan.remote.task_arrival_on(&task, &mini).unwrap().unwrap();
    assert_eq!(first.move_id, sent.move_id);
    assert_eq!(plan.local.move_arrival(&sent.move_id).unwrap(), None);
    assert!(live_graph(&remote_db_path, &task).is_none());
    let remote_db = rusqlite::Connection::open(&remote_db_path).unwrap();
    assert_eq!(
        remote_db
            .query_row(
                "SELECT count(*) FROM run_attempts WHERE task_id=?1",
                [task.as_str()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        0
    );

    // Restore transport and complete `gate` on mini so resuming node 1 finishes
    // immediately and parks at `breakpoint: demo`.
    executable(&remote_lf, &working);
    let remote_gate = plan.remote.task(&gate).unwrap().unwrap();
    plan.remote
        .complete_task_now(&remote_gate, None, None)
        .unwrap();

    // Retry from source: mini sees the untouched arrival Run and tells laptop to
    // resume it once.
    let retried = run_move();
    assert_success(&retried);
    let stderr = String::from_utf8_lossy(&retried.stderr);
    assert!(
        stderr.contains("Running on mini as Run"),
        "retry before target progress should resume stopped Run once:\n{stderr}"
    );
    let parked = wait_for_parked_breakpoint(&plan.remote, &remote_db_path, &task);
    assert_eq!(parked.step, "demo", "{parked:?}");
    assert!(parked.breakpoint.is_some(), "{parked:?}");
    assert_eq!(
        plan.local.move_arrival(&sent.move_id).unwrap(),
        Some(first.clone())
    );
    assert!(plan.local.task_move_in_flight(&task).unwrap().is_none());
    assert_eq!(step_executions(&remote_db_path, &task, 0), 0);
    assert_eq!(step_executions(&remote_db_path, &task, 1), 1);
    assert_row_counts(
        &remote_db,
        1,
        &[
            (
                "SELECT count(*) FROM work_moves WHERE work_id=?1",
                task.as_str(),
            ),
            ("SELECT count(*) FROM runs WHERE task_id=?1", task.as_str()),
            (
                "SELECT count(*) FROM run_attempts WHERE task_id=?1",
                task.as_str(),
            ),
            (
                "SELECT count(*) FROM workspaces WHERE work_id=?1",
                task.as_str(),
            ),
        ],
    );

    // A further replay of the same frozen Move packet returns the original
    // receipt with `continue_stopped: false` and leaves the parked Run untouched.
    let input = tempfile::tempfile().unwrap();
    let mut writer = input.try_clone().unwrap();
    writer.write_all(packet.as_bytes()).unwrap();
    writer.rewind().unwrap();
    let replayed = fixture
        .command(&["--machine", "mini", "session", "receive", "--receipt"])
        .stdin(input)
        .output()
        .unwrap();
    assert_success(&replayed);
    let reply: MoveReceipt = serde_json::from_slice(&replayed.stdout).unwrap();
    assert_eq!(reply.receipt, first);
    assert!(!reply.continue_stopped);
    assert_eq!(step_executions(&remote_db_path, &task, 0), 0);
    assert_eq!(step_executions(&remote_db_path, &task, 1), 1);
    assert_eq!(
        plan.remote
            .task_graph_row(&task)
            .unwrap()
            .unwrap()
            .breakpoint,
        parked.breakpoint
    );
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

/// The attempt id of `task`'s running Graph in `db`.
fn live_graph(db: &Path, task: &loopflow_model::id::WorkId) -> Option<String> {
    use rusqlite::OptionalExtension;
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT a.lf_process_id FROM run_attempts a JOIN primary_runs p ON p.run_id=a.run_id
             WHERE p.task_id=?1 AND a.ended_at IS NULL",
            [task.as_str()],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
}

fn first_steps_run(db: &Path, task: &loopflow_model::id::WorkId) -> i64 {
    step_executions(db, task, 0)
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
        .command(&["resume", "--work", task.as_str(), "--prepare", "--json"])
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

    move_session_to_mini(&fixture, &worktree, &session);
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
                work_id: work,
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
    assert_eq!(
        claude
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["fable", "opus", "sonnet", "haiku"]
    );
    assert_eq!(codex.models.len(), 1);
    assert_eq!(codex.models[0].id, "gpt");
    assert!(codex.models[0].is_default);
    assert!(agy.installed);
    assert_eq!(agy.models[0].id, "example");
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
    assert_eq!(catalog(Some(task.clone()), None, false), by_machine);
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
    let result = phone.request(Operation::Server(ServerOperation::SessionRestart {
        session_id: id.into(),
        work_id: Some(task.clone()),
        machine: None,
        agent: Some("pi:openai/next".into()),
        fresh_thread: false,
        confirm_restart: false,
        creation_id: "restart-on-mini".into(),
    }));
    assert_eq!(result["outcome"], "updated_for_next_start");
    assert!(plan.local.pending_session_move(id).unwrap().is_none());
    assert_eq!(
        plan.remote.pending_session_move(id).unwrap().as_deref(),
        Some("pi:openai/next"),
    );
    let page = phone.request(Operation::Read(Read::SessionTranscript {
        session_id: id.into(),
        work_id: Some(task.clone()),
        before: None,
        machine: None,
    }));
    assert_eq!(page["session"]["agent"], result["agent"]);
    assert_eq!(result["agent"]["harness"], "pi");
    assert_eq!(result["agent"]["model"], "openai/next");
    assert_eq!(result["agent"]["label"], "Pi · openai/next");
    assert_eq!(
        result["receipt"],
        "Continues on Pi · openai/next at its next open"
    );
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
        session_id: session.clone(),
        work_id: Some(task.clone()),
        machine,
        name: "Phone screenshot".into(),
        content_base64: content_base64.clone(),
    };
    let request = serde_json::to_string(&ClientMessage::Request {
        id: "image".into(),
        operation: Operation::Server(operation(None)),
        idempotency_key: None,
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
        session_id: session.clone(),
        work_id: None,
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
fn a_queued_restart_is_superseded_by_an_explicit_agent_on_open() {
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
        "kind": "session.restart", "session_id": id, "work_id": null, "machine": null,
        "agent": "claude:sonnet", "fresh_thread": false, "creation_id": "",
    });
    let error = client
        .request(missing_confirmation)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(error.code, ErrorCode::Invalid);
    assert!(error.to_string().contains("confirm_restart"), "{error}");
    assert!(store.pending_session_move(&id).unwrap().is_none());

    assert_success(&fixture.run(&[
        "-a",
        "claude:sonnet",
        "session",
        "restart",
        "--on",
        "claude",
        "--all",
        "--json",
    ]));
    assert_eq!(
        store.pending_session_move(&id).unwrap().as_deref(),
        Some("claude:sonnet")
    );
    client
        .request(ServerOperation::SessionOpen {
            take_over: false,
            session_id: id.as_str().into(),
            request: "override-queued-switch".into(),
            rows: 24,
            cols: 80,
            work_id: None,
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
    let switch = |agent: &str, confirm_restart| ServerOperation::SessionRestart {
        session_id: id.as_str().into(),
        work_id: None,
        machine: None,
        agent: Some(agent.into()),
        fresh_thread: false,
        confirm_restart,
        creation_id: uuid::Uuid::new_v4().to_string(),
    };
    let receipt = fixture.run(&[
        "-a",
        "claude:sonnet",
        "session",
        "restart",
        "--on",
        "claude",
        "--all",
        "--json",
    ]);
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
                take_over: false,
                session_id: id.as_str().into(),
                request: "switch-fixture".into(),
                rows: 24,
                cols: 80,
                work_id: None,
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
        deferred.receipt.as_deref(),
        Some("Continues on Claude · opus after its turn")
    );
    assert_eq!(
        store.session_attachment(&id).unwrap(),
        Some(original.clone())
    );

    use loopflow_execution::context_block::ContextDelivery;
    use loopflow_execution::machine::wire::{BoundaryMoment, SessionBoundary};
    let delivery = home.join("switch-stop.json");
    ContextDelivery {
        capture_key: None,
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
    assert_eq!(
        cross.receipt.as_deref(),
        Some("Restarted on Pi · openai/gpt-5, transcript kept")
    );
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

    // A fresh thread ends the running provider, so the caller confirms it.
    let fresh = |confirm_restart| ServerOperation::SessionRestart {
        session_id: id.as_str().into(),
        work_id: None,
        machine: None,
        agent: None,
        fresh_thread: true,
        confirm_restart,
        creation_id: "switch-fresh".into(),
    };
    assert!(client.request(fresh(false)).is_err());
    let started = client.request(fresh(true)).unwrap().result;
    assert_eq!(started["outcome"], "updated_for_next_start", "{started}");
    assert_eq!(client.request(fresh(true)).unwrap().result, started);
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
                idempotency_key: request_id.map(str::to_owned),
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

fn shadow_harnesses(fixture: &Machines) {
    use loopflow_harness::HarnessKind;
    // lf repairs PATH at startup. Shadow every system provider during catalog probes.
    for harness in HarnessKind::ALL {
        executable(
            &fixture.root.path().join("bin").join(harness.as_str()),
            "#!/bin/sh\nexit 1\n",
        );
    }
}

fn assert_agent_refusal(
    client: &mut loopflow_execution::machine::client::Connection,
    request: &loopflow::server::wire::Operation,
) {
    let error = client
        .request(request)
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
    assert_eq!(
        error.code,
        loopflow_execution::engine::ErrorCode::Unavailable,
        "{request:?} returned {error:?}"
    );
    assert_eq!(
        error.data,
        Some(serde_json::json!({"reason":"agent_selection"}))
    );
    assert_eq!(
        error.to_string(),
        loopflow_execution::error::LoadError::AgentSelection.to_string()
    );
}

fn assert_no_launch(home: &Path, repo: &Path) {
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    for table in [
        "creation_receipts",
        "workspaces",
        "primary_runs",
        "run_attempts",
        "agent_sessions",
    ] {
        let count: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    assert_eq!(
        git(repo, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
}

fn live_machine_report(
    client: &mut loopflow_execution::machine::client::Connection,
    machine: &loopflow_model::durable::MachineId,
) -> Value {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::Operation;

    let fleet = client
        .request(Operation::Read(Read::MachinesState { status: None }))
        .unwrap()
        .result;
    let report = fleet["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["machine"] == machine.as_str())
        .unwrap();
    assert_eq!(report["reading"]["kind"], "live", "{report}");
    report.clone()
}

#[test]
fn checkout_missing_refuses_before_launch_and_recovers_after_relocation() {
    use loopflow::lf::commands::read::Read;
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::Operation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_execution::repository::selection::RepositoryChange;
    use loopflow_model::contract::{FlowSelector, RunAdmitRequest};

    let fixture = Machines::new();
    let home = fixture.root.path().join("local");
    // A temporary checkout has standing "temporary" even after a move.
    let Some(parent) = loopflow_storage::test_fixture::persistent_home() else {
        return;
    };
    let root = parent.path().canonicalize().unwrap();
    fs::write(
        home.join("config.yaml"),
        format!("repo_root: {}\n", root.display()),
    )
    .unwrap();
    let repo = loopflow_test_support::TestRepo::new_in(&root);
    let path = repo.path().canonicalize().unwrap();
    let moved = root.join("moved");
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    let origin = git(&path, &["remote", "get-url", "origin"]);
    let remote = "git@github.com:acme/payments.git";
    git(&path, &["remote", "set-url", "origin", remote]);
    let task = SharedPlan::create_task(&store, &path, loopflow_model::id::WorkId::new());
    git(&path, &["remote", "set-url", "origin", &origin]);
    let work_id = task.clone();
    let repository = store.task(&task).unwrap().unwrap().repository_id;
    let task_count = store.list_tasks(None).unwrap().len();
    let (_server, socket) = served(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let admit = |id: &str| {
        Write::RunAdmit(RunAdmitRequest {
            creation_id: id.into(),
            work_id: work_id.clone(),
            machine: None,
            flow: Some(FlowSelector::Inline {
                yaml: "- checkpoint: review\n".into(),
            }),
            from: None,
            agent: None,
            approve: false,
        })
    };
    let machine = store.saved_local_machine().unwrap().id;
    let repositories = |change| {
        Operation::Write(Write::RepositoriesSet {
            change,
            machine: Some(machine.clone()),
        })
    };
    fs::rename(&path, &moved).unwrap();
    let output = fixture.run(&["run", task.as_str()]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    let fix = format!("lf repo --relocate {repository}");
    let sentence = format!(
        "Checkout missing at {}. Found at {}.",
        path.display(),
        moved.display()
    );
    let guidance = format!(
        "{sentence} Choose Reconnect in Repositories or run {fix} from {}.",
        moved.display()
    );
    assert!(stderr.contains(&guidance), "{stderr}");
    assert!(!stderr.contains("git clone"), "{stderr}");
    let report = live_machine_report(&mut client, &machine);
    let data = serde_json::json!({
        "reason": "checkout_missing",
        "repository_id": repository,
        "machine_id": report["machine"],
    });
    let refusal = |client: &mut Connection, operation: Operation| {
        let error = client
            .request(operation)
            .unwrap_err()
            .downcast::<Error>()
            .unwrap();
        assert_eq!(error.code, ErrorCode::NotFound, "{error:?}");
        assert_eq!(error.data.as_ref(), Some(&data), "{error:?}");
        error.to_string()
    };
    let read = Operation::Read(Read::RepoPath {
        id: repository.clone(),
    });
    assert_eq!(refusal(&mut client, read), guidance);
    let row = report["reading"]["value"]["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["repository_id"] == repository.as_str())
        .unwrap();
    assert_eq!(row["sentence"], sentence);
    assert_eq!(row["found_at"], serde_json::json!([moved]));
    fs::create_dir(&path).unwrap();
    for removed in [false, true] {
        if removed {
            client
                .request(repositories(RepositoryChange::Remove {
                    path: path.clone(),
                }))
                .unwrap();
        }
        for write in [
            admit("missing"),
            Write::RunContinue {
                work_id: work_id.clone(),
                flow: None,
                from: None,
                agent: None,
                machine: None,
            },
            Write::WorkAuto {
                work_id: work_id.clone(),
                auto: true,
                reason: None,
                machine: None,
            },
            Write::WorkCreate {
                follows: None,
                creation_id: "missing-child".into(),
                parent_id: work_id.clone(),
                title: Some("Child".into()),
                request: None,
                flow: None,
                session_id: None,
                run: true,
            },
        ] {
            let message = refusal(&mut client, Operation::Write(write));
            if removed {
                for part in [
                    path.to_str().unwrap(),
                    "Add repo",
                    &fix,
                    &format!("git clone {remote}"),
                ] {
                    assert!(message.contains(part), "{message}");
                }
                assert!(!message.contains("Found at"), "{message}");
            } else {
                assert_eq!(message, guidance);
            }
        }
        assert_no_launch(&home, &moved);
        assert_eq!(store.list_tasks(None).unwrap().len(), task_count);
        assert!(store.task_auto(&task).unwrap().is_none());
    }
    client
        .request(repositories(RepositoryChange::Relocate {
            repository,
            path: moved.clone(),
        }))
        .unwrap();
    client.request(Operation::Write(admit("restored"))).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let stop = loop {
        if let Some(stop) = store.waiting_checkpoints().unwrap().pop() {
            break stop;
        }
        assert!(std::time::Instant::now() < deadline, "Run did not park");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let again = root.join("moved-again");
    fs::rename(&moved, &again).unwrap();
    let answer = Operation::Write(Write::RunAnswer {
        work_id: Some(work_id.clone()),
        machine: None,
        reply: loopflow_model::contract::CheckpointReplyRequest {
            run_step_id: stop.run_step_id.clone(),
            generation: Some(stop.generation),
            reason: None,
            value: "continue".into(),
        },
        session_id: None,
    });
    let message = refusal(&mut client, answer);
    assert!(
        message.contains(&format!("Found at {}. Choose Reconnect", again.display())),
        "{message}"
    );
    assert!(!message.contains("git clone"));
    assert_eq!(
        store.waiting_checkpoints().unwrap()[0].run_step_id,
        stop.run_step_id
    );
    let replay = client
        .request(Operation::Write(admit("restored")))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(replay.code, ErrorCode::OutcomeUnknown, "{replay:?}");
}

#[test]
fn missing_agent_refusal_precedes_launch_and_admission() {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::Operation;
    use loopflow_execution::config::files::Destination;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::{FlowSelector, RunAdmitRequest};

    let fixture = Machines::new();
    shadow_harnesses(&fixture);
    let home = fixture.root.path().join("local");
    let repo = loopflow_test_support::TestRepo::new();
    let directory = repo.path().canonicalize().unwrap();
    for root in [&directory, &home] {
        fs::create_dir_all(root.join(".lf/skills")).unwrap();
        fs::write(root.join(".lf/skills/probe.md"), "Inspect the checkout.").unwrap();
    }
    repo.create_file(".lf/flows/inspect.yaml", "- probe\n");
    repo.create_file(".lf/flows/broken.yaml", "- nonexistent-skill\n");
    repo.create_file(".lf/flows/commands.yaml", "- cmd: flow show inspect\n");
    repo.stage_all();
    repo.commit("Add test flows");
    repo.push();
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    let task = SharedPlan::create_task(&store, &directory, loopflow_model::id::WorkId::new());
    let work_id = task.clone();
    let (_server, socket) = served(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let skill = |root: &Path, agent: Option<&str>| {
        Operation::Write(Write::SkillRun {
            directory: root.into(),
            name: "probe".into(),
            message: None,
            agent: agent.map(str::to_owned),
        })
    };
    let flow = |name: &str| {
        Operation::Write(Write::FlowRun {
            directory: directory.clone(),
            name: name.into(),
            message: None,
            agent: None,
        })
    };
    for request in [
        skill(&directory, None),
        skill(&home, None),
        flow("inspect"),
        Operation::Write(Write::RunContinue {
            work_id: work_id.clone(),
            flow: Some("inspect".into()),
            from: None,
            agent: None,
            machine: None,
        }),
        Operation::Write(Write::RunAdmit(RunAdmitRequest {
            creation_id: "no-agent".into(),
            work_id,
            machine: None,
            flow: Some(FlowSelector::Named {
                name: "inspect".into(),
            }),
            from: None,
            agent: None,
            approve: false,
        })),
    ] {
        assert_agent_refusal(&mut client, &request);
    }
    let broken = client
        .request(flow("broken"))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(broken.code, ErrorCode::Invalid, "{broken:?}");
    assert_no_launch(&home, &directory);

    assert_eq!(
        client.request(flow("commands")).unwrap().result["operation"],
        "flow.run"
    );
    assert_eq!(
        client
            .request(skill(&directory, Some("codex")))
            .unwrap()
            .result["operation"],
        "skill.run"
    );
    client
        .request(Operation::Write(Write::ConfigSet {
            destination: Destination::PersonalGlobal {},
            key: "default_agent".into(),
            value: "codex".into(),
        }))
        .unwrap();
    assert_eq!(
        client.request(flow("inspect")).unwrap().result["operation"],
        "flow.run"
    );
}

#[test]
fn admission_refusals_survive_gateway_retries_only_while_reachable() {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::Operation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::{FlowSelector, RunAdmitRequest};

    let fixture = machines_without_default();
    let (plan, task) = task_on_mini(&fixture);
    let flags = fixture.root.path().join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let mini = served_mini(&fixture);
    let (_server, socket) = served(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let admit = Operation::Write(Write::RunAdmit(RunAdmitRequest {
        creation_id: "gateway-no-agent".into(),
        work_id: task.clone(),
        machine: None,
        flow: Some(FlowSelector::Inline {
            yaml: "- implement\n".into(),
        }),
        from: None,
        agent: None,
        approve: false,
    }));
    for _ in 0..2 {
        assert_agent_refusal(&mut client, &admit);
    }

    // The gateway has a saved dispatch, but the owner has no receipt.
    let moved = fixture.root.path().join("moved");
    fs::rename(&plan.remote_path, &moved).unwrap();
    let missing = client
        .request(&admit)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(missing.code, ErrorCode::NotFound, "{missing:?}");
    let owner = plan.remote.saved_local_machine().unwrap().id;
    let report = live_machine_report(&mut client, &owner);
    assert_eq!(
        missing.data,
        Some(serde_json::json!({
            "reason": "checkout_missing",
            "repository_id": plan.repository,
            "machine_id": report["machine"],
        }))
    );
    assert!(missing
        .to_string()
        .contains(plan.remote_path.to_str().unwrap()));
    assert!(missing.to_string().contains("Locate…"));
    assert_no_launch(&fixture.root.path().join("remote/store"), &moved);

    fs::write(flags.join("down"), "").unwrap();
    drop(mini);
    let lost = client
        .request(admit)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(lost.code, ErrorCode::OutcomeUnknown, "{lost:?}");
}

#[test]
fn creation_without_an_agent_can_start_after_the_phone_saves_a_default() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow::server::wire::Operation;
    use loopflow_execution::config::files::Destination;
    use loopflow_harness::HarnessKind;

    let fixture = Machines::new();
    shadow_harnesses(&fixture);
    let repo = loopflow_test_support::TestRepo::new();
    let (_server, socket) = served(&fixture);
    let mut client =
        loopflow_execution::machine::client::Connection::open_at(Path::new(&socket)).unwrap();
    let mut phone = PairedPhone::pair(&fixture, &mut client);
    let path = fixture.root.path().join("local/loopflow.db");
    let store = loopflow_execution::store::open_sqlite(&path).unwrap();
    let repository = loopflow_execution::repository::location::ensure_repository(
        &store,
        repo.path().canonicalize().unwrap().to_str().unwrap(),
    )
    .unwrap();
    let parent_id = loopflow_model::id::WorkId::from(&repository);
    let create = |id: &str, flow: Option<&str>| {
        Operation::Write(Write::WorkCreate {
            follows: None,
            creation_id: id.into(),
            parent_id: parent_id.clone(),
            title: None,
            request: Some("Fix the retry test".into()),
            flow: flow.map(str::to_owned),
            session_id: None,
            run: true,
        })
    };
    let db = rusqlite::Connection::open(path).unwrap();
    let counts = || {
        db.query_row(
            "SELECT (SELECT count(*) FROM tasks WHERE id <> repository_id),
                (SELECT count(*) FROM creation_receipts)",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .unwrap()
    };

    let missing = phone.request_frame(create("unknown-flow", Some("no-such-flow")), None);
    assert_eq!(missing["code"], "unavailable", "{missing}");
    let message = missing["machine"].as_str().unwrap();
    assert!(
        message.contains("Flow \"no-such-flow\" was not found"),
        "{message}"
    );
    assert!(missing["sentence"].is_null());
    assert!(missing["data"].is_null());
    assert_eq!(counts(), (0, 0));

    let refused = phone.request_frame(create("no-agent", None), None);
    assert_eq!(refused["code"], "unavailable", "{refused}");
    assert_eq!(refused["data"]["reason"], "agent_selection");
    assert_eq!(
        refused["sentence"],
        loopflow_execution::error::LoadError::AgentSelection.to_string()
    );
    assert_eq!(counts(), (0, 0));

    let catalog = phone.request(Operation::Read(Read::HarnessCatalog {
        work_id: None,
        machine: None,
        refresh: false,
    }));
    let harnesses = catalog["harnesses"].as_array().unwrap();
    for kind in HarnessKind::ALL {
        assert!(
            harnesses
                .iter()
                .any(|h| h["installed"] == true && h["harness"] == kind.as_str()),
            "{catalog}"
        );
    }
    phone.request(Operation::Write(Write::ConfigSet {
        destination: Destination::PersonalGlobal {},
        key: "default_agent".into(),
        value: "codex".into(),
    }));
    let created = phone.request(create("with-agent", None));
    assert_eq!(created["milestone"], "admitted", "{created}");
    assert!(created["session_id"].is_string());
    assert_eq!(counts(), (1, 1));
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

#[test]
fn remote_pane_waits_for_take_over_and_reports_a_failed_stop() {
    let fixture = preview_machines();
    let remote = fixture.root.path().join("remote");
    let _peer = served_mini(&fixture);
    let (_server, socket) = served(&fixture);
    let session = import_claude_conversation(
        &remote,
        &remote,
        "0199a213-81c0-7800-8aa1-bbab2a035a61",
        mini_command(&fixture, &[]),
    );
    // The owner has admitted a launcher but has no provider PID yet. It
    // needs consent, then must still refuse to stop an unidentified client.
    let db = remote.join("store/loopflow.db");
    let launcher = loopflow_model::id::LfProcessId::new();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,?1,?2)",
            rusqlite::params![&launcher, loopflow_storage::rows::now_unix()],
        )
        .unwrap();
    let store = loopflow_execution::store::open_sqlite(&db).unwrap();
    let holder = loopflow_execution::process::attachment::claim_session_attachment(
        &store, &session, None, &launcher,
    )
    .unwrap();

    let mini = store.saved_local_machine().unwrap();
    let attach = loopflow_execution::machine::client::Connection::open_at(Path::new(&socket))
        .unwrap()
        .session_ticket(&session.as_str().into(), None, None, Some(&mini.id))
        .unwrap_err();
    assert!(
        loopflow_execution::ops::session::is_take_over_required(&attach),
        "{attach:?}"
    );
    let data = attach
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap()
        .data
        .unwrap();
    assert_eq!(data["session_id"], session);

    let status = support::connection::ConnectionStatus::new(fixture.root.path().join("pane.sock"));
    let _pane = Child(
        fixture
            .command(&["open", "--machine", "mini", "--session", &session, "--here"])
            .env("LF_SERVER_STATUS", &status.path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let refused = status.wait_for("unavailable", 0);
    assert_eq!(
        refused["message"],
        "This Session is running in another terminal."
    );
    assert!(refused["take_over_cost"].is_string());
    assert_eq!(data["summary"], refused["message"]);
    assert_eq!(data["cost"], refused["take_over_cost"]);
    status.take_over();
    let failed = status.wait_for("ended", 0);
    assert_eq!(failed["take_over_cost"], Value::Null);
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("cannot stop AgentProcess with unknown identity"),
        "{failed}"
    );
    assert_eq!(store.session_attachment(&session).unwrap(), Some(holder));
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
    let (server, _) = served(&fixture);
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
            take_over: false,
            session_id: primary.clone(),
            work_id: None,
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
    // A tmux server starts panes with the person's PATH, where `ssh` is found.
    executable(
        &fixture.root.path().join("bin/tmux"),
        r#"#!/bin/sh
[ "$1" = new-window ] || exit 1
export PATH="${0%/*}:/usr/bin:/bin"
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
        vec!["open", "--work", task.as_str()],
        vec!["open", "--work", task.as_str(), "--session", &sessions[1]],
        vec!["open", "--machine", "mini", "--session", &sessions[2]],
        vec!["-a", "claude", "open", "--work", fresh.as_str()],
    ]
    .into_iter()
    .enumerate()
    {
        let fresh_tab = args.contains(&fresh.as_str());
        args.extend(["--host", "tmux", "--tab", "--json"]);
        let cwd = match index {
            0 | 1 => &plan.local_path,
            _ if fresh_tab => &fresh_plan.local_path,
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
        let expected_retry = if fresh_tab {
            serde_json::json!(["lf", "open", "--work", fresh.as_str()])
        } else if index < 2 {
            let mut retry = vec!["lf", "open", "--work", task.as_str()];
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
        let answer = if fresh_tab {
            "mini fresh".to_owned()
        } else {
            format!("mini {}", threads[index])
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
    let status = support::connection::ConnectionStatus::new(short.path().join("status.sock"));
    let pane = fixture
        .command(&["open", "--work", task.as_str(), "--here"])
        .current_dir(&plan.local_path)
        .env("LF_SERVER_STATUS", &status.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _pane = Child(pane);
    let ready = |generation| {
        status.wait_until("a connected, ready terminal", |reading| {
            reading["state"] == "connected"
                && reading["native_ready"] == true
                && reading["generation"].as_u64().unwrap() >= generation
        })
    };
    let first = ready(0);
    let held = client
        .session_ticket(&primary, None, None, None)
        .unwrap()
        .terminal_id;
    drop(server);
    let (_replacement, _) = served(&fixture);
    ready(first["generation"].as_u64().unwrap() + 1);
    assert_eq!(
        client
            .session_ticket(&primary, None, None, None)
            .unwrap()
            .terminal_id,
        held
    );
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
        session_id: session.clone(),
        work_id: task,
        machine: None,
    };
    let routed = || query(Some(task.clone()));
    let local = mini.subscribe(query(None)).unwrap();
    let followed = laptop.subscribe(routed()).unwrap();
    let pinned_query = Read::SessionContinuity {
        session_id: session.clone(),
        work_id: None,
        machine: Some(mini_id.clone()),
    };
    let pinned = laptop.subscribe(&pinned_query).unwrap();
    let reading =
        |client: &mut Connection, id: &str| client.reading(id).unwrap().unwrap()["body"].clone();
    let initial = reading(&mut mini, &local);
    assert_eq!(initial["machine_id"], mini_id.as_str());
    assert_eq!(reading(&mut laptop, &followed), initial);
    assert_eq!(reading(&mut laptop, &pinned), initial);
    assert_eq!(laptop.query(&pinned_query).unwrap().result, initial);
    let detail = Read::SessionShow {
        session_id: session.clone(),
        work_id: None,
        machine: Some(mini_id.clone()),
    };
    let found = laptop.query(&detail).unwrap().result;
    assert_eq!(found["status"]["id"], session.as_str());
    let details = laptop.subscribe(&detail).unwrap();
    assert_eq!(reading(&mut laptop, &details), found);
    laptop
        .request(Write::SessionRename {
            session_id: session.clone(),
            work_id: Some(task.clone()),
            machine: None,
            name: "Renamed on the holder".into(),
        })
        .unwrap();
    assert_eq!(
        reading(&mut laptop, &details)["status"]["title"],
        "Renamed on the holder"
    );
    let missing = laptop
        .subscribe(Read::SessionShow {
            session_id: session.clone(),
            work_id: None,
            machine: None,
        })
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
            session_id: session.clone(),
            work_id: None,
            seat: mac.clone(),
            draft_id: Some("draft".into()),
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
            session_id: session.clone(),
            work_id: Some(task.clone()),
            seat: mac,
            last_read_key: TranscriptItemKey {
                source_gen: "remote".into(),
                record_locator: "line:1".into(),
                part_ordinal: 0,
            },
            draft_id: Some("draft".into()),
            draft: Some(DraftText("Save both on the owning Machine".into())),
            expected_draft_revision: Some(saved["draft"]["revision"].as_str().unwrap().into()),
            machine: Some(mini_id.clone()),
        })
        .unwrap()
        .result;
    assert_eq!(reading(&mut mini, &local), handoff);
    assert_eq!(reading(&mut laptop, &followed), handoff);
    assert_eq!(reading(&mut laptop, &pinned), handoff);
    let claimed = laptop
        .request(ServerOperation::SessionDraftClaim {
            session_id: session.clone(),
            work_id: Some(task.clone()),
            seat: ContinuitySeat {
                id: "phone".into(),
                device: "iPhone".into(),
            },
            machine: None,
        })
        .unwrap()
        .result;
    assert_eq!(claimed["text"], "Save both on the owning Machine");
    assert_eq!(reading(&mut mini, &local), claimed["continuity"]);
    assert_eq!(reading(&mut laptop, &followed), claimed["continuity"]);
    assert_eq!(reading(&mut laptop, &pinned), claimed["continuity"]);
    let draft_id = claimed["continuity"]["draft"]["id"].as_str().unwrap();
    assert_eq!(draft_id, "draft");
    let steer: SteerReceipt = serde_json::from_value(
        laptop
            .request_with_key(
                Write::SteerSend {
                    sender_session_id: None,
                    target: loopflow_model::contract::SteerTarget::Session {
                        session_id: session.to_string().into(),
                    },
                    body: "Pin this steer to mini".into(),
                    delivery: loopflow_storage::steer::SteerDeliveryMode::AfterTurn,
                    work_id: Some(task.clone()),
                    machine: Some(mini_id.clone()),
                },
                draft_id,
            )
            .unwrap()
            .result,
    )
    .unwrap();
    assert!(plan.remote.is_steer_admitted(draft_id).unwrap());
    let cleared = reading(&mut mini, &local);
    assert!(cleared["draft"].is_null());
    assert_eq!(cleared["handoff"], claimed["continuity"]["handoff"]);
    assert_eq!(reading(&mut laptop, &followed), cleared);
    assert_eq!(reading(&mut laptop, &pinned), cleared);
    let read_steer = Read::SteerGet {
        steer_id: steer.steer_id.clone(),
        work_id: None,
        machine: Some(mini_id.clone()),
    };
    assert_eq!(
        laptop.query(&read_steer).unwrap().result["body"],
        "Pin this steer to mini"
    );
    laptop
        .request(Write::SteerRetract {
            steer_id: steer.steer_id,
            work_id: None,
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
        session_id: session.clone(),
        work_id: work,
        machine,
    };
    let routed = query(Some(task.clone()), None);
    let pinned = query(None, Some(mini_id));
    let expected = json!({"session_id":session,"lines":null,"transcript_anchor":null});
    assert_eq!(laptop.query(&routed).unwrap().result, expected);
    assert_eq!(laptop.query(&pinned).unwrap().result, expected);
    for local in [
        query(None, None),
        query(Some(task.clone()), Some(laptop_id)),
    ] {
        let error = laptop
            .query(local)
            .unwrap_err()
            .downcast::<Error>()
            .unwrap();
        assert_eq!(error.code, ErrorCode::NotFound);
    }
    let followed = laptop.subscribe(routed).unwrap();
    let pinned = laptop.subscribe(pinned).unwrap();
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
fn protocol_v2_gateway_runs_work_by_id() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;
    use loopflow_model::contract::{CheckpointReplyRequest, FlowSelector, RunAdmitRequest};
    use loopflow_model::id::{RunId, RunStepId, WorkId};

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let work = task.clone();
    let mini_id = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    // The laptop holds the plan and its repository clone, and no Workspace for
    // the Task. No request below names a path.

    let flags = fixture.root.path().join("ssh-flags");
    hub_ssh(&fixture, &flags);
    let _mini = served_mini(&fixture);
    let (_laptop, socket) = served(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let mut phone = PairedPhone::pair(&fixture, &mut client);

    let shown = phone.request(Operation::Read(Read::WorkShow {
        work_id: work.clone(),
    }));
    assert_eq!(shown["work"]["id"], work.as_str(), "{shown}");

    // Work files under the Work it names: the repository's, a Wave's or a Task's.
    let wave = WorkId::parse(shown["work"]["parent_id"].as_str().unwrap()).unwrap();
    let wave_row = phone.request(Operation::Read(Read::WorkShow {
        work_id: wave.clone(),
    }));
    let repository = WorkId::parse(wave_row["work"]["parent_id"].as_str().unwrap()).unwrap();
    for (creation, parent) in [
        ("phone-top", &repository),
        ("phone-wave", &wave),
        ("phone-child", &work),
    ] {
        let created = phone.request(Operation::Write(Write::WorkCreate {
            follows: None,
            creation_id: creation.into(),
            parent_id: parent.clone(),
            title: Some(creation.into()),
            request: None,
            flow: None,
            session_id: None,
            run: false,
        }));
        assert_eq!(created["task"]["title"], creation, "{created}");
        assert!(created.get("row").is_none(), "{created}");
        assert_eq!(created["task"]["parent_id"], parent.as_str(), "{created}");
    }

    let attended = phone.request(Operation::Write(Write::WorkAttend {
        work_id: work.clone(),
        attended: true,
        machine: None,
    }));
    assert_eq!(attended["machine_id"], mini_id.as_str(), "{attended}");

    let admitted = phone.request(Operation::Write(Write::RunAdmit(RunAdmitRequest {
        creation_id: "gateway-run".into(),
        work_id: work.clone(),
        machine: None,
        flow: Some(FlowSelector::Inline {
            yaml: "- checkpoint: review\n".into(),
        }),
        from: None,
        agent: None,
        approve: false,
    })));
    assert_eq!(admitted["work_id"], work.as_str(), "{admitted}");
    let run_id = RunId::from_raw(admitted["run_id"].as_str().unwrap());

    // Wait for mini to commit the checkpoint before checking the gateway's
    // projection. A read during parking can sample the old cursor and a dead PID.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let checkpoint = loop {
        if let Some(checkpoint) = plan
            .remote
            .waiting_checkpoints()
            .unwrap()
            .into_iter()
            .find(|checkpoint| checkpoint.run_id == run_id)
        {
            break checkpoint;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Run {run_id} never parked at review"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let run = phone.request(Operation::Read(Read::RunShow {
        run_id: run_id.clone(),
        work_id: None,
        machine: Some(mini_id.clone()),
    }));
    assert_eq!(run["status"]["state"], "waiting", "{run}");
    let stop = &run["steps"][0]["stop"];
    assert_eq!(
        stop["run_step_id"],
        checkpoint.run_step_id.as_str(),
        "{run}"
    );

    // The gateway can list by Work, by Machine alone, or by both.
    for (work_id, machine) in [
        (Some(work.clone()), None),
        (Some(work.clone()), Some(mini_id.clone())),
        (None, Some(mini_id.clone())),
    ] {
        let runs = phone.request(Operation::Read(Read::RunList {
            work_id,
            machine,
            current: true,
            after: None,
            limit: 20,
        }));
        assert_eq!(runs["entries"][0]["run_id"], run_id.as_str(), "{runs}");
    }
    let paused = phone.request(Operation::Write(Write::RunPause {
        work_id: work.clone(),
        run_id: run_id.clone(),
        stop: false,
        machine: None,
    }));
    assert_eq!(paused["status"]["id"], run_id.as_str(), "{paused}");

    let answered = phone.request(Operation::Write(Write::RunAnswer {
        work_id: Some(work.clone()),
        machine: Some(mini_id.clone()),
        reply: CheckpointReplyRequest {
            run_step_id: RunStepId::from_raw(stop["run_step_id"].as_str().expect("a waiting stop")),
            generation: Some(stop["generation"].as_u64().unwrap()),
            reason: None,
            value: "continue".into(),
        },
        session_id: None,
    }));
    assert_eq!(answered["kind"], "accepted", "{answered} {run}");
    let refused = phone.request_frame(
        Operation::Write(Write::RunPause {
            work_id: work.clone(),
            run_id,
            stop: true,
            machine: Some(mini_id.clone()),
        }),
        Some("pause-ended-run"),
    );
    assert_eq!(refused["code"], "conflict", "{refused}");
    let finished = phone.request(Operation::Read(Read::SessionInventory {
        work_id: Some(work.clone()),
        machine: None,
        headless: false,
        finished: true,
        since: None,
        after: None,
        limit: 20,
    }));
    assert!(finished["items"].is_array(), "{finished}");

    // Proof reads follow the Work to the Machine that runs it.
    for machine in [None, Some(mini_id.clone())] {
        let proof = phone.request(Operation::Read(Read::WorkProof {
            work_id: work.clone(),
            machine,
        }));
        assert!(proof.get("receipts").is_some(), "{proof}");
    }
    let links = phone.request(Operation::Read(Read::WorkLinkList {
        work_id: work.clone(),
    }));
    assert!(links.is_array(), "{links}");

    // The Work's Workspace is found by Work ID and then driven by its own.
    let listed = phone.request(Operation::Read(Read::WorkspaceList {
        work_id: Some(work.clone()),
        machine: Some(mini_id.clone()),
    }));
    let workspace = loopflow_model::id::WorkspaceId::parse(
        listed["workspaces"][0]["id"].as_str().expect("a Workspace"),
    )
    .unwrap();
    let there = Some(mini_id.clone());
    let diff = phone.request(Operation::Read(Read::WorkspaceDiff {
        workspace_id: workspace.clone(),
        path: None,
        base: "parent".into(),
        draft: None,
        head: None,
        machine: there.clone(),
    }));
    assert!(diff.get("patch").is_some(), "{diff}");
    let saved_to = phone.request(Operation::Read(Read::WorkspaceFiles {
        workspace_id: workspace.clone(),
        machine: there.clone(),
        path: ".".into(),
        cursor: None,
        show_ignored: false,
    }));
    assert!(saved_to["entries"].is_array(), "{saved_to}");
    let found = phone.request(Operation::Read(Read::WorkspaceFind {
        workspace_id: workspace.clone(),
        machine: there.clone(),
        query: None,
        limit: None,
    }));
    let file = found["matches"][0]["path"]
        .as_str()
        .or_else(|| found["paths"][0].as_str())
        .unwrap_or_else(|| panic!("{found}"))
        .to_owned();
    let read = |phone: &mut PairedPhone| {
        phone.request(Operation::Read(Read::WorkspaceFile {
            workspace_id: workspace.clone(),
            machine: there.clone(),
            path: file.clone(),
            at: None,
            max_bytes: None,
        }))
    };
    let snapshot = read(&mut phone);
    phone.request(Operation::Write(Write::WorkspaceFileSave {
        workspace_id: workspace.clone(),
        machine: there.clone(),
        path: file.clone(),
        revision: snapshot["revision"].as_str().expect("a revision").into(),
        content: "Saved from the phone\n".into(),
    }));
    assert_ne!(read(&mut phone)["revision"], snapshot["revision"]);
    phone.request(Operation::Read(Read::WorkspaceGrep {
        workspace_id: workspace.clone(),
        machine: there.clone(),
        query: "phone".into(),
        whole_word: true,
    }));
    let committed = phone.request(Operation::Write(Write::WorkspaceCommit {
        workspace_id: workspace.clone(),
        machine: there.clone(),
        message: Some("Save from the phone".into()),
        push: false,
        no_add: false,
        paths: Vec::new(),
        agent: None,
    }));
    assert_eq!(committed["committed"], true, "{committed}");
    let planned = phone.request(Operation::Write(Write::WorkspaceSync {
        workspace_id: workspace.clone(),
        machine: there.clone(),
        onto: None,
        preview: true,
        manual: false,
        continue_sync: false,
        abort: false,
        adopt: false,
    }));
    assert!(planned.is_object(), "{planned}");
    let started = phone.request(Operation::Server(
        loopflow_execution::machine::wire::ServerOperation::WorkspaceShellStart {
            workspace_id: workspace.clone(),
            machine: there.clone(),
            shell_id: "one".into(),
            rows: 24,
            cols: 80,
            bootstrap: None,
            command: Vec::new(),
        },
    ));
    drop(phone.attach(
        loopflow_execution::machine::wire::ServerOperation::WorkspaceShellAttach {
            workspace_id: workspace.clone(),
            machine: there.clone(),
            shell_id: "one".into(),
        },
        &started["terminal_id"],
    ));
    phone.request(Operation::Server(
        loopflow_execution::machine::wire::ServerOperation::WorkspaceShellClose {
            workspace_id: workspace.clone(),
            machine: there.clone(),
            shell_id: "one".into(),
        },
    ));

    // Planning writes name the Work alone, and ownership goes to its writer.
    phone.request(Operation::Write(Write::WorkUpdate {
        work_id: work.clone(),
        notes: Some("Revised from the phone".into()),
        rank: None,
    }));
    let claimed = phone.request(Operation::Write(Write::WorkClaim {
        work_id: work.clone(),
    }));
    assert_eq!(claimed["log"][0]["task_id"], work.as_str(), "{claimed}");
    use loopflow_storage::sqlite::children::{ChildChoice, ChildPolicy};
    phone.request(Operation::Write(Write::WorkComplete {
        work_id: work.clone(),
        children: Some(ChildChoice::any(ChildPolicy::Rehome)),
    }));
    let reopened = phone.request(Operation::Write(Write::WorkReopen {
        work_id: work.clone(),
    }));
    assert_eq!(reopened["id"], work.as_str(), "{reopened}");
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
        session_id: id.into(),
        work_id: Some(task.clone()),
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
        session_id: id.into(),
        work_id: Some(task.clone()),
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
        session_id: id.into(),
        work_id: Some(task.clone()),
        more: cut["more"].as_str().unwrap().into(),
        machine: None,
    }));
    assert_eq!(chunk["text"], &long[cut["text"].as_str().unwrap().len()..]);

    // The same Session lists by its Work's ID, opened from here.
    let listed = phone.request(Operation::Read(Read::SessionInventory {
        work_id: Some(task.clone()),
        machine: None,
        headless: true,
        finished: false,
        since: None,
        after: None,
        limit: 20,
    }));
    assert_eq!(listed["entries"][0]["id"], id, "{listed}");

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

    let steer = |work_id, message: &str| Write::SteerSend {
        sender_session_id: None,
        target: loopflow_model::contract::SteerTarget::Session {
            session_id: id.into(),
        },
        body: message.into(),
        delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
        work_id,
        machine: None,
    };
    let mut steer_there = |message, request_id| {
        phone.request_frame(
            Operation::Write(steer(Some(task.clone()), message)),
            Some(request_id),
        )
    };
    let (message, request_id) = (
        "Keep the remote conversation on course",
        "session-steer-on-mini",
    );
    let drop_reply = flags.join("drop-session-steer");
    // A warm pipe drops its reply after mini commits. No automatic resend.
    fs::write(&drop_reply, "").unwrap();
    let unconfirmed = steer_there(message, request_id);
    assert_eq!(unconfirmed["code"], "outcome_unknown", "{unconfirmed}");
    assert!(plan.local.command_answer(request_id).unwrap().is_none());
    let remembered = plan.remote.command_answer(request_id).unwrap().unwrap();
    let receipt: SteerReceipt = serde_json::from_value(remembered.outcome.unwrap()).unwrap();
    let owner = plan.remote.saved_local_machine().unwrap().id;
    assert_eq!(steer_frames(&flags), [json!([request_id, owner])]);
    sweep_answer(&plan.remote, request_id);
    let steers = plan.remote.session_steers(id, 0, 32).unwrap().items;
    assert_eq!(steers.len(), 1);
    assert_eq!(steers[0].steer.id, receipt.steer_id);
    assert_eq!(steers[0].steer.text, message);
    assert_eq!(steers[0].steer.author, Author::Named("Phone caller".into()));

    let delivery = |steer: SteerId, task| Read::SteerGet {
        steer_id: steer,
        work_id: task,
        machine: None,
    };
    let delivery_there = || delivery(receipt.steer_id.clone(), Some(task.clone()));
    // Use a separate connection for delivery so receipt updates don't depend on
    // the phone's transcript subscription or its request/reply traffic.
    let mut deliveries = Connection::open_at(Path::new(&socket)).unwrap();
    deliveries
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let delivery_id = deliveries.subscribe(delivery_there()).unwrap();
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
    assert_eq!(resent["revisions"], json!(remembered.revisions));
    assert_eq!(steer_frames(&flags), vec![json!([request_id, owner]); 2]);
    let steers = phone.request(Operation::Server(
        loopflow::server::wire::ServerOperation::SessionSteers {
            session_id: id.into(),
            work_id: Some(task.clone()),
            machine: None,
            after: 0,
            limit: 32,
        },
    ));
    assert_eq!(steers["items"].as_array().unwrap().len(), 1);
    assert_eq!(steers["items"][0]["steer"]["id"], receipt.steer_id.as_str());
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
                resume: None,
            },
        );
        tailscale::text(&mut phone.control)
    };
    let missing = subscribe(
        &mut phone,
        "missing",
        Read::SessionTranscript {
            session_id: "missing".into(),
            work_id: Some(task.clone()),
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
    assert!(refused.to_string().contains("mini"), "{refused}");
    let refused = client
        .query(delivery_there())
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(refused.code, ErrorCode::Unavailable);
    assert!(refused.to_string().contains("mini"), "{refused}");

    let local_text = "on laptop ".repeat(800);
    seed_session("local", &plan.local, local_thread, &local_text);
    let local = Read::SessionTranscript {
        session_id: id.into(),
        work_id: None,
        before: None,
        machine: None,
    };
    let local_page = client.request(local).unwrap().result;
    assert_eq!(local_page["conversation"]["agent_session_id"], local_thread);
    let cut = &local_page["conversation"]["content"]["turns"][0]["items"][0]["content"]["body"];
    let local_chunk = client
        .request(Read::SessionTranscriptChunk {
            session_id: id.into(),
            work_id: None,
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

/// The Task's live Workspace in one Machine's store.
fn live_workspace(
    machine: &rusqlite::Connection,
    task: &loopflow_model::id::WorkId,
) -> loopflow_model::id::WorkspaceId {
    let id: String = machine
        .query_row(
            "SELECT id FROM workspaces WHERE work_id=?1 AND ended_at IS NULL",
            [task.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    loopflow_model::id::WorkspaceId::parse(&id).unwrap()
}

#[test]
fn server_routed_task_workspace() {
    use loopflow::lf::commands::read::Read;
    use loopflow::lf::commands::write::Write;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;

    let fixture = preview_machines();
    let offline = fixture.root.path().join("bin/ssh.offline");
    let plan = SharedPlan::new(&fixture);
    let issue = uuid::Uuid::new_v4().to_string();
    let task = loopflow_model::id::WorkId::from_issue(&issue);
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
    let work_id = task.clone();
    // A client lists the Work's Workspaces where it runs, then reads on the holder.
    let workspaces = |client: &mut Connection| {
        let list = client
            .request(Read::WorkspaceList {
                work_id: Some(work_id.clone()),
                machine: None,
            })
            .unwrap()
            .result;
        serde_json::from_value::<loopflow_model::contract::WorkspaceList>(list)
            .unwrap()
            .workspaces
    };
    let file_of = |workspace_id, machine| Read::WorkspaceFile {
        workspace_id,
        machine,
        path: file.into(),
        at: None,
        max_bytes: None,
    };
    let held = workspaces(&mut client).remove(0).id;
    let before_move = client.request(file_of(held, None)).unwrap().result;
    assert_eq!(before_move["content"], "old laptop copy");
    loopflow_execution::store::ownership::begin_task_move(&plan.local, &task, &mini.id).unwrap();
    assert!(workspaces(&mut client).is_empty());

    checkout(&peer, task.as_str(), &plan.remote_path);
    fs::write(plan.remote_path.join(file), "from mini\n").unwrap();
    git(&plan.remote_path, &["add", file]);
    git(&plan.remote_path, &["commit", "-qm", "File on mini"]);
    let remote_workspace = workspaces(&mut client).remove(0).id;
    let tree = client
        .request(Read::WorkspaceFiles {
            workspace_id: remote_workspace.clone(),
            machine: Some(mini.id.clone()),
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
    let read_file = file_of(remote_workspace.clone(), Some(mini.id.clone()));
    let original = client.request(&read_file).unwrap().result;
    assert_eq!(original["content"], "from mini\n");
    support::record_graph(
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
    // Mini answers; its files stay in its checkout.
    let listed = workspaces(&mut client).remove(0);
    assert_eq!(listed.path, plan.remote_path.to_str().unwrap());
    let sessions = |task: Option<loopflow_model::id::WorkId>| Read::SessionInventory {
        work_id: task,
        machine: None,
        headless: true,
        finished: false,
        since: None,
        after: None,
        limit: 1,
    };
    let scoped = client.request(sessions(Some(task.clone()))).unwrap().result;
    assert_eq!(scoped["entries"][0]["id"], session);
    // Read here, mini's record names this Machine's Task and opens with `lf open`.
    let record = &scoped["entries"][0];
    assert_eq!(record["task_ids"][0], task.as_str(), "{record}");
    assert_eq!(record["work"], task.as_str(), "{record}");
    assert!(!record.to_string().contains("lf resume"), "{record}");
    let argv = record["open_argv"].as_array().unwrap();
    assert_eq!(argv[1..3], ["open", "--work"], "{record}");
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
    let (other, other_task) = task_on_mini(&fixture);
    // A Reset sent to mini keeps its receipt there; naming the Task reads it.
    peer.execute(
        "INSERT INTO creation_receipts
            (request_id,kind,fingerprint,task_id,session_id,artifact_key,milestone,result,created_at,updated_at,run)
            VALUES ('reset-on-mini','session.new','fingerprint',NULL,'session_1',NULL,'stopping',NULL,1,1,0)",
        [],
    )
    .unwrap();
    let mut receipt = |task| {
        client
            .request(Read::CreationGet {
                creation_id: "reset-on-mini".into(),
                work_id: task,
                machine: None,
            })
            .unwrap()
            .result
    };
    assert_eq!(receipt(None), Value::Null);
    let routed = receipt(Some(task.clone()));
    assert_eq!(routed["creation_id"], "reset-on-mini", "{routed}");
    assert_eq!(routed["session_id"], "session_1");
    assert_eq!(peer_client(), (connection_id.clone(), requests + 3));

    // Both saves go to mini's Workspace. The laptop's revision must conflict there.
    let save = |client: &mut Connection, base: &Value| {
        client
            .request(Write::WorkspaceFileSave {
                workspace_id: remote_workspace.clone(),
                machine: Some(mini.id.clone()),
                path: file.into(),
                revision: base["revision"].as_str().unwrap().into(),
                content: "edited on mini\n".into(),
            })
            .unwrap()
            .result
    };
    let conflict = save(&mut client, &before_move);
    assert_eq!(conflict["published"], false);
    assert_eq!(conflict["file"]["content"], "from mini\n");
    assert_eq!(save(&mut client, &original)["published"], true);
    assert_eq!(
        fs::read_to_string(plan.remote_path.join(file)).unwrap(),
        "edited on mini\n"
    );
    assert_eq!(
        fs::read_to_string(plan.local_path.join(file)).unwrap(),
        "old laptop copy"
    );
    assert_eq!(peer_client(), (connection_id, requests + 5));
    let changes = client
        .request(Read::WorkspaceChanges {
            workspace_id: remote_workspace.clone(),
            machine: Some(mini.id.clone()),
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
        .request(Read::WorkspaceDiff {
            workspace_id: remote_workspace.clone(),
            machine: Some(mini.id.clone()),
            path: Some(file.into()),
            base: "head".into(),
            head: None,
            draft: None,
        })
        .unwrap()
        .result;
    assert!(diff["patch"].as_str().unwrap().contains("+edited on mini"));

    // Work selectors must follow the move even with a local checkout still present.
    assert_eq!(
        fixture.json(&["work", "diff", "WORK-42", file, "--base", "head", "--json"]),
        diff
    );
    assert_eq!(
        fixture.json(&[
            "work",
            "diff",
            task.as_str(),
            "--files",
            "--base",
            "head",
            "--json"
        ]),
        changes
    );
    // The draft fits the file limit, but its JSON escapes need an upload ticket.
    let draft = "\"".repeat(loopflow_execution::machine::wire::MAX_MESSAGE / 2);
    let preview = client
        .request(Read::WorkspaceDiff {
            workspace_id: remote_workspace.clone(),
            machine: Some(mini.id.clone()),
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
        let followed = "session_00000000000040008000000000000001";
        other.remote.test_session(
            followed,
            &loopflow_storage::session_record::new_artifact_key(),
        );
        peer.execute(
            "UPDATE agent_sessions SET task_id=?1 WHERE id=?2",
            [other_task.as_str(), followed],
        )
        .unwrap();
        // The laptop's own record of that Session, under another title.
        other.local.test_session(
            followed,
            &loopflow_storage::session_record::new_artifact_key(),
        );
        local
            .execute(
                "UPDATE agent_sessions SET task_id=?1, title='Held on the laptop' WHERE id=?2",
                [other_task.as_str(), followed],
            )
            .unwrap();
        let watch_id = watches
            .subscribe(Read::SessionShow {
                session_id: followed.into(),
                work_id: Some(other_task.clone()),
                machine: None,
            })
            .unwrap();
        let held_on_mini = available_reading(&mut watches, &watch_id);
        assert_eq!(held_on_mini["body"]["status"]["id"], followed);
        peer.execute(
            "UPDATE agent_sessions SET title='An edit on mini' WHERE id=?1",
            [followed],
        )
        .unwrap();
        assert_eq!(
            available_reading(&mut watches, &watch_id)["body"]["status"]["title"],
            "An edit on mini"
        );
        watches.checkpoint(&watch_id, 17).unwrap();
        while available_reading(&mut watches, &watch_id)["answers"] != 17 {}

        // A shell stays on the Machine that holds its Workspace, wherever the
        // Task moves.
        let moving_workspace = live_workspace(&peer, &other_task);
        let moving_shell = || WorkspaceShellAttach {
            workspace_id: moving_workspace.clone(),
            machine: Some(mini.id.clone()),
            shell_id: "moving-shell".into(),
        };
        let moving = client
            .request(WorkspaceShellStart {
                workspace_id: moving_workspace.clone(),
                machine: Some(mini.id.clone()),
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
        other.exchange();
        while available_reading(&mut watches, &watch_id)["body"]["status"]["title"]
            != "Held on the laptop"
        {}
        client.request(moving_shell()).unwrap();
        client
            .request(WorkspaceShellClose {
                workspace_id: moving_workspace.clone(),
                machine: Some(mini.id.clone()),
                shell_id: "moving-shell".into(),
            })
            .unwrap();
        held_ended(&peer, &moving["terminal_id"]);
        // The fresh SSH handshake on re-route fails until mini is reachable.
        fs::write(&offline, "").unwrap();
        loopflow_execution::store::ownership::move_claim(&other.local, &other_task, &mini.id)
            .unwrap();
        // Drain readings from before the move until the stream has tried mini.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let frame = watches
                .reading(&watch_id)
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
        other.exchange();
        fs::remove_file(&offline).unwrap();
        assert_eq!(
            available_reading(&mut watches, &watch_id)["body"]["status"]["title"],
            "An edit on mini"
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
        take_over: false,
        session_id: session.into(),
        work_id: Some(task.clone()),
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
        session_id: session.into(),
        terminal_id: None,
        work_id: task,
        machine: None,
    };
    let unrouted = client
        .request(attach(None))
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(unrouted.code, ErrorCode::NotFound, "{unrouted:?}");
    let issued = client.request(attach(Some(task.clone()))).unwrap().result;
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

    let mut viewer = phone.attach(attach(Some(task.clone())), &held);
    use loopflow_execution::transport::wire::{frame, Tag};
    viewer
        .send(tokio_tungstenite::tungstenite::Message::binary(frame(
            Tag::Input,
            b"hello\r",
        )))
        .unwrap();
    phone_terminal_shows(viewer, &format!("received hello {expected}"));

    // A Workspace shell starts in mini's checkout, once, and attaches the same way.
    use loopflow::server::wire::ServerOperation::{
        WorkspaceShellAttach, WorkspaceShellClose, WorkspaceShellStart,
    };
    let workspace = live_workspace(&peer, &task);
    let start = WorkspaceShellStart {
        workspace_id: workspace.clone(),
        machine: Some(mini.id.clone()),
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
    let shell_attach = || WorkspaceShellAttach {
        workspace_id: workspace.clone(),
        machine: Some(mini.id.clone()),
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
        .request(WorkspaceShellClose {
            workspace_id: workspace.clone(),
            machine: Some(mini.id.clone()),
            shell_id: "laptop-shell".into(),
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
    let pane = watches
        .subscribe(Read::SessionShow {
            session_id: session.into(),
            work_id: Some(work_id.clone()),
            machine: None,
        })
        .unwrap();
    let shown = |frame: &Value| frame["body"]["status"]["id"].clone();
    let initial = available_reading(&mut watches, &pane);
    assert_eq!(shown(&initial), session);
    watches.checkpoint(&pane, 41).unwrap();
    while available_reading(&mut watches, &pane)["answers"] != 41 {}
    fs::write(&offline, "").unwrap();
    drop(server_on_mini);
    loop {
        let frame = watches.reading(&pane).unwrap().unwrap();
        if let Some(reason) = frame["unavailable"].as_str() {
            assert!(
                reason.contains("mini") && frame["body"].is_null(),
                "{frame}"
            );
            break;
        }
        assert_eq!(shown(&frame), shown(&initial));
    }
    watches.checkpoint(&pane, 42).unwrap();
    loop {
        let retry = watches.reading(&pane).unwrap().unwrap();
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
    let recovered = available_reading(&mut watches, &pane);
    assert_eq!(shown(&recovered), shown(&initial));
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
    assert_eq!(save(&mut client, &original)["published"], false);
    fs::write(offline, "").unwrap();
    drop(restarted);
    let offline = client
        .request(&read_file)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(offline.code, ErrorCode::Unavailable);
    let data = offline.data.as_ref().unwrap();
    assert_eq!(data["resource"], "machine");
    assert_eq!(data["machine_label"], "mini");
    assert!(offline.to_string().contains("mini"));
}

fn checkout_on_mini(
    fixture: &Machines,
    plan: &SharedPlan,
    task: &loopflow_model::id::WorkId,
) -> std::path::PathBuf {
    // Give only mini an open PR so the test observes which Machine closes it.
    // The incoming PATH must find this stub before a runner's /usr/bin/gh.
    let repo = loopflow_execution::repository::RepoId::discover(&plan.remote_path).unwrap();
    let prs = serde_json::json!([{
        "number": 7, "state": "OPEN", "headRepository": {"nameWithOwner": repo.as_str()}
    }]);
    executable(
        &fixture.root.path().join("remote/bin/gh"),
        &format!(
            r#"#!/bin/sh
case "$1 $2" in
"pr list") echo '{prs}' ;;
"pr close") echo "$3" > "$HOME/closed" ;;
*) exit 1 ;;
esac
"#
        ),
    );
    assert_success(
        &mini_command(fixture, &["work", "checkout", task.as_str()])
            .current_dir(&plan.remote_path)
            .output()
            .unwrap(),
    );
    plan.remote.task_checkout(task).unwrap().unwrap().worktree
}

fn send_abandon(socket: &str, task: &loopflow_model::id::WorkId) -> anyhow::Result<Value> {
    use loopflow::lf::commands::write::Write;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;

    let mut client = Connection::open_at(Path::new(socket))?;
    let answer = client.request(Operation::Write(Write::WorkAbandon {
        work_id: task.clone(),
        children: None,
    }))?;
    Ok(answer.result)
}

#[test]
fn served_abandon_runs_on_the_holder_and_never_falls_back_locally() {
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_storage::{execution::TaskState, process::Starter};

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let checkout = checkout_on_mini(&fixture, &plan, &task);
    let branch = plan.remote.task(&task).unwrap().unwrap().branch;
    let label = plan.remote.work_label(&task).unwrap();
    let _mini = served_mini(&fixture);
    let (_server, socket) = served(&fixture);

    plan.remote
        .begin_task_pause(&task, &Starter::Person { name: None }, vec![])
        .unwrap();
    let refused = send_abandon(&socket, &task).unwrap_err();
    assert!(
        refused.to_string().contains("still stopping"),
        "{refused:#}"
    );
    assert_eq!(plan.local.task_state(&task).unwrap(), TaskState::Unstarted);
    assert_eq!(plan.remote.task_state(&task).unwrap(), TaskState::Idle);
    assert!(checkout.exists());
    plan.remote.settle_task_pause(&task, false).unwrap();

    let down = fixture.root.path().join("bin/ssh.offline");
    fs::write(&down, "").unwrap();
    let offline = send_abandon(&socket, &task)
        .unwrap_err()
        .downcast::<Error>()
        .unwrap();
    assert_eq!(offline.code, ErrorCode::Unavailable, "{offline:?}");
    assert!(offline.to_string().contains("mini"), "{offline:?}");
    assert_eq!(plan.local.task_state(&task).unwrap(), TaskState::Unstarted);
    assert_eq!(plan.remote.task_state(&task).unwrap(), TaskState::Idle);
    assert!(checkout.exists());

    fs::remove_file(down).unwrap();
    let answer = send_abandon(&socket, &task).unwrap();
    assert_eq!(answer, serde_json::json!({"label":label, "retained":null}));
    assert_eq!(plan.remote.task_state(&task).unwrap(), TaskState::Abandoned);
    assert!(!checkout.exists());

    assert_eq!(
        fs::read_to_string(fixture.root.path().join("remote/closed"))
            .unwrap()
            .trim(),
        "7"
    );
    assert!(git(&plan.remote_path, &["branch", "--list", &branch]).is_empty());

    let (dirty_plan, dirty) = task_on_mini(&fixture);
    let retained = checkout_on_mini(&fixture, &dirty_plan, &dirty);
    fs::write(retained.join("notes"), "keep me").unwrap();
    let answer = send_abandon(&socket, &dirty).unwrap();
    let label = dirty_plan.remote.work_label(&dirty).unwrap();
    assert_eq!(answer["retained"], format!("{label} is canceled. Checkout has uncommitted changes. Discard them: lf work abandon {label} --force"));
    assert!(retained.join("notes").exists());
}

#[test]
fn served_abandon_stays_here_for_a_default_or_a_teammates_claim() {
    use loopflow_execution::store::ownership::task_execution_route;
    use loopflow_storage::execution::TaskState;

    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    let claimed = plan.task();
    let unclaimed = plan.task();
    git(&plan.remote_path, &["config", "user.email", "ada@test.com"]);
    git(
        &plan.local_path,
        &["config", "user.email", "grace@test.com"],
    );
    assert_success(
        &mini_command(&fixture, &["work", "claim", claimed.as_str()])
            .current_dir(&plan.remote_path)
            .output()
            .unwrap(),
    );
    plan.exchange();
    assert_success(
        &fixture
            .command(&["--work", "owners", "config", "set", "machine.tasks", "mini"])
            .current_dir(&plan.local_path)
            .output()
            .unwrap(),
    );
    fs::write(fixture.root.path().join("bin/ssh.offline"), "").unwrap();
    let (_server, socket) = served(&fixture);
    for task in [unclaimed, claimed] {
        let route = task_execution_route(&plan.local, &task).unwrap();
        assert_eq!(
            route.machine_id,
            plan.remote.saved_local_machine().unwrap().id
        );
        send_abandon(&socket, &task).unwrap();
        assert_eq!(plan.local.task_state(&task).unwrap(), TaskState::Abandoned);
        assert_eq!(plan.remote.task_state(&task).unwrap(), TaskState::Unstarted);
    }
}

/// A command with no input must finish while stdin is still open at the terminal.
fn output_with_open_stdin(command: &mut Command) -> Vec<u8> {
    use std::time::{Duration, Instant};

    let mut cli = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while cli.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = cli.kill();
            let _ = cli.wait();
            panic!("remote command waited for stdin EOF");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = cli.wait_with_output().unwrap();
    assert_success(&output);
    output.stdout
}

#[test]
fn served_abandon_cli_preserves_the_target_and_cleanup_options() {
    use loopflow_model::plan::PlanField;
    use loopflow_storage::execution::TaskState;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let checkout = checkout_on_mini(&fixture, &plan, &task);
    fs::write(checkout.join("notes"), "discard me").unwrap();
    let child = plan.task();
    plan.remote
        .save_work(&child, &[PlanField::Parent(Some(task.clone()))], None)
        .unwrap();
    plan.local
        .save_work(&task, &[PlanField::ShortName(Some("draft".into()))], None)
        .unwrap();

    let down = fixture.root.path().join("bin/ssh.offline");
    fs::write(&down, "").unwrap();
    let offline = fixture
        .command(&["work", "abandon", task.as_str()])
        .current_dir(&plan.local_path)
        .output()
        .unwrap();
    assert!(!offline.status.success());
    let error = String::from_utf8(offline.stderr).unwrap();
    assert!(
        error.contains("mini") && error.contains("unreachable"),
        "{error}"
    );
    assert_eq!(plan.local.task_state(&task).unwrap(), TaskState::Unstarted);
    assert_eq!(plan.remote.task_state(&task).unwrap(), TaskState::Idle);
    fs::remove_file(down).unwrap();

    let output = output_with_open_stdin(
        fixture
            .command(&[
                "abandon",
                "owners/draft",
                "--force",
                "--children",
                "abandon",
                "--reason",
                "replace owners/draft",
                "--json",
            ])
            .current_dir(&plan.local_path),
    );
    let answer: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(answer["task"]["id"], task.as_str());
    assert_eq!(answer["task"]["end_reason"], "replace owners/draft");
    assert_eq!(plan.remote.task_state(&task).unwrap(), TaskState::Abandoned);
    assert_eq!(
        plan.remote.task_state(&child).unwrap(),
        TaskState::Abandoned
    );
    assert!(!checkout.exists());
}

#[test]
fn served_ownership_routes_to_its_writer_and_never_falls_back_locally() {
    use loopflow::lf::commands::write::Write as Mutation;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;
    use std::time::Duration;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let _mini = served_mini(&fixture);
    let (server, socket) = served(&fixture);
    let send = |claimed| {
        let mut connection = Connection::open_at(Path::new(&socket)).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let work_id = task.clone();
        connection.request(Operation::Write(if claimed {
            Mutation::WorkClaim { work_id }
        } else {
            Mutation::WorkUnassign { work_id }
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
    output_with_open_stdin(&mut fixture.command(&["task", "claim", task.as_str(), "--json"]));
    executable(
        &fixture.root.path().join("bin/ssh"),
        "#!/bin/sh\necho 'peer unavailable' >&2\nexit 255\n",
    );
    let refused = send(false)
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
    assert!(
        refused.to_string().contains("peer unavailable")
            || refused.to_string().contains("unavailable"),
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
fn served_ownership_is_unavailable_when_the_writer_is_unknown() {
    use loopflow::lf::commands::write::Write as Mutation;
    use loopflow::server::wire::Operation;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::machine::client::Connection;
    use loopflow_execution::store::ownership::task_ownership;

    let fixture = preview_machines();
    let plan = SharedPlan::new(&fixture);
    let task = plan.task();
    let missing = loopflow_execution::durable::MachineId::new();
    loopflow_execution::store::ownership::move_claim(&plan.remote, &task, &missing).unwrap();
    plan.exchange();
    let _mini = served_mini(&fixture);
    assert_success(&fixture.run(&["machine", "hub", "mini"]));
    let (_server, socket) = served(&fixture);
    let local = task_ownership(&plan.local, &task).unwrap();
    for mutation in [
        Mutation::WorkClaim {
            work_id: task.clone(),
        },
        Mutation::WorkUnassign {
            work_id: task.clone(),
        },
    ] {
        let refused = Connection::open_at(Path::new(&socket))
            .unwrap()
            .request(Operation::Write(mutation))
            .unwrap_err()
            .downcast::<Error>()
            .unwrap();
        assert_eq!(refused.code, ErrorCode::Unavailable, "{refused:?}");
        assert!(
            refused.to_string().contains(missing.as_str()),
            "{refused:?}"
        );
        assert_eq!(task_ownership(&plan.local, &task).unwrap(), local);
    }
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
fn task_on_mini(fixture: &Machines) -> (SharedPlan, loopflow_model::id::WorkId) {
    let plan = SharedPlan::new(fixture);
    let task = plan.task();
    loopflow_execution::store::ownership::claim_task(&plan.remote, &task)
        .unwrap()
        .unwrap();
    plan.exchange();
    (plan, task)
}

#[test]
fn routed_run_leaves_reply_stdin_for_the_owner() {
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let remote = fixture.root.path().join("remote");
    let lf = remote.join(".local/bin/lf");
    let script = fs::read_to_string(&lf).unwrap();
    executable(
        &lf,
        &script.replacen(
            "#!/bin/sh",
            r#"#!/bin/sh
case "$*" in *"--reason -"*) cat > "$HOME/reply"; exit $? ;; esac"#,
            1,
        ),
    );
    let mut child = fixture
        .command(&["run", task.as_str(), "--reason", "-"])
        .current_dir(&plan.local_path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let reply = "`review.html` § f1: File Task\nRationale.\n".as_bytes();
    child.stdin.take().unwrap().write_all(reply).unwrap();
    assert_success(&child.wait_with_output().unwrap());
    assert_eq!(fs::read(remote.join("reply")).unwrap(), reply);
}

fn mini_command(fixture: &Machines, args: &[&str]) -> Command {
    let remote = fixture.root.path().join("remote");
    let mut command = Command::new(remote.join(".local/bin/lf"));
    command
        .env_clear()
        .env("HOME", &remote)
        .env("PATH", format!("{}/bin:/usr/bin:/bin", remote.display()))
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
    let mut welcome: Value = serde_json::from_str(include_str!(
        "../../loopflow-execution/tests/fixtures/dto/server/welcome.json"
    ))
    .unwrap();
    let local_store =
        loopflow_execution::store::open_sqlite(&fixture.root.path().join("local/loopflow.db"))
            .unwrap();
    let mini = loopflow_execution::store::machines::machines(&local_store)
        .unwrap()
        .into_iter()
        .find(|machine| machine.label.as_deref() == Some("mini"))
        .expect("mini registered on local");
    welcome["machine"]["id"] = mini.id.as_str().into();
    welcome["machine"]["label"] = "mini".into();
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
id=$(printf '%s' "$request" | sed 's/^{{"type":"[a-z_]*","id":"\([^"]*\)".*/\1/')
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
    task: &loopflow_model::id::WorkId,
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
    task: &loopflow_model::id::WorkId,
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
    fs::write(plan.local_path.join(graph), "- cmd: flow show coverage\n").unwrap();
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
    fs::write(plan.local_path.join(graph), "- cmd: flow show coverage\n").unwrap();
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
        "- cmd: flow show no-such-graph\n",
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
    let held = fixture.run(&["work", "update", task.as_str(), "--auto", "off"]);
    assert!(held.status.success(), "{held:?}");
    let said = String::from_utf8_lossy(&held.stdout);
    let identifier = plan.remote.task(&task).unwrap().unwrap().identifier;
    assert!(said.contains(&format!("{identifier}: auto off")), "{said}");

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
    assert_eq!(request["operation"]["kind"], "work.auto");
    assert_eq!(request["operation"]["work_id"], task.as_str());
}

/// `lf task status --subscribe` for a Task mini runs prints the readings of
/// mini's `lf`.
#[test]
fn a_status_subscription_for_a_task_mini_runs_reads_mini() {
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
    assert!(commands.contains("exec 'lf' 'task' 'status'"), "{commands}");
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
    run(&["--work", "owners", "set", "machine", "mini"]);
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
        serde_json::from_slice(&run(&["--work", task.as_str(), "task", "status", "--json"]))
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
            .filter(|line| line.starts_with("exec 'lf' 'task' 'status'"))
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
        format!("machine {owner} is not added; run lf machine add {owner} first"),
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

fn steer_frames(flags: &Path) -> Vec<Value> {
    fs::read_to_string(flags.join("steer-frames"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn sweep_answer(store: &loopflow_storage::sqlite::SqliteStore, key: &str) {
    let answer = store.command_answer(key).unwrap().unwrap();
    let db = rusqlite::Connection::open(store.path().unwrap()).unwrap();
    db.execute(
        "UPDATE command_answers SET answered_at=0 WHERE request_id=?1",
        [key],
    )
    .unwrap();
    store
        .record_command_answer("trigger-sweep", &answer)
        .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM command_answers WHERE request_id=?1",
            [key],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

fn assert_steer_sender(store: &loopflow_execution::store::sqlite::SqliteStore, receipt: &Value) {
    let sender: String = rusqlite::Connection::open(store.path().unwrap())
        .unwrap()
        .query_row(
            "SELECT sender_session_id FROM steers WHERE id=?1",
            [receipt["steer_id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sender, "writer");
}

#[test]
fn cross_machine_steer_recovers_the_original_task_owner_after_a_move() {
    use loopflow::lf::commands::write::Write;
    use loopflow_execution::{
        engine::{Error, ErrorCode},
        machine::client::Connection,
        store::ownership,
    };
    use loopflow_model::contract::SteerTarget;
    use serde_json::json;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let mini = plan.remote.saved_local_machine().unwrap().id;
    let laptop = plan.local.saved_local_machine().unwrap().id;
    let flags = fixture.root.path().join("flags");
    hub_ssh(&fixture, &flags);
    let _owner = served_mini(&fixture);
    let (server, socket) = served(&fixture);
    let request = Write::SteerSend {
        sender_session_id: Some("writer".into()),
        target: SteerTarget::Work {
            work_id: task.clone(),
        },
        body: "Keep the retry cap at 60s.".into(),
        delivery: loopflow_storage::steer::SteerDeliveryMode::AfterTurn,
        work_id: None,
        machine: None,
    };
    let key = "lost-task";
    let send = |socket: &str, request: &Write| {
        Connection::open_at(Path::new(socket))
            .unwrap()
            .request_with_key(request, key)
            .map_err(|e| e.downcast::<Error>().unwrap())
    };
    let counts =
        || {
            rusqlite::Connection::open(plan.remote.path().unwrap()).unwrap().query_row(
            "SELECT (SELECT COUNT(*) FROM task_comments), (SELECT COUNT(*) FROM task_events),
             (SELECT COUNT(*) FROM steers)", [], |row|
                Ok((row.get::<_,i64>(0)?, row.get::<_,i64>(1)?, row.get::<_,i64>(2)?))).unwrap()
        };
    // The owner's planning fence must be distinguishable from the gateway's.
    rusqlite::Connection::open(plan.remote.path().unwrap())
        .unwrap()
        .execute(
            "UPDATE store_revisions SET revision=revision+10000 WHERE domain='planning'",
            [],
        )
        .unwrap();
    let before = counts();
    fs::write(flags.join("drop-steer"), "").unwrap();
    assert_eq!(
        send(&socket, &request).unwrap_err().code,
        ErrorCode::OutcomeUnknown
    );
    assert_eq!(counts(), (before.0 + 1, before.1 + 1, before.2 + 1));
    assert_eq!(steer_frames(&flags), [json!([key, mini])]);
    assert!(plan.local.command_answer(key).unwrap().is_none());
    assert!(plan.local.task_steers(&task).unwrap().is_empty());
    let original = plan.remote.command_answer(key).unwrap().unwrap();
    let mut expected = original.outcome.unwrap();
    assert_steer_sender(&plan.remote, &expected);
    assert_eq!(expected["delivery"]["reached"], "owner");
    expected["delivery"]["sentence"] = json!(format!(
        "mini · {}",
        expected["delivery"]["sentence"].as_str().unwrap()
    ));
    expected["delivery"]["runs_on"] = json!({"id": mini, "label":"mini"});
    sweep_answer(&plan.remote, key);
    drop(server);
    ownership::move_claim(&plan.remote, &task, &laptop).unwrap();
    plan.exchange();
    let after_move = counts();
    let copies = plan.local.task_steers(&task).unwrap().len();
    let (_server, socket) = served(&fixture);
    let mut changed = request.clone();
    if let Write::SteerSend { machine, .. } = &mut changed {
        *machine = Some(mini.clone());
    }
    assert_eq!(
        send(&socket, &changed).unwrap_err().code,
        ErrorCode::Invalid
    );
    fs::write(flags.join("down"), "").unwrap();
    assert_eq!(
        send(&socket, &request).unwrap_err().code,
        ErrorCode::OutcomeUnknown
    );
    assert!(plan.local.command_answer(key).unwrap().is_none());
    fs::remove_file(flags.join("down")).unwrap();
    let recovered = send(&socket, &request).unwrap();
    assert_eq!(recovered.result, expected);
    assert_eq!(recovered.revisions, original.revisions);
    assert_ne!(
        recovered.revisions,
        Some(loopflow_model::revisions::Revisions::planning(
            plan.local.planning_revision().unwrap()
        ))
    );
    fs::write(flags.join("down"), "").unwrap();
    let measured = Connection::open_at(Path::new(&socket))
        .unwrap()
        .request_with_key(
            loopflow::server::wire::MeasuredOperation::Write {
                change: request.clone(),
            },
            key,
        )
        .unwrap();
    assert_eq!(measured.result["result"], expected);
    assert!(measured.result["work"].is_object());
    assert_eq!(measured.revisions, original.revisions);
    for store in [&plan.remote, &plan.local] {
        sweep_answer(store, key);
    }
    let again = send(&socket, &request).unwrap();
    assert_eq!(again.result, expected);
    assert_eq!(again.revisions, recovered.revisions);
    assert_eq!(counts(), after_move);
    assert_eq!(plan.local.task_steers(&task).unwrap().len(), copies);
    assert_eq!(steer_frames(&flags), vec![json!([key, mini]); 2]);
}

#[test]
fn cross_machine_steer_on_a_cold_pinned_session_stops_after_one_frame() {
    use loopflow::lf::commands::write::Write;
    use loopflow_execution::{
        engine::{Error, ErrorCode},
        machine::client::Connection,
    };
    use loopflow_model::contract::SteerTarget;
    use serde_json::json;

    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let mini = plan.remote.saved_local_machine().unwrap().id;
    let session = "session_00000000000040008000000000000000";
    plan.remote.test_session(
        session,
        &loopflow_storage::session_record::new_artifact_key(),
    );
    rusqlite::Connection::open(plan.remote.path().unwrap())
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET task_id=?1, interactive=0, skill='implement' WHERE id=?2",
            [task.as_str(), session],
        )
        .unwrap();
    let flags = fixture.root.path().join("flags");
    hub_ssh(&fixture, &flags);
    let _owner = served_mini(&fixture);
    let (_server, socket) = served(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let request = Write::SteerSend {
        sender_session_id: None,
        target: SteerTarget::Session {
            session_id: session.into(),
        },
        body: "Two intentional sends".into(),
        delivery: loopflow_storage::steer::SteerDeliveryMode::AfterTurn,
        work_id: Some(task.clone()),
        machine: Some(mini.clone()),
    };
    let key = "pinned";
    fs::write(flags.join("drop-session-steer"), "").unwrap();
    for response in [
        client.request(&request),
        client.request_with_key(&request, key),
    ] {
        assert_eq!(
            response.unwrap_err().downcast::<Error>().unwrap().code,
            ErrorCode::OutcomeUnknown
        );
    }
    assert_eq!(
        steer_frames(&flags),
        [json!([null, mini]), json!([key, mini])]
    );
    let original = plan.remote.command_answer(key).unwrap().unwrap();
    sweep_answer(&plan.remote, key);
    // Neither an undecodable success nor a missing owner revision can
    // become the gateway's answer, even after the original cache is gone.
    for field in ["result", "revisions"] {
        fs::write(flags.join("drop-session-steer"), field).unwrap();
        let err = client
            .request_with_key(&request, key)
            .unwrap_err()
            .downcast::<Error>()
            .unwrap();
        assert_eq!(err.code, ErrorCode::OutcomeUnknown, "{field}: {err}");
        assert!(plan.local.command_answer(key).unwrap().is_none());
    }
    fs::remove_file(flags.join("drop-session-steer")).unwrap();
    let recovered = client.request_with_key(&request, key).unwrap();
    assert_eq!(recovered.result, original.outcome.unwrap());
    assert_eq!(recovered.revisions, original.revisions);
    assert_eq!(
        plan.remote
            .session_steers(session, 0, 10)
            .unwrap()
            .items
            .len(),
        2
    );
    assert!(plan.local.session(session).unwrap().is_none());
    assert_eq!(steer_frames(&flags).len(), 5);

    // A pin naming the gateway also overrides the Task's current owner.
    let here = Write::SteerSend {
        sender_session_id: None,
        target: SteerTarget::Work {
            work_id: task.clone(),
        },
        body: "Save on laptop".into(),
        delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
        work_id: None,
        machine: Some(plan.local.saved_local_machine().unwrap().id),
    };
    let local = client.request_with_key(here, "here").unwrap();
    assert_eq!(local.result["delivery"]["reached"], "here");
    assert_eq!(steer_frames(&flags).len(), 5);
    assert!(plan.remote.task_steers(&task).unwrap().is_empty());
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
            .env("LF_AGENT_CALLER", serde_json::json!({"session_id":"writer", "origin_exec_id":uuid::Uuid::new_v4().to_string()}).to_string())
            .current_dir(&plan.local_path)
            .output()
            .unwrap()
    };
    let output = send("Use the existing parser");
    assert_success(&output);
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_steer_sender(&plan.remote, &receipt);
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
        .request(Operation::Write(Write::SteerSend {
            sender_session_id: None,
            target: loopflow_model::contract::SteerTarget::Work {
                work_id: task.clone(),
            },
            body: "Keep the saved parser".into(),
            delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
            work_id: None,
            machine: None,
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
    let send = |message: &str, key: &str| {
        Connection::open_at(Path::new(&socket))
            .unwrap()
            .request_with_key(
                Operation::Write(Write::SteerSend {
                    sender_session_id: None,
                    target: loopflow_model::contract::SteerTarget::Work {
                        work_id: task.clone(),
                    },
                    body: message.into(),
                    delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
                    work_id: None,
                    machine: None,
                }),
                key,
            )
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
    assert_eq!(send("   ", "blank").code, ErrorCode::Invalid);
    assert!(!dialed.exists());
    let error = send("Check the parser", "refusal");
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.data, Some(refusal["data"].clone()));
    fs::remove_file(&dialed).unwrap();
    assert_eq!(
        send("Check the parser", "refusal").code,
        ErrorCode::NotFound
    );
    assert!(!dialed.exists());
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
        .request(Operation::Write(Write::SteerSend {
            sender_session_id: Some("writer".into()),
            target: loopflow_model::contract::SteerTarget::Work {
                work_id: task.clone(),
            },
            body: "Check the fallback".into(),
            delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
            work_id: None,
            machine: None,
        }))
        .unwrap()
        .result;
    assert_steer_sender(&plan.local, &receipt);
    assert_eq!(receipt["delivery"]["reached"], "here", "{receipt}");
    assert_eq!(receipt["delivery"]["runs_on"]["id"], owner.as_str());
    assert!(
        receipt["delivery"]["sentence"]
            .as_str()
            .unwrap()
            .contains("unreachable"),
        "{receipt}"
    );
    // A pinned Machine is never replaced: unreachable means nothing is saved.
    let refused = Connection::open_at(Path::new(&socket))
        .unwrap()
        .request(Operation::Write(Write::SteerSend {
            sender_session_id: None,
            target: loopflow_model::contract::SteerTarget::Work {
                work_id: task.clone(),
            },
            body: "Only on mini".into(),
            delivery: loopflow_storage::steer::SteerDeliveryMode::Immediate,
            work_id: None,
            machine: Some(owner.clone()),
        }))
        .unwrap_err()
        .downcast::<loopflow_execution::engine::Error>()
        .unwrap();
    assert_eq!(
        refused.code,
        loopflow_execution::engine::ErrorCode::Unavailable,
        "{refused}"
    );
    assert!(!plan
        .local
        .task_steers(&task)
        .unwrap()
        .iter()
        .any(|steer| steer.text.contains("Only on mini")));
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
    assert_success(&fixture.run(&["machine", "rm", "mini"]));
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

/// A served `run.continue` for a Task mini runs is mini's `run.continue`: the laptop
/// starts nothing and returns mini's answer.
#[test]
fn a_served_run_for_a_task_mini_runs_starts_it_there() {
    use loopflow::lf::commands::write::Write as Mutation;
    use loopflow::server::wire::Operation;
    use loopflow_execution::machine::client::Connection;

    let fixture = preview_machines();
    let (_plan, task) = task_on_mini(&fixture);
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
        .request(Operation::Write(Mutation::RunContinue {
            work_id: task.clone(),
            flow: None,
            from: None,
            agent: None,
            machine: None,
        }))
        .unwrap()
        .result;
    drop(server);

    assert_eq!(started, running["result"]);
    let (_, request) = entry_input(&record);
    assert_eq!(request["operation"]["kind"], "run.continue");
    assert_eq!(request["operation"]["work_id"], task.as_str());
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
    let output = fixture.run(&["work", "update", task.as_str(), "--auto", "off", "--json"]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("mini runs lf 0.15.2: lf does not support server connect"),
        "{error}"
    );
    assert!(
        error.contains("Update mini: lf machine update mini"),
        "{error}"
    );
    assert!(
        error.contains("Or install mini's build here: lf install --version 0.15.2"),
        "{error}"
    );
    assert!(!ran.exists());
}

#[test]
fn a_peer_protocol_refusal_names_both_exact_build_repairs() {
    let fixture = preview_machines();
    let (plan, task) = task_on_mini(&fixture);
    let mini = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let refusal = serde_json::json!({
        "type": "error", "id": null, "code": "incompatible", "revisions": null,
        "sentence": "Server speaks protocol revisions 99–99", "machine": null,
        "data": {"server": {"revision": 99, "min_revision": 99}, "update": "client"}
    });
    executable(
        &fixture.root.path().join("remote/.local/bin/lf"),
        &format!(
            r#"#!/bin/sh
case "$1" in
--version) echo 'lf 99.0.0-rc.1';;
machine) echo '{mini}';;
server) read -r hello; printf '%s\n' '{refusal}';;
esac
"#
        ),
    );
    let output = fixture.run(&["work", "update", task.as_str(), "--auto", "off", "--json"]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("mini runs lf 99.0.0-rc.1: Server speaks protocol revisions 99–99"),
        "{error}"
    );
    assert!(error.contains("Install mini's build here: lf install --version 99.0.0-rc.1\n  Or update mini: lf machine update mini"), "{error}");
    assert_eq!(
        error.matches("lf machine update mini").count(),
        1,
        "{error}"
    );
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
    let output = fixture.run(&["work", "update", task.as_str(), "--auto", "off", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains(
            "lf --machine mini exited with status 101 before answering. Check lf machine ls --check mini. panicked at main.rs"
        ),
        "{error}"
    );
}

/// File reads and saves asked of the laptop's server reach mini's checkout,
/// never the one left on the laptop.
#[test]
fn served_workspace_files_read_and_save_on_the_owning_machine() {
    use loopflow::lf::commands::{read::Read, write::Write};
    use loopflow_execution::machine::client::Connection;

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

    let (_server, socket) = served(&fixture);
    let mut client = Connection::open_at(Path::new(&socket)).unwrap();
    let remote = loopflow_execution::store::machines::local_machine(&plan.remote)
        .unwrap()
        .id;
    let list: loopflow_model::contract::WorkspaceList = serde_json::from_value(
        client
            .query(Read::WorkspaceList {
                work_id: Some(task),
                machine: Some(remote.clone()),
            })
            .unwrap()
            .result,
    )
    .unwrap();
    let workspace_id = list.workspaces.into_iter().next().unwrap().id;
    let listed = client
        .query(Read::WorkspaceFiles {
            workspace_id: workspace_id.clone(),
            machine: Some(remote.clone()),
            path: String::new(),
            cursor: None,
            show_ignored: false,
        })
        .unwrap()
        .result;
    assert!(listed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["path"] == "notes.txt"));
    let read = Read::WorkspaceFile {
        workspace_id: workspace_id.clone(),
        machine: Some(remote.clone()),
        path: "notes.txt".into(),
        at: None,
        max_bytes: None,
    };
    let original = client.query(read.clone()).unwrap().result;
    assert_eq!(original["content"], "written on mini\n");
    let save = Write::WorkspaceFileSave {
        workspace_id,
        machine: Some(remote),
        path: "notes.txt".into(),
        revision: original["revision"].as_str().unwrap().into(),
        content: "saved from the laptop\n".into(),
    };
    let saved = client.request(save.clone()).unwrap().result;
    assert_eq!(saved["published"], true);
    let directory = Path::new(saved["recovery"]["directory"].as_str().unwrap());
    assert!(directory.starts_with(plan.remote_path.join(".git/loopflow-file-recovery")));
    assert_eq!(
        saved["recovery"],
        serde_json::json!({"directory": directory, "changed": false})
    );
    assert_eq!(
        fs::read_to_string(directory.join("displaced")).unwrap(),
        "written on mini\n"
    );
    let refused = client.request(save).unwrap().result;
    assert_eq!(refused["published"], false);
    assert_eq!(refused.get("recovery"), Some(&Value::Null));
    let reply: loopflow_execution::ops::workspace::files::WorkspaceFileSave =
        serde_json::from_value(refused.clone()).unwrap();
    assert_eq!(serde_json::to_value(reply).unwrap(), refused);

    let reread = client.query(read).unwrap().result;
    assert_eq!(reread, refused["file"]);
    assert_eq!(reread, saved["file"]);
    assert!(reread.get("recovery").is_none());
    assert!(reread.get("recoveries").is_none());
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
    let output = fixture.run(&["work", "update", task.as_str(), "--auto", "off", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains(
            "unreachable: run ssh -o ControlPath=none -- 'mini' to check the address, network and SSH service: ssh: connect to host mini port 22: Connection refused"
        ),
        "{error}"
    );
    assert!(!error.contains("destination said"), "{error}");
    assert!(!error.contains("lf server status"), "{error}");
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
            take_over: false,
            session_id: session.into(),
            request: uuid::Uuid::new_v4().to_string(),
            rows: 24,
            cols: 80,
            work_id: None,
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
    let notice = format!("This conversation moved to mini: lf resume --work {identifier}");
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
        .command(&["machine", "ondemand", "end", "mini"])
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
    let listed = fixture.json(&["machine", "ls", "--json"]);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["route"], "local");
    assert_eq!(listed[0]["hub"], true);
    let checked = fixture.json(&["machine", "ls", "--check", "--json"]);
    let checked = checked.as_array().unwrap();
    assert!(
        checked.iter().all(|row| row["machine"]["route"] == "local"),
        "{checked:?}"
    );
    let listed = fixture.command(&["machine", "ls"]).output().unwrap();
    assert_success(&listed);
    assert!(String::from_utf8_lossy(&listed.stdout).ends_with("  hub\n"));
    assert_eq!(
        fixture.json(&["machine", "ls", "mini", "--json"])[0]["label"],
        "mini"
    );
    assert_eq!(
        fixture.json(&["machine", "ls", "--check", "mini", "--json"])[0]["state"],
        "ended_rental"
    );
    let update = fixture.run(&["machine", "update", "mini"]);
    assert!(!update.status.success());
    let error = String::from_utf8_lossy(&update.stderr);
    assert!(error.contains("mini: rental ended"), "{error}");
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
        "- checkpoint: review\n",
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

    // Admission can return before the Run parks. Give-back should read settled
    // state, and this Flow needs no provider or Session startup to get there.
    wait_for_parked_breakpoint(&plan.remote, &home.join("loopflow.db"), &task);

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
            .command(&["machine", "ondemand", "end", "mini"])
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
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains(&format!("scratch path {} is not a file", review.display())),
        "{stderr}"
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
fn linked_workspace_holdings_protect_rental_give_back() {
    use loopflow_execution::rental::{recovery, RentalId, RentalState};
    use loopflow_execution::store::machines;

    let fixture = preview_machines();
    let plan = SharedPlan::cloned(&fixture);
    fs::write(plan.local_path.join("tracked.txt"), "initial\n").unwrap();
    git(&plan.local_path, &["add", "tracked.txt"]);
    git(
        &plan.local_path,
        &["commit", "-m", "Add tracked fixture file"],
    );
    git(&plan.local_path, &["push", "origin", "main"]);
    git(&plan.remote_path, &["pull", "--ff-only", "origin", "main"]);

    let (_task, laptop) = placed_task(&plan, "rent-holdings");
    git(&laptop, &["push", "-u", "origin", "rent-holdings"]);
    git(&plan.remote_path, &["fetch", "origin"]);
    let pod = fixture
        .root
        .path()
        .join("remote/store/workspaces/app/rent-holdings");
    fs::create_dir_all(pod.parent().unwrap()).unwrap();
    git(
        &plan.remote_path,
        &[
            "worktree",
            "add",
            "-b",
            "rent-holdings",
            pod.to_str().unwrap(),
            "origin/rent-holdings",
        ],
    );
    loopflow_execution::git::scratch::exclude(&plan.remote_path).unwrap();
    fs::create_dir_all(pod.join(".lf/scratch")).unwrap();
    fs::write(pod.join(".lf/scratch/plan.md"), "rental scratch notes\n").unwrap();
    assert_eq!(git(&plan.remote_path, &["status", "--porcelain"]), "");
    assert_eq!(git(&pod, &["status", "--porcelain"]), "");

    let mini = machines::local_machine(&plan.remote).unwrap().id;
    let _server = loopflow_test_support::MachineServer::start(
        env!("CARGO_BIN_EXE_lf"),
        &fixture.root.path().join("remote/store"),
    );
    let insert_rental = |deadline: i64| -> RentalId {
        let rental = RentalId::new();
        let conn = plan.local.conn.lock().unwrap();
        conn.execute("DELETE FROM rentals WHERE machine_id=?1", [mini.as_str()])
            .unwrap();
        conn.execute(
            r#"INSERT INTO rentals(id,ondemand,provider,provider_name,provider_id,by_hand,hardware,
               usd_per_hour,cap_usd,deadline,state,created_at,machine_id)
             VALUES(?1,'modal','modal',?1,'sb-fixture',1,
               '{"vcpus":2,"memory_gb":4,"disk_gb":8,"spot":false}',
               '0.24','1.00',?2,'running',1,?3)"#,
            rusqlite::params![rental.as_str(), deadline, mini.as_str()],
        )
        .unwrap();
        rental
    };
    let delete_log = fixture.root.path().join("provider-deletes.log");
    executable(
        &fixture.root.path().join("bin/uv"),
        &format!(
            r#"#!/bin/sh
cat >/dev/null
for op; do :; done
case "$op" in
    get) echo '{{"id":"sb-fixture","gone":false,"route":null}}' ;;
    delete) echo delete >> '{}' && echo null ;;
    *) exit 92 ;;
esac
"#,
            delete_log.display()
        ),
    );
    // Keep the soft deadline in the past so `recovery::check` attempts automatic return.
    let soft_due_deadline = time::OffsetDateTime::now_utc().unix_timestamp() + 60;
    let rental = insert_rental(soft_due_deadline);

    let _env = support::ambient::EnvGuard::clear(&[
        "PATH",
        "LF_HOME",
        "MODAL_TOKEN_ID",
        "MODAL_TOKEN_SECRET",
    ]);
    std::env::set_var(
        "PATH",
        format!(
            "{}:/usr/bin:/bin",
            fixture.root.path().join("bin").display()
        ),
    );
    std::env::set_var("LF_HOME", fixture.root.path().join("local"));
    std::env::set_var("MODAL_TOKEN_ID", "fixture");
    std::env::set_var("MODAL_TOKEN_SECRET", "fixture");

    let explicit_end = |force: bool| {
        let args: &[&str] = if force {
            &["machine", "ondemand", "end", "mini", "--force"]
        } else {
            &["machine", "ondemand", "end", "mini"]
        };
        fixture
            .command(args)
            .env("MODAL_TOKEN_ID", "fixture")
            .env("MODAL_TOKEN_SECRET", "fixture")
            .output()
            .unwrap()
    };
    let assert_refused_both = |needle: &str| {
        let out = explicit_end(false);
        assert!(!out.status.success(), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(needle), "expected {needle:?} in: {stderr}");
        assert!(stderr.contains("--force"), "expected --force in: {stderr}");
        assert_eq!(
            plan.local.rental(&rental).unwrap().state,
            RentalState::Running
        );
        assert!(!delete_log.exists(), "provider delete should not be called");

        recovery::check(|_, _| Ok(())).unwrap();
        assert_eq!(
            plan.local.rental(&rental).unwrap().state,
            RentalState::Running
        );
        assert!(
            !delete_log.exists(),
            "soft-deadline recovery::check must not delete refused rental"
        );
    };

    // 1. Dirty tracked edit in linked checkout.
    fs::write(pod.join("tracked.txt"), "dirty edit\n").unwrap();
    assert_refused_both("uncommitted changes");
    git(&pod, &["checkout", "--", "tracked.txt"]);

    // 2. Untracked file in linked checkout.
    fs::write(pod.join("untracked.txt"), "draft\n").unwrap();
    assert_refused_both("untracked files");
    fs::remove_file(pod.join("untracked.txt")).unwrap();

    // 3. Clean linked checkout with a local-only commit.
    fs::write(pod.join("local.txt"), "unpushed commit\n").unwrap();
    git(&pod, &["add", "local.txt"]);
    git(&pod, &["commit", "-m", "Unpushed work on linked checkout"]);
    assert_eq!(git(&pod, &["status", "--porcelain"]), "");
    assert_refused_both("1 commit(s) not on a remote");
    git(&pod, &["push", "origin", "rent-holdings"]);

    // 4. Incomplete inventory (prunable missing worktree + broken .git checkout).
    let prunable = pod.with_file_name("prunable-wt");
    git(
        &plan.remote_path,
        &[
            "worktree",
            "add",
            "-b",
            "prunable-branch",
            prunable.to_str().unwrap(),
            "origin/main",
        ],
    );
    fs::remove_dir_all(&prunable).unwrap();
    let broken = pod.with_file_name("broken-wt");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join(".git"), "gitdir: /nonexistent/worktree\n").unwrap();
    assert_refused_both("could not verify clean inventory");
    fs::remove_dir_all(&broken).unwrap();
    git(&plan.remote_path, &["worktree", "prune"]);
    git(&plan.remote_path, &["branch", "-D", "prunable-branch"]);

    // 5. Clean linked checkout succeeds on soft-deadline return and exports scratch first.
    recovery::check(|_, _| Ok(())).unwrap();
    assert_eq!(
        plan.local.rental(&rental).unwrap().state,
        RentalState::Ended
    );
    assert_eq!(fs::read_to_string(&delete_log).unwrap().lines().count(), 1);
    assert_eq!(
        fs::read_to_string(laptop.join(".lf/scratch/plan.md")).unwrap(),
        "rental scratch notes\n"
    );

    // 6. Clean linked checkout succeeds on explicit `lf machine ondemand end` and exports scratch.
    fs::remove_file(&delete_log).unwrap();
    let rental_explicit = insert_rental(4_000_000_000);
    fs::write(pod.join(".lf/scratch/plan.md"), "explicit scratch notes\n").unwrap();
    assert_success(&explicit_end(false));
    assert_eq!(
        plan.local.rental(&rental_explicit).unwrap().state,
        RentalState::Ended
    );
    assert_eq!(fs::read_to_string(&delete_log).unwrap().lines().count(), 1);
    assert_eq!(
        fs::read_to_string(laptop.join(".lf/scratch/plan.md")).unwrap(),
        "explicit scratch notes\n"
    );

    // 7. `--force` discards unpushed work and deletes the fake sandbox.
    fs::remove_file(&delete_log).unwrap();
    let rental_force = insert_rental(4_000_000_000);
    fs::write(pod.join("discard.txt"), "discard me\n").unwrap();
    git(&pod, &["add", "discard.txt"]);
    git(&pod, &["commit", "-m", "Discard with --force"]);
    let forced = explicit_end(true);
    assert_success(&forced);
    let forced_stderr = String::from_utf8_lossy(&forced.stderr);
    assert!(
        forced_stderr.contains("Discarded on mini"),
        "{forced_stderr}"
    );
    assert_eq!(
        plan.local.rental(&rental_force).unwrap().state,
        RentalState::Ended
    );
    assert_eq!(fs::read_to_string(&delete_log).unwrap().lines().count(), 1);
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
    let task = SharedPlan::create_task(&store, &checkout, loopflow_model::id::WorkId::new());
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
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET provider='pi',provider_thread=?2,cwd=?3,repo=?3,
            task_id=?4,bound_at=?5,input_published=0,agent_started_at=?6 WHERE id=?1",
            rusqlite::params![
                session.id,
                transcript.to_str().unwrap(),
                checkout.to_str().unwrap(),
                task.as_str(),
                now - 120,
                now - 200
            ],
        )
        .unwrap();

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
    let task_id = SharedPlan::create_task(&local, &local_repo, loopflow_model::id::WorkId::new());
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
    let (server, _socket) = served(&fixture);
    let history = fixture.json(&["session", "show", id, "--history", "--json"]);
    assert_eq!(history["session"]["origin"], origin.as_str());
    assert_eq!(history["turns"].as_array().unwrap().len(), 3);
    assert!(history["events"]
        .to_string()
        .contains("waiting for the count"));
    let summary = fixture.run(&["session", "show", id, "--history"]);
    assert_success(&summary);
    assert!(String::from_utf8_lossy(&summary.stdout).contains("Count the marbles"));
    let text = fixture.run(&["session", "transcript", id]);
    assert_success(&text);
    assert!(String::from_utf8_lossy(&text.stdout).contains("Count the marbles"));
    let search = |options: &[&str]| {
        let mut args = vec!["session", "search", "MARBLES", "--json"];
        args.extend_from_slice(options);
        fixture.json(&args)["hits"].clone()
    };
    for scope in [
        ["--since", "1d"],
        ["--work", task.identifier.as_str()],
        ["--work", task.identifier.as_str()],
        ["--project", project.slug.as_str()],
        ["--work", "owners"],
        ["--work", "owners"],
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
    let unknown = fixture.run(&["session", "search", "MARBLES", "--work", "unrelated"]);
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown Work"));
    assert_eq!(
        search(&["--work", &task.identifier, "--since", "30m"]),
        json!([]),
        "collecting an hour-old input now must not move it into the last half hour"
    );
    let result = fixture.run(&["session", "search", r#""JAR A""#]);
    assert_success(&result);
    assert!(String::from_utf8_lossy(&result.stdout).contains("from mini"));
    let scoped_usage = |scope: &[&str]| {
        let mut args = vec!["usage", "--json"];
        args.extend_from_slice(scope);
        fixture.json(&args)
    };
    // Work scopes count only the input's turns that ran for the Task.
    for (scope, input_usage) in [
        (["--work", task.identifier.as_str()], (11, 2)),
        (["--work", "owners"], (11, 2)),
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
    let scope = ["--work", task.identifier.as_str()];
    let usage = scoped_usage(&scope);
    local.import_records(&origin, &[legacy_input]).unwrap();
    assert_eq!(scoped_usage(&scope), usage);

    // The copied capture and turn contexts explain the step with nothing missing.
    let context = scoped_usage(&["--context", "--work", &task.identifier]);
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
    let shown = fixture.json(&["session", "show", id, "--context", "--json"]);
    assert_eq!(shown, *step);
    // Why the rental could not start it outlives the rental.
    let listed = fixture.run(&["session", "list"]);
    assert_success(&listed);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.contains("from mini\n  could not start: codex has no usable login\n"),
        "{listed}"
    );
    let human = fixture.run(&["usage", "--work", &task.identifier]);
    assert_success(&human);
    assert!(String::from_utf8_lossy(&human.stdout).contains("from mini"));
    let weekly = scoped_usage(&["--weekly", "--work", &task.identifier]);
    let weekly_input: i64 = weekly["weeks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|week| week["total"]["input_tokens"].as_i64().unwrap())
        .sum();
    assert_eq!(weekly_input, 42);
    let usage = || fixture.json(&["usage", id, "--json"]);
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
        .command(&["machine", "ondemand", "end", "mini"])
        .env("MODAL_TOKEN_ID", "fixture")
        .env("MODAL_TOKEN_SECRET", "fixture")
        .output()
        .unwrap();
    assert_success(&ended);
    assert!(String::from_utf8_lossy(&ended.stdout).contains("Returned mini"));
    assert_eq!(local.rental(&rental).unwrap().state, RentalState::Ended);
    assert_eq!(usage()["usage"], before["usage"]);
    let transcript = fixture.json(&["session", "transcript", id, "--json"]);
    assert_eq!(transcript["session_id"], id);
    let content = &transcript["conversation"]["content"];
    assert_eq!(content["kind"], "read");
    assert_eq!(content["turns"].as_array().unwrap().len(), 1);
    let item = &content["turns"][0]["items"][0]["content"];
    assert_eq!(item["body"]["text"], request);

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
    let combined = scoped_usage(&["--work", &task.identifier]);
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
