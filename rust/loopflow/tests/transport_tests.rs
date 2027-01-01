//! Held terminals and Session attachment through the Machine server.
//! Ordinary tests need no provider account or display; ignored native
//! acceptance explicitly opts into them.
#![cfg(unix)]

mod support;
#[path = "support/tailscale.rs"]
mod tailscale;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use loopflow::server::wire::{ServerMessage, ServerOperation};
use loopflow_execution::machine::{client, wire::SessionAttached};
use loopflow_model::id::{LfSessionId, TerminalId, WorkspaceId};
use loopflow_test_support::{MachineServer, TestRepo};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

struct Fixture {
    home: tempfile::TempDir,
    repo: TestRepo,
}

impl Drop for Fixture {
    /// A holder outlives every server, so a test that fails before its agent
    /// ends would leave the holder and that agent running. Stop each holder
    /// this fixture's store recorded; its agents lose their PTY with it.
    fn drop(&mut self) {
        loopflow_test_support::end_recorded_processes(
            self.home.path(),
            Path::new(env!("CARGO_BIN_EXE_lf")),
        );
        let Ok(sql) = rusqlite::Connection::open(self.home.path().join("loopflow.db")) else {
            return;
        };
        let holders: Vec<libc::pid_t> = sql
            .prepare(
                "SELECT DISTINCT attached_pid FROM agent_sessions WHERE attached_pid IS NOT NULL",
            )
            .and_then(|mut query| {
                query
                    .query_map([], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()
            })
            .unwrap_or_default();
        for pid in holders {
            if command_line(pid).1.contains("holder run") {
                // SAFETY: a holder this fixture's servers started and recorded.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self::uninitialized();
        support::seed_store(fixture.home.path());
        fixture
    }

    fn uninitialized() -> Self {
        // An OSC opcode in an ordinary path is not terminal status.
        let home = tempfile::Builder::new()
            .prefix("lf-7501-")
            .tempdir_in("/tmp")
            .unwrap();
        // Stand-in providers never ask Claude's folder-trust question, so lf must
        // not report one and pre-empt the activity these tests arrange.
        std::fs::write(
            home.path().join(".claude.json"),
            json!({"projects": {"/": {"hasTrustDialogAccepted": true}}}).to_string(),
        )
        .unwrap();
        Self {
            home,
            repo: TestRepo::new(),
        }
    }
    fn command(&self, args: &[&str]) -> Command {
        self.command_from(Path::new(env!("CARGO_BIN_EXE_lf")), args)
    }
    /// `command` run from another lf executable, such as a removable copy.
    fn command_from(&self, program: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        for (key, _) in std::env::vars_os() {
            // An inherited host workspace would receive the fixture Session's name.
            if ["LF_", "LOOPFLOW_", "CMUX_", "REX_", "HERDR_", "TMUX"]
                .iter()
                .any(|prefix| key.to_string_lossy().starts_with(prefix))
            {
                command.env_remove(key);
            }
        }
        command
            .args(args)
            .current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env("LF_HOME", self.home.path())
            .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
            .env("TS_SOCKET", self.home.path().join("tailscaled.sock"))
            .env("RUST_LOG", "off")
            .stdin(Stdio::null());
        command
    }
    fn endpoint(&self, id: &str) -> PathBuf {
        let digest = hex::encode(Sha256::digest(
            self.home
                .path()
                .canonicalize()
                .unwrap()
                .as_os_str()
                .as_encoded_bytes(),
        ));
        // SAFETY: geteuid has no preconditions.
        let euid = unsafe { libc::geteuid() };
        PathBuf::from(format!("/tmp/lf-{euid}-{}/{id}.sock", &digest[..16]))
    }
    /// The Machine server under this home, stopped when dropped.
    fn machine_server(&self) -> MachineServer {
        MachineServer::start_with_path(
            env!("CARGO_BIN_EXE_lf"),
            self.home.path(),
            &self.path_with_bin("/usr/bin:/bin"),
        )
    }
    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.home.path().join("loopflow.db")).unwrap()
    }

    /// Install a stand-in first on PATH without invoking a Machine provider.
    fn provider(&self, script: &str) -> String {
        self.named_provider("claude", script)
    }
    fn named_provider(&self, name: &str, script: &str) -> String {
        let bin = self.home.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let provider = bin.join(name);
        std::fs::write(&provider, script).unwrap();
        std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
        self.path_with_bin(&std::env::var("PATH").unwrap_or_default())
    }
    fn path_with_bin(&self, path: &str) -> String {
        format!("{}:{path}", self.home.path().join("bin").display())
    }
    /// Log each launch to `launches` and wait on its terminal.
    fn waiting_provider(&self) -> String {
        self.provider(
            r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
stty -echo < /dev/tty
printf '%s:%s:%s\n' "$$" "$LF_CAPTURE_KEY" "$*" >> "$HOME/launches"
case "$*" in *talking*) while [ ! -e "$HOME/hush" ]; do printf 'tick\r\n'; sleep 0.5; done;; esac
printf 'ready for %s\r\n' "$*"
read -r answer < /dev/tty
"#,
        )
    }
    /// `lf -a claude resume` in a view, whose provider launch (the `count`th
    /// logged) must start a new thread, not resume one. Returns that launch's
    /// line after ending its held terminal.
    fn resume_starts_a_new_thread(&self, path: &str, count: usize) -> String {
        let mut launch = self.command(&["-a", "claude", "resume"]);
        launch.env("PATH", path);
        let view = Terminal::spawn(launch);
        let launched = self.launches(count).pop().unwrap();
        let provider: libc::pid_t = launched.split(':').next().unwrap().parse().unwrap();
        let provider_guard = KillOnDrop(provider);
        assert!(
            launched.contains("--session-id ") && !launched.contains("--resume "),
            "{launched}"
        );
        let held = self.terminal_of(&session_of(&self.sql(), &launched));
        view.stop();
        drop(provider_guard);
        self.held_ends(&held);
        launched
    }
    /// The first `count` lines `waiting_provider` logged, once they exist.
    fn launches(&self, count: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let text =
                std::fs::read_to_string(self.home.path().join("launches")).unwrap_or_default();
            let lines: Vec<String> = text.lines().map(str::to_owned).collect();
            if lines.len() >= count {
                return lines;
            }
            assert!(Instant::now() < deadline, "{count} launches; saw {lines:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    /// The held terminal that hosts `session`.
    fn terminal_of(&self, session: &str) -> String {
        self.sql()
            .query_row(
                "SELECT held_terminal_id FROM agent_sessions WHERE id=?1",
                [session],
                |r| r.get(0),
            )
            .unwrap()
    }
    fn wait_for_placement(&self, session: &str, expected: &str) {
        let sql = self.sql();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let placement: Option<String> = sql
                .query_row(
                    "SELECT attached_terminal_id FROM agent_sessions WHERE id=?1",
                    [session],
                    |row| row.get(0),
                )
                .unwrap();
            if placement.as_deref() == Some(expected) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "expected placement {expected}, saw {placement:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    /// Name `terminal` at the server's entrance, as every view does: the
    /// connection and the entrance's answer, from a server of this build.
    fn held_entrance(&self, terminal: &str) -> (UnixStream, Value) {
        let mut socket = UnixStream::connect(self.endpoint("held")).unwrap();
        socket
            .write_all(
                format!(
                    "{}\n",
                    json!({ "terminal": terminal, "revision": HELD_REVISION })
                )
                .as_bytes(),
            )
            .unwrap();
        let mut answer = Vec::new();
        let mut byte = [0];
        while socket.read(&mut byte).unwrap() == 1 && byte[0] != b'\n' {
            answer.push(byte[0]);
        }
        let answer: Value = serde_json::from_slice(&answer).unwrap();
        assert_eq!(answer["revision"], HELD_REVISION, "{answer}");
        (socket, answer["answer"].clone())
    }

    fn desktop_relay(&self, args: &[&str], path: &str) -> (Terminal, ConnectionStatus) {
        let status = ConnectionStatus::new(self.home.path().join("connection.sock"));
        let mut command = self.command(args);
        command
            .env("PATH", path)
            .env("LF_SERVER", "1")
            .env("LF_SERVER_STATUS", &status.path);
        (Terminal::spawn(command), status)
    }

    fn desktop_session(
        &self,
        verb: &str,
        held: &str,
        session: &str,
        path: &str,
    ) -> (Terminal, ConnectionStatus) {
        let (relay, status) = self.desktop_relay(
            &["session", verb, "--terminal", held, "--session", session],
            path,
        );
        let connected = status.wait_for("connected", 1);
        assert_eq!(connected.get("close"), Some(&Value::Null));
        (relay, status)
    }

    /// A 24x80 view of a held terminal, through the server's entrance.
    #[track_caller]
    fn held_viewer(&self, terminal: &str) -> Viewer {
        self.held_attach(terminal, json!({"kind":"attach","rows":24,"cols":80}))
    }
    /// Run fixture code in a held Task shell.
    fn start_held(&self, argv: &[&str]) -> String {
        const TASK: &str = "task_5e55105e000040008000000000000077";
        if !self
            .sql()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)",
                [TASK],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        {
            self.shell_task(TASK);
        }
        let script = format!("exec {}", shlex::try_join(argv.iter().copied()).unwrap());
        self.shell(TASK, &uuid::Uuid::new_v4().to_string()).start(
            Some(json!({"script": script, "files": {}}).to_string()),
            &[],
        )
    }

    /// A view of a held terminal attached with `request`.
    #[track_caller]
    fn held_attach(&self, terminal: &str, request: Value) -> Viewer {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let (socket, answer) = self.held_entrance(terminal);
            if answer == "hosted" {
                return Viewer::new(socket).attach(request);
            }
            assert_eq!(answer, "waiting", "{terminal} is not hosted");
            assert!(Instant::now() < deadline, "{terminal} is still recovering");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    /// Whether a holder still runs `terminal`, as recorded.
    fn held_running(&self, terminal: &str) -> bool {
        self.sql()
            .query_row(
                "SELECT ended_at IS NULL FROM held_terminals WHERE id=?1",
                [terminal],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[track_caller]
    fn wait_recorded_hold(&self, terminal: &str, hold: &str) {
        let sql = self.sql();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !sql
            .query_row(
                "SELECT viewer_hold IS ?2 FROM held_terminals WHERE id=?1",
                [terminal, hold],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        {
            assert!(
                Instant::now() < deadline,
                "{terminal} never recorded {hold}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait until some view is attached to a held terminal.
    fn wait_held_viewed(&self, terminal: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (mut socket, answer) = self.held_entrance(terminal);
            assert_eq!(answer, "hosted", "{terminal} is not hosted");
            socket
                .write_all(&frame(
                    REQUEST,
                    json!({"id":1,"kind":"controlled"}).to_string().as_bytes(),
                ))
                .unwrap();
            let (tag, payload) = read_frame(&mut socket).unwrap();
            assert_eq!(tag, REPLY);
            if serde_json::from_slice::<Value>(&payload).unwrap()["viewed"] == true {
                return;
            }
            assert!(Instant::now() < deadline, "{terminal} was never viewed");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    /// A held terminal the server still hosts, unended.
    fn assert_held_hosted(&self, terminal: &str) {
        let (_, answer) = self.held_entrance(terminal);
        assert_eq!(answer, "hosted", "{terminal} is not hosted");
        let ended: bool = self
            .sql()
            .query_row(
                "SELECT ended_at IS NOT NULL FROM held_terminals WHERE id=?1",
                [terminal],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!ended, "{terminal} ended");
    }
    /// Wait until a held terminal's exit is recorded.
    fn held_ends(&self, terminal: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self
            .sql()
            .query_row(
                "SELECT ended_at IS NOT NULL FROM held_terminals WHERE id=?1",
                [terminal],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        {
            assert!(Instant::now() < deadline, "{terminal} never ended");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn wait_file(&self, name: &str) -> String {
        self.wait_file_containing(name, "")
    }

    fn wait_file_containing(&self, name: &str, expected: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(text) = std::fs::read_to_string(self.home.path().join(name)) {
                if !text.is_empty() && text.contains(expected) {
                    return text;
                }
            }
            assert!(
                Instant::now() < deadline,
                "missing {expected:?} in {name}: {:?}; logs: {:?}",
                std::fs::read_to_string(self.home.path().join(name)),
                std::fs::read_to_string(self.home.path().join("logs/lf.log"))
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
const HELD_REVISION: u32 = loopflow_execution::transport::registry::REVISION;
const REPLY: u8 = 0x01;
const SNAPSHOT: u8 = 0x02;
const OUT: u8 = 0x03;
const ERR: u8 = 0x04;
/// A held terminal's PTY byte position, sent beside its output.
const POSITION: u8 = 0x05;
/// lf's own events and reports to a held terminal's viewer.
const ASIDE: u8 = 0x06;
const CLOSE: u8 = 0x07;
const REQUEST: u8 = 0x11;
const INPUT: u8 = 0x12;

fn frame(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![tag];
    bytes.extend((payload.len() as u32).to_be_bytes());
    bytes.extend(payload);
    bytes
}

/// The next frame from `reader`, or `None` at EOF.
#[track_caller]
fn read_frame(reader: &mut impl Read) -> Option<(u8, Vec<u8>)> {
    let mut header = [0; 5];
    if reader.read(&mut header[..1]).unwrap() == 0 {
        return None;
    }
    reader.read_exact(&mut header[1..]).unwrap();
    let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload).unwrap();
    Some((header[0], payload))
}

/// What a viewer receives: replies to its requests, stream bytes, and the
/// events riding in stream 1 under its nonce.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Reply(Value),
    Close(Value),
    Snapshot(Vec<u8>),
    Out(Vec<u8>),
    Err(Vec<u8>),
    Event(Value),
}

struct Viewer {
    socket: UnixStream,
    id: String,
    nonce: String,
    ids: u64,
    position: u64,
}
impl Viewer {
    fn new(socket: UnixStream) -> Self {
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        Self {
            socket,
            id: String::new(),
            nonce: String::new(),
            ids: 0,
            position: 0,
        }
    }

    #[track_caller]
    fn attach(mut self, request: Value) -> Self {
        self.position = request["from"].as_u64().unwrap_or(0);
        self.request(request);
        let attached = self.until_reply();
        assert_eq!(attached["kind"], "attached", "{attached}");
        self.accept(&attached);
        self
    }

    fn request(&mut self, mut value: Value) -> u64 {
        self.ids += 1;
        value["id"] = json!(self.ids);
        self.socket
            .write_all(&frame(REQUEST, value.to_string().as_bytes()))
            .unwrap();
        self.ids
    }
    fn accept(&mut self, attached: &Value) {
        self.id = attached["viewer"].as_str().unwrap().to_owned();
        self.nonce = attached["nonce"].as_str().unwrap().to_owned();
    }
    /// The next item, or `None` once the server closes this connection.
    #[track_caller]
    fn next(&mut self) -> Option<Item> {
        let (mut tag, mut payload) = read_frame(&mut self.socket)?;
        while tag == POSITION {
            self.position = u64::from_be_bytes(payload.try_into().unwrap());
            (tag, payload) = read_frame(&mut self.socket)?;
        }
        if tag == OUT {
            self.position += payload.len() as u64;
        }
        Some(match tag {
            REPLY => Item::Reply(serde_json::from_slice(&payload).unwrap()),
            CLOSE => Item::Close(serde_json::from_slice(&payload).unwrap()),
            SNAPSHOT => Item::Snapshot(payload),
            ERR => Item::Err(payload),
            OUT | ASIDE => {
                let prefix = format!("\x1b_lf1;{};", self.nonce).into_bytes();
                match payload.strip_prefix(prefix.as_slice()) {
                    Some(body) if body.ends_with(b"\x1b\\") => {
                        Item::Event(serde_json::from_slice(&body[..body.len() - 2]).unwrap())
                    }
                    _ => Item::Out(payload),
                }
            }
            other => panic!("unexpected frame tag {other:#x}"),
        })
    }
    #[track_caller]
    fn until_reply(&mut self) -> Value {
        loop {
            if let Item::Reply(reply) = self.next().expect("server closed before replying") {
                return reply;
            }
        }
    }
    #[track_caller]
    fn until_close(&mut self) -> Value {
        loop {
            if let Item::Close(close) = self.next().expect("terminal closed without a reason") {
                assert_eq!(self.next(), None, "close must be the final frame");
                return close;
            }
        }
    }
    /// Everything up to and including the first event of `kind`.
    #[track_caller]
    fn until_event(&mut self, kind: &str) -> Vec<Item> {
        until(
            self,
            |items| matches!(items.last(), Some(Item::Event(event)) if event["type"] == kind),
        )
    }
    fn input(&mut self, text: &str) {
        self.socket
            .write_all(&frame(INPUT, text.as_bytes()))
            .unwrap();
    }
    #[track_caller]
    fn finish(&mut self) {
        let items = self.until_event("child_exited");
        let Some(Item::Event(exit)) = items.last() else {
            unreachable!()
        };
        assert_eq!(exit["code"], 0, "{items:?}");
    }
}

/// Stream 1 bytes among `items`, concatenated.
fn out(items: &[Item]) -> Vec<u8> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Out(bytes) | Item::Snapshot(bytes) => Some(bytes.as_slice()),
            _ => None,
        })
        .flatten()
        .copied()
        .collect()
}

fn events<'a>(items: &'a [Item], kind: &str) -> Vec<&'a Value> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Event(event) if event["type"] == kind => Some(event),
            _ => None,
        })
        .collect()
}

/// A Rex server of its own, under a short path: Unix socket paths are limited.
fn isolated_rex() -> (tempfile::TempDir, PathBuf, support::rex::IsolatedRex) {
    let root = tempfile::Builder::new()
        .prefix("rex498-")
        .tempdir_in("/tmp")
        .unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let rex =
        support::rex::IsolatedRex::start(root.path(), &bin, Path::new(env!("CARGO_BIN_EXE_lf")));
    (root, bin, rex)
}

/// A Task with no conversation yet: opening it starts one provider, in the Task's
/// linked worktree rather than the repository, ready for what a person types.
#[test]
#[ignore = "requires the installed Rex CLI; creates and destroys an isolated local server"]
fn rex_open_starts_a_fresh_conversation_in_the_task_worktree() {
    let fixture = Fixture::new();
    let (_root, bin, rex) = isolated_rex();
    let registered = support::register_task_without_pr(
        fixture.home.path(),
        fixture.repo.path(),
        "main",
        &fixture.repo.head_sha(),
    );
    let worktree = fixture.repo.create_named_worktree("fresh-task");
    support::register_sibling_task(&registered, "INF-124", "fresh-task", &worktree);
    fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
stty -echo < /dev/tty
pwd -P >> "$HOME/launches"
printf 'fresh-ready\r\n'
read -r answer < /dev/tty
printf '%s' "$answer" > "$HOME/answer"
"#,
    );
    let _server = fixture.machine_server();
    let agent = fixture
        .command(&["set", "--global", "default_agent", "claude"])
        .output()
        .unwrap();
    assert!(agent.status.success(), "{agent:?}");
    let opened = fixture
        .command(&[
            "open",
            "--task",
            "INF-124",
            "--host",
            "rex",
            "--server",
            &rex.endpoint,
            "--tab",
            "--json",
        ])
        .env("PATH", "/usr/bin:/bin")
        .env("REX_BIN_DIR", &bin)
        .output()
        .unwrap();
    assert!(opened.status.success(), "{opened:?}");
    let report: Value = serde_json::from_slice(&opened.stdout).unwrap();
    let container = report["receipts"][0]["container"].as_str().unwrap();
    let blocks = rex.call("session.list_blocks", json!({"session_id":container}));
    let block = blocks["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|block| block["label"] == "Conversation")
        .unwrap_or_else(|| panic!("no Conversation pane: {blocks}"))["block_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !rex.screen(container, &block).contains("fresh-ready") {
        assert!(
            Instant::now() < deadline,
            "provider never drew: {}\n{:?}",
            rex.screen(container, &block),
            std::fs::read_to_string(fixture.home.path().join("logs/lf.log"))
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let checkout = worktree.canonicalize().unwrap();
    assert_eq!(fixture.launches(1), [checkout.to_str().unwrap()]);
    assert!(rex
        .pwd(container, &block)
        .is_some_and(|url| url.ends_with(&format!("{}/", worktree.display()))));
    rex.write(container, &block, "typed-here\n");
    assert_eq!(fixture.wait_file("answer"), "typed-here");
}

/// The Session a `waiting_provider` launch line belongs to.
fn session_of(sql: &rusqlite::Connection, line: &str) -> String {
    sql.query_row(
        "SELECT session_id FROM session_inputs WHERE receipt_key=?1",
        [line.split(':').nth(1).unwrap()],
        |r| r.get(0),
    )
    .unwrap()
}

fn wait_for_viewer(mut child: Child, timeout: Duration) -> Output {
    let deadline = Instant::now() + timeout;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!("viewer did not exit within {timeout:?}: {output:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn first_native_launch_keeps_only_valid_desktop_terminal_placement() {
    for valid in [true, false] {
        let fixture = Fixture::new();
        let path = fixture.waiting_provider();
        // A bare launch runs directly, from a Desktop pane too.
        let mut command = fixture.command(&["-i", "-a", "claude", ":", "terminal placement"]);
        command
            .env("PATH", path)
            .env("LF_SERVER", "1")
            .env("LF_DESKTOP", "com.loopflow.mac.dev");
        // The stand-in waits on /dev/tty while we read the active attachment.
        take_controlling_terminal(&mut command);
        let mut terminal = Terminal::spawn_with_placement(command, Some(valid));
        let launch = fixture.launches(1).pop().unwrap();
        let session = session_of(&fixture.sql(), &launch);
        // The launching lf's placement, recorded on the attachment it holds.
        let placement: Option<String> = fixture
            .sql()
            .query_row(
                "SELECT attached_terminal_id FROM agent_sessions WHERE id=?1",
                [&session],
                |row| row.get(0),
            )
            .unwrap();
        terminal.assert_viewing("bare Desktop conversation");
        terminal.stop();
        assert_eq!(
            placement.as_deref(),
            valid.then_some(r#"desktop:{"bundle":"com.loopflow.mac.dev","pane":"desktop-shell"}"#)
        );
    }
}

/// Bare `lf` behaves as its provider would started from the shell: the
/// provider leads the terminal's foreground group, no held terminal sits between, and
/// closing the terminal ends it.
#[test]
fn bare_lf_runs_its_provider_in_the_foreground_and_ends_with_its_terminal() {
    let fixture = Fixture::new();
    let path = fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
printf '%s %s\n' "$$" "$(ps -o tpgid= -p $$ | tr -d ' ')" > "$HOME/foreground.tmp"
mv "$HOME/foreground.tmp" "$HOME/foreground"
read -r answer < /dev/tty
"#,
    );
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: valid output pointers; null selects default PTY settings.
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
    // SAFETY: openpty returned two independently owned descriptors.
    let master = unsafe { std::fs::File::from_raw_fd(master) };
    // SAFETY: slave is the other fresh independently owned descriptor from openpty.
    let slave = unsafe { std::fs::File::from_raw_fd(slave) };
    // SAFETY: flags on a descriptor this test owns. A terminal emulator's
    // master is never inherited by the programs it runs.
    unsafe {
        libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK);
        libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
    }
    let mut command = fixture.command(&["-i", "-a", "claude"]);
    command
        .env("PATH", path)
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    take_controlling_terminal(&mut command);
    let mut lf = command.spawn().unwrap();
    drop(command);
    // The reader holds the only master descriptor; closing the terminal is
    // that thread dropping it.
    let screen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let written = screen.clone();
    let (close, closing) = std::sync::mpsc::channel::<()>();
    let reader = std::thread::spawn(move || {
        let mut master = master;
        let mut buffer = [0; 4096];
        while closing.try_recv().is_err() {
            match master.read(&mut buffer) {
                Ok(read @ 1..) => written.lock().unwrap().extend_from_slice(&buffer[..read]),
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let recorded = loop {
        if let Ok(recorded) = std::fs::read_to_string(fixture.home.path().join("foreground")) {
            break recorded;
        }
        assert!(
            Instant::now() < deadline && lf.try_wait().unwrap().is_none(),
            "the provider did not start:\n{}",
            String::from_utf8_lossy(&screen.lock().unwrap())
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let (provider, foreground) = recorded.trim().split_once(' ').unwrap();
    assert_eq!(
        provider, foreground,
        "the provider leads the foreground group"
    );
    close.send(()).unwrap();
    reader.join().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while lf.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "lf outlived its terminal");
        std::thread::sleep(Duration::from_millis(20));
    }
    let provider: libc::pid_t = provider.parse().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    // SAFETY: signal 0 only checks whether the stand-in still exists.
    while unsafe { libc::kill(provider, 0) } == 0 {
        assert!(
            Instant::now() < deadline,
            "the provider outlived its terminal"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn held_session_placement_follows_the_new_viewer() {
    let fixture = Fixture::new();
    let _service = ServerProof::start(&fixture, false);
    let path = fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
printf '%s:%s:%s\n' "$$" "$LF_CAPTURE_KEY" "$*" >> "$HOME/launches"
printf 'host=%s pane=%s program=%s\r\n' "${TMUX-unset}" "${TMUX_PANE-unset}" "$TERM_PROGRAM"
read -r answer < /dev/tty
"#,
    );
    let mut command = fixture.command(&["-a", "claude", "resume"]);
    command
        .env("PATH", &path)
        .env("TMUX", "/tmp/lf-fixture-tmux,1,0")
        .env("TMUX_PANE", "%1")
        .env("TERM_PROGRAM", "tmux");
    let mut first = Terminal::spawn(command);
    let launch = fixture.launches(1).pop().unwrap();
    let provider: libc::pid_t = launch.split(':').next().unwrap().parse().unwrap();
    let provider_guard = KillOnDrop(provider);
    let session = session_of(&fixture.sql(), &launch);
    let held = fixture.terminal_of(&session);
    first.wait_text("host=unset pane=unset program=ghostty");
    fixture.wait_for_placement(
        &session,
        r#"tmux:{"socket":"/tmp/lf-fixture-tmux","pane":"%1"}"#,
    );
    first.stop();

    let mut command = fixture.command(&["resume", &session]);
    command
        .env("PATH", path)
        .env("CMUX_SOCKET_PATH", "/tmp/lf-fixture-cmux")
        .env("CMUX_WORKSPACE_ID", "ws:2");
    let second = Terminal::spawn(command);
    fixture.wait_for_placement(
        &session,
        r#"cmux:{"socket":"/tmp/lf-fixture-cmux","workspace":"ws:2"}"#,
    );
    assert_eq!(fixture.terminal_of(&session), held);
    assert!(alive(provider));
    second.stop();
    drop(provider_guard);
    fixture.held_ends(&held);
}

#[test]
fn local_tmux_and_remote_cmux_follow_held_titles() {
    held_titles(View::Local, View::Stream);
}

#[test]
fn remote_tmux_and_local_cmux_follow_held_titles() {
    held_titles(View::Stream, View::Local);
}

#[test]
fn routed_titles_follow_renames_and_keep_the_return_command() {
    use loopflow_execution::transport::{relay_socket, ReturnCommand, TicketView};
    // Run the ticket viewer in a child with its own PTY and host environment.
    if let Ok(session) = std::env::var("LOOPFLOW_TEST_TICKET_SESSION") {
        let path = PathBuf::from(std::env::var_os("LOOPFLOW_TEST_TICKET_SOCKET").unwrap());
        let returns = ReturnCommand::for_session(&session, "lf open --task SHELL-1".into());
        let ticket = client::Connection::open_at(&path)
            .unwrap()
            .session_ticket(&session.into(), None, None, None)
            .unwrap();
        let socket = client::redeem_terminal(&path, ticket).unwrap();
        relay_socket(socket, TicketView::Session(&returns), || Ok(None)).unwrap();
        return;
    }
    held_titles(View::Ticket, View::Ticket);
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Local,
    Stream,
    Ticket,
}

fn held_titles(window: View, tab: View) {
    let fixture = Fixture::new();
    let service = ServerProof::start(&fixture, false);
    let task = "task_5e55105e000040008000000000000008";
    fixture.shell_task(task);
    let path = fixture.waiting_provider();
    fixture.named_provider("tmux", "#!/bin/sh\necho \"$*\" >> \"$HOST_LOG_DIR/tmux\"\n");
    fixture.named_provider(
        "cmux",
        r#"#!/bin/sh
case "$1" in
    workspace) printf '{"workspaces":[{"id":"ws:2","title":"%s"}]}\n' "$(cat "$HOST_LOG_DIR/shown")";;
    rename-workspace) echo "$5" > "$HOST_LOG_DIR/shown";;
esac
echo "$*" >> "$HOST_LOG_DIR/cmux"
"#,
    );
    let shown = fixture.home.path().join("shown");
    std::fs::write(&shown, "SHELL-1").unwrap();
    let session = service.prepare_held_session(Some(task));
    let held = service.start_held_session(&session);
    let session = session.as_str();
    let viewer = |view| {
        let mut command = match view {
            View::Local => fixture.command(&["resume", session]),
            View::Ticket => {
                let mut command = fixture.command_from(
                    &std::env::current_exe().unwrap(),
                    &[
                        "--exact",
                        "routed_titles_follow_renames_and_keep_the_return_command",
                        "--nocapture",
                    ],
                );
                command
                    .env("LOOPFLOW_TEST_TICKET_SESSION", session)
                    .env("LOOPFLOW_TEST_TICKET_SOCKET", fixture.endpoint("machine"));
                command
            }
            // Stand in for SSH with the destination’s raw stream.
            View::Stream => fixture.command(&[
                "session",
                "resume",
                "--",
                "/usr/bin/env",
                "LF_VIEWER_STREAM=1",
                env!("CARGO_BIN_EXE_lf"),
                "session",
                "resume",
                "--terminal",
                &held,
            ]),
        };
        command
            .env("PATH", &path)
            .env("HOST_LOG_DIR", fixture.home.path());
        command
    };
    let rename = |name| {
        let result = fixture
            .command(&["session", "rename", session, name])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    };
    let mut command = viewer(window);
    command
        .env("TMUX", "/tmp/lf-fixture-tmux,1,0")
        .env("TMUX_PANE", "%1")
        .env("TERM_PROGRAM", "tmux");
    let mut first = Terminal::spawn_with_placement(command, Some(false));
    first.wait_text("ready for");
    fixture.wait_file_containing("tmux", "rename-window");
    let tmux = r#"tmux:{"socket":"/tmp/lf-fixture-tmux","pane":"%1"}"#;
    if window == View::Local {
        fixture.wait_for_placement(session, tmux);
        first.assert_no_store();
    }
    rename("Fresh title");
    fixture.wait_file_containing("tmux", "rename-window -t %1 -- SHELL-1 Fresh title");
    if window == View::Local {
        first.assert_no_store();
    }
    first.keyboard.as_mut().unwrap().write_all(&[0x1d]).unwrap();
    let returns = if window == View::Ticket {
        "lf open --task SHELL-1".to_owned()
    } else {
        format!("lf resume {session}")
    };
    first.wait_text(&format!(
        "Detached from “Fresh title”; it keeps running. Return with: {returns}"
    ));
    assert!(first.wait_exit().success());
    fixture.wait_file_containing("tmux", "set-option -wu -t %1 automatic-rename");

    let mut command = viewer(tab);
    command
        .env("CMUX_SOCKET_PATH", "/tmp/lf-fixture-cmux")
        .env("CMUX_WORKSPACE_ID", "ws:2")
        .env("CMUX_SURFACE_ID", "tab");
    let mut second = Terminal::spawn_with_placement(command, Some(false));
    fixture.wait_file_containing(
        "cmux",
        "rename-tab --workspace ws:2 --surface tab -- SHELL-1 Fresh title",
    );
    if tab == View::Local {
        second.assert_no_store();
    }
    let update = |title| {
        fixture
            .sql()
            .execute("UPDATE tasks SET issue_title=?1 WHERE id=?2", [title, task])
            .unwrap();
    };
    update("New task");
    fixture.wait_file_containing(
        "cmux",
        "rename-workspace --workspace ws:2 -- New task · SHELL-1",
    );
    std::fs::write(&shown, "Hand edited").unwrap();
    update("Another task");
    rename("Final title");
    fixture.wait_file_containing(
        "cmux",
        "rename-tab --workspace ws:2 --surface tab -- SHELL-1 Final title",
    );
    if tab != View::Ticket {
        fixture.wait_for_placement(
            session,
            if window == View::Local {
                tmux
            } else {
                r#"cmux:{"socket":"/tmp/lf-fixture-cmux","workspace":"ws:2"}"#
            },
        );
    }
    if tab == View::Local {
        second.assert_no_store();
    }
    second
        .keyboard
        .as_mut()
        .unwrap()
        .write_all(b"finish\r")
        .unwrap();
    second.wait_text(&format!("Left “Final title”. Continue with: {returns}"));
    assert!(second.wait_exit().success());
    assert_eq!(std::fs::read_to_string(shown).unwrap(), "Hand edited");
    fixture.held_ends(&held);
}

impl Terminal {
    fn assert_no_store(&self) {
        let pid = self.child.id();
        #[cfg(target_os = "linux")]
        let files = std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap()
            .filter_map(|fd| std::fs::read_link(fd.unwrap().path()).ok())
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        #[cfg(not(target_os = "linux"))]
        let files = {
            let result = Command::new("lsof")
                .args(["-nP", "-Fn", "-p", &pid.to_string()])
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            String::from_utf8(result.stdout).unwrap()
        };
        assert!(
            !files.is_empty() && !files.contains("loopflow.db"),
            "{files}"
        );
    }
}

/// Unviewed and quiet, a held terminal runs until its agent exits or Task
/// cleanup ends it. The lf process that takes up its handoff names it, since
/// a terminal is no process.
#[test]
fn a_held_conversation_outlives_its_view() {
    let fixture = Fixture::new();
    let _service = ServerProof::start(&fixture, false);
    let path = fixture.waiting_provider();
    let mut command = fixture.command(&["-a", "claude", "resume"]);
    command.env("PATH", path);
    let view = Terminal::spawn_with_placement(command, Some(true));
    let launch = fixture.launches(1).pop().unwrap();
    let provider: libc::pid_t = launch.split(':').next().unwrap().parse().unwrap();
    let provider_guard = KillOnDrop(provider);
    let session = session_of(&fixture.sql(), &launch);
    let held = fixture.terminal_of(&session);
    view.stop();
    std::thread::sleep(Duration::from_secs(5));
    let ended: bool = fixture
        .sql()
        .query_row(
            "SELECT ended_at IS NOT NULL FROM held_terminals WHERE id=?1",
            [&held],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!ended, "an unviewed held conversation ended for being idle");
    assert!(alive(provider), "the held agent ended for being idle");
    drop(provider_guard);
    fixture.held_ends(&held);
}

/// Two `lf resume`s of the same Session share one start and one terminal.
#[test]
fn simultaneous_resumes_share_one_provider_and_leave_no_view_behind() {
    let fixture = Fixture::new();
    let _service = ServerProof::start(&fixture, false);
    let path = fixture.waiting_provider();
    let prepared = fixture
        .command(&["-a", "claude", "resume", "--prepare", "--json"])
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(
        prepared.status.success(),
        "{}",
        String::from_utf8_lossy(&prepared.stderr)
    );
    let prepared: Value = serde_json::from_slice(&prepared.stdout).unwrap();
    let session = prepared["id"].as_str().unwrap().to_owned();
    // Hold the Session's launch lock so both openers decide only after it
    // is released, before either delegated launch has started its provider.
    let locks = fixture.home.path().join("human-sessions");
    std::fs::create_dir_all(&locks).unwrap();
    let name = hex::encode(&Sha256::digest(session.as_bytes())[..16]);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(locks.join(format!(".{name}.launch.lock")))
        .unwrap();
    // SAFETY: flock on a descriptor this test owns.
    assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
    let open = || {
        let mut command = fixture.command(&["resume", &session]);
        command.env("PATH", &path);
        Terminal::spawn_with_placement(command, Some(true))
    };
    let mut first = open();
    let mut second = open();
    std::thread::sleep(Duration::from_secs(2));
    drop(lock);
    first.wait_text("ready for");
    second.wait_text("ready for");
    let launches = fixture.launches(1);
    let provider: libc::pid_t = launches[0].split(':').next().unwrap().parse().unwrap();
    let provider_guard = KillOnDrop(provider);
    first.assert_viewing("the first view");
    second.assert_viewing("the second view");
    assert_eq!(fixture.launches(1).len(), 1, "{launches:?}");
    first.stop();
    second.stop();
    let held = fixture.terminal_of(&session);
    let running = || -> Vec<String> {
        let sql = fixture.sql();
        let mut query = sql
            .prepare("SELECT id FROM held_terminals WHERE ended_at IS NULL")
            .unwrap();
        query
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while running() != [held.clone()] {
        assert!(
            Instant::now() < deadline,
            "held terminals still running beside {held}: {:?}",
            running()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(provider_guard);
    fixture.held_ends(&held);
}

/// A `claude` stand-in that logs its PID and parent, then waits on its terminal.
fn parented_provider(fixture: &Fixture) -> String {
    fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
stty -echo < /dev/tty
printf '%s:%s:%s\n' "$$" "$PPID" "$LF_CAPTURE_KEY" >> "$HOME/launches"
read -r answer < /dev/tty
"#,
    )
}

#[test]
fn piped_resume_json_runs_here_and_returns_once() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let path = parented_provider(&fixture);
    let provider = fixture.home.path().join("bin/claude");
    let script = std::fs::read_to_string(&provider)
        .unwrap()
        .replace("stty -echo < /dev/tty\n", "")
        .replace(" < /dev/tty", "");
    std::fs::write(provider, script).unwrap();
    let prepared = fixture
        .command(&["-a", "claude", "resume", "--prepare", "--json"])
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(prepared.status.success(), "{prepared:?}");
    let record: Value = serde_json::from_slice(&prepared.stdout).unwrap();
    let session = record["id"].as_str().unwrap();
    let mut viewer = fixture
        .command(&["-a", "claude", "resume", session, "--json"])
        .env("PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let launch = fixture.launches(1).pop().unwrap();
    // The held `resume` that opened the Session becomes the provider: no
    // `lf -i` or launcher sits between it and the holder.
    let parent = launch.split(':').nth(1).unwrap();
    let parent = std::process::Command::new("/bin/ps")
        .args(["-o", "command=", "-p", parent])
        .output()
        .unwrap();
    let parent = String::from_utf8_lossy(&parent.stdout);
    assert!(parent.contains("holder run"), "{parent}");
    viewer.stdin.take().unwrap().write_all(b"done\n").unwrap();
    let result = wait_for_viewer(viewer, Duration::from_secs(30));
    assert!(result.status.success(), "{result:?}");
    let returned: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(returned["id"], session);
    assert_eq!(fixture.launches(1).len(), 1);
}

fn prepared_thread_json(command: &str, fork: bool, source_provider: &str) {
    let fixture = Fixture::new();
    let bin = fixture.home.path().join("bin");
    // The only executable provider is this stand-in; no native turn is sent.
    fixture.provider(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.302'; exit; fi\nprintf '%s\\n' \"$LF_CAPTURE_KEY\" >> \"$HOME/launches\"\n",
    );
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let _server = fixture.machine_server();
    let prepared = fixture
        .command(&["-a", source_provider, "resume", "--prepare", "--json"])
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(prepared.status.success(), "{prepared:?}");
    let source: Value = serde_json::from_slice(&prepared.stdout).unwrap();
    let source_id = source["id"].as_str().unwrap();
    let sql = fixture.sql();
    let input = format!("run_{}", uuid::Uuid::new_v4().simple());
    let native = uuid::Uuid::new_v4().to_string();
    // The input resumes the native conversation its captured row names.
    sql.execute(
        "INSERT INTO session_inputs(session_id,provider_thread,receipt_key,observed_at,payload)
         VALUES(?1,?3,?2,1,json_object('artifact_key',?2))",
        [source_id, &input, &native],
    )
    .unwrap();
    sql.execute(
        "UPDATE agent_sessions SET current_capture=?2,input_published=1 WHERE id=?1",
        rusqlite::params![source_id, sql.last_insert_rowid()],
    )
    .unwrap();
    sql.execute(
        "UPDATE agent_sessions SET provider_thread=?2 WHERE id=?1",
        [source_id, &native],
    )
    .unwrap();
    let transcript = if source_provider == "codex" {
        fixture.home.path().join(format!(
            ".codex/sessions/2026/11/02/rollout-2026-11-02T00-00-00-{native}.jsonl"
        ))
    } else {
        fixture
            .home
            .path()
            .join(format!(".claude/projects/fixture/{native}.jsonl"))
    };
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    let request = "Keep the original request";
    let turn = if source_provider == "codex" {
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":request}]}})
    } else {
        json!({"type":"user","userType":"external","message":{"content":request}})
    };
    std::fs::write(transcript, turn.to_string()).unwrap();
    let mut args = vec!["-a", "claude", "session", command, source_id, "--json"];
    if fork {
        args.push("--fork");
    }
    let viewer = fixture
        .command(&args)
        .env("PATH", &path)
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let result = wait_for_viewer(viewer, Duration::from_secs(30));
    assert!(result.status.success(), "{result:?}");
    // Exactly one JSON record, for the resulting conversation.
    let returned: Value =
        serde_json::from_slice(&result.stdout).unwrap_or_else(|e| panic!("{e}: {result:?}"));
    let id = returned["id"].as_str().unwrap();
    assert_eq!(id != source_id, fork);
    assert_eq!(returned["provider"], "claude");
    let (next_input, request): (String, String) = sql
        .query_row(
            "SELECT c.receipt_key,s.request FROM agent_sessions s JOIN session_inputs c ON c.seq=s.current_capture WHERE s.id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_ne!(next_input, input);
    assert!(request.contains("Keep the original request"));
    assert_eq!(fixture.launches(1), vec![next_input]);
    let sessions: i64 = sql
        .query_row("SELECT count(*) FROM agent_sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sessions, if fork { 2 } else { 1 });
    let captures: i64 = sql
        .query_row("SELECT count(*) FROM session_inputs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(captures, 2, "thread preparation was replayed");
    if fork {
        let retained: String = sql
            .query_row(
                "SELECT c.receipt_key FROM agent_sessions s JOIN session_inputs c ON c.seq=s.current_capture WHERE s.id=?1",
                [source_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(retained, input);
    }
}

#[test]
fn resume_fork_json_launches_once_and_returns_the_new_session() {
    prepared_thread_json("resume", true, "claude");
}

#[test]
fn session_new_json_launches_once_and_keeps_the_session() {
    prepared_thread_json("restart", false, "claude");
}

#[test]
fn provider_changing_resume_json_launches_once_and_keeps_the_session() {
    prepared_thread_json("resume", false, "codex");
}

/// Give the child its own session with the PTY on stdin as its terminal.
fn take_controlling_terminal(command: &mut Command) {
    // SAFETY: setsid and ioctl are async-signal-safe. Stdin is installed
    // before the hook runs.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// An `lf resume` typed at a terminal: its screen is a pseudo-terminal, read
/// in the background so the viewer never blocks on it; its stdin stays open.
struct Terminal {
    child: Child,
    keyboard: Option<std::fs::File>,
    screen: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}
impl Terminal {
    /// A byte-stream relay, with neither an owner PTY nor a local terminal.
    fn stream(mut command: Command) -> Self {
        let (mut reader, writer) = UnixStream::pair().unwrap();
        command
            .stdin(Stdio::piped())
            .stdout(std::os::fd::OwnedFd::from(writer.try_clone().unwrap()))
            .stderr(std::os::fd::OwnedFd::from(writer));
        let child = command.spawn().unwrap();
        drop(command);
        let screen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let written = screen.clone();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(read @ 1..) = reader.read(&mut buffer) {
                written.lock().unwrap().extend_from_slice(&buffer[..read]);
            }
        });
        Self {
            child,
            screen,
            keyboard: None,
        }
    }

    fn spawn(command: Command) -> Self {
        Self::spawn_with_placement(command, None)
    }

    fn spawn_with_placement(mut command: Command, placement: Option<bool>) -> Self {
        let mut master = -1;
        let mut slave = -1;
        // SAFETY: valid output pointers; null selects default PTY settings.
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
        // SAFETY: openpty returned two independently owned descriptors.
        let mut master = unsafe { std::fs::File::from_raw_fd(master) };
        // SAFETY: the fresh slave descriptor is owned only by this File.
        let slave = unsafe { std::fs::File::from_raw_fd(slave) };
        let keyboard = placement.map(|_| master.try_clone().unwrap());
        if let Some(valid) = placement {
            // SAFETY: slave is a live PTY; ttyname returns a terminated name.
            let tty = unsafe { std::ffi::CStr::from_ptr(libc::ttyname(slave.as_raw_fd())) }
                .to_str()
                .unwrap()
                .to_owned();
            command
                .env("LF_TERMINAL_ID", "desktop-shell")
                .env("LF_TERMINAL_TTY", if valid { &tty } else { "/dev/stale" })
                .stdin(slave.try_clone().unwrap());
        } else {
            command.stdin(Stdio::piped());
        }
        command
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave));
        let child = command.spawn().unwrap();
        drop(command);
        let screen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let written = screen.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            // Linux reports EIO once the last slave closes; keep what came.
            while let Ok(read @ 1..) = master.read(&mut buffer) {
                written.lock().unwrap().extend_from_slice(&buffer[..read]);
            }
        });
        Self {
            child,
            screen,
            keyboard,
        }
    }
    /// Panics with the screen when the viewer has left the conversation.
    fn assert_viewing(&mut self, what: &str) {
        if let Some(status) = self.child.try_wait().unwrap() {
            panic!(
                "{what} left the conversation ({status}):\n{}",
                String::from_utf8_lossy(&self.screen.lock().unwrap())
            );
        }
    }
    fn stop(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }

    fn wait_text(&mut self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let screen = self.screen.lock().unwrap().clone();
            if String::from_utf8_lossy(&screen).contains(text) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "missing {text:?}: {}",
                String::from_utf8_lossy(&screen)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_exit(&mut self) -> std::process::ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "relay did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn headless_graph_settles_its_original_step() {
    headless_run(&["flow", "run", "proof"], false);
}

#[test]
fn resume_refuses_a_graph_step_and_leaves_it_running() {
    headless_run(&["flow", "run", "proof"], true);
}

#[test]
fn a_headless_run_settles_its_step() {
    headless_run(&["skill", "run", "probe", "go"], false);
}

fn headless_run(command: &[&str], resume: bool) {
    let fixture = Fixture::new();
    let bin = fixture.home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let provider = bin.join("opencode");
    std::fs::write(
        &provider,
        include_str!("../../loopflow-execution/tests/support/opencode_cli.py")
            .replace("__WAIT__", "False"),
    )
    .unwrap();
    std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
    fixture
        .repo
        .create_file(".lf/skills/probe.md", "Do the fixture work.");
    fixture
        .repo
        .create_file(".lf/graphs/proof.yaml", "- probe\n");
    fixture.repo.stage_all();
    fixture.repo.commit("Define the probe skill and Graph");
    std::fs::write(fixture.home.path().join("hold-turn"), "").unwrap();
    let mut creator = fixture
        .command(&[&["-b", "--agent", "opencode"], command].concat())
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let launched = fixture.wait_file("launched");
    let sql = rusqlite::Connection::open(fixture.home.path().join("loopflow.db")).unwrap();
    let (session, step): (String, String) = sql
        .query_row(
            "SELECT session_id,lf_process_id FROM session_inputs WHERE receipt_key=?1",
            [launched.trim()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    // A Graph step or run settles on its own row with its exit; a bare run
    // ends with its agent, whose exit lf may not see.
    let graph_row = |id: &str| -> bool {
        sql.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_steps WHERE lf_process_id=?1)
                 OR EXISTS(SELECT 1 FROM run_attempts WHERE lf_process_id=?1)",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    };
    let outcome = |id: &str| -> Option<Option<i64>> {
        let (ended, exit): (bool, Option<i64>) = sql
            .query_row(
                "SELECT ended_at IS NOT NULL,exit_code FROM (
                     SELECT ended_at,exit_code FROM run_steps WHERE lf_process_id=?1
                     UNION ALL SELECT ended_at,exit_code FROM run_attempts WHERE lf_process_id=?1
                     UNION ALL SELECT agent_ended_at,agent_exit_code FROM agent_sessions
                         WHERE agent_launcher_lf_process_id=?1)
                 LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        ended.then_some(exit)
    };
    let settles = |id: &str, what: &str| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(exit) = outcome(id) {
                if graph_row(id) {
                    assert_eq!(exit, Some(0), "{what} failed");
                }
                return;
            }
            assert!(Instant::now() < deadline, "{what} did not settle");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    if resume {
        // A worker is never resumed or taken over: the step keeps its turn.
        let output = fixture.command(&["resume", &session]).output().unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("is a worker (proof · probe · running)"),
            "{error}"
        );
    }
    assert_eq!(
        outcome(&step),
        None,
        "the step settled before its turn ended"
    );
    std::fs::remove_file(fixture.home.path().join("hold-turn")).unwrap();
    assert!(creator.wait().unwrap().success());
    settles(&step, "step");
    let graph: Option<String> = sql
        .query_row(
            "SELECT graph_lf_process_id FROM run_steps WHERE lf_process_id=?1",
            [&step],
            |r| r.get(0),
        )
        .optional()
        .unwrap();
    if let Some(graph) = &graph {
        settles(graph, "Graph");
    }
    let captures: i64 = sql
        .query_row(
            "SELECT count(*) FROM session_inputs WHERE session_id=?1",
            [&session],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(captures, 1);
    assert_eq!(fixture.wait_file("launched"), launched);
}

/// A shell that echoes each line it reads, so viewers can make it print on demand.
const ECHO_LINES: &str = r#"
stty -echo -onlcr
printf 'drawn\r\n'
printf 1 > "$HOME/drawn"
while read -r line; do
    case "$line" in
        done) exit 0 ;;
        size) stty size ;;
        burst) dd if=/dev/zero bs=65536 count=32 2>/dev/null ;;
        fake) printf '\033_lf1;deadbeef;{"seq":9,"type":"resize","rows":1,"cols":1}\033\\' ;;
        *) printf 'line %s\r\n' "$line" ;;
    esac
done
"#;

#[track_caller]
fn until_out(viewer: &mut Viewer, text: &str) -> Vec<Item> {
    until(viewer, |items| {
        String::from_utf8_lossy(&out(items)).contains(text)
    })
}

/// Items up to the first that satisfies `done` over everything so far.
#[track_caller]
fn until(viewer: &mut Viewer, done: impl Fn(&[Item]) -> bool) -> Vec<Item> {
    let mut items = Vec::new();
    loop {
        let item = viewer
            .next()
            .unwrap_or_else(|| panic!("server closed first: {items:?}"));
        items.push(item);
        if done(&items) {
            return items;
        }
    }
}

/// Items up to the owner event naming `id`.
#[track_caller]
fn until_owner(viewer: &mut Viewer, id: &str) -> Vec<Item> {
    until(viewer, |items| {
        matches!(items.last(), Some(Item::Event(event))
            if event["type"] == "owner" && event["viewer"] == id)
    })
}

#[test]
fn every_viewer_starts_with_the_snapshot_and_shares_live_output() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let held = fixture.start_held(&["/bin/sh", "-c", ECHO_LINES]);
    let mut first = fixture.held_viewer(&held);
    let items = until_out(&mut first, "drawn");
    assert!(
        matches!(items[0], Item::Snapshot(_)),
        "stream does not begin with the snapshot: {items:?}"
    );
    // The server has shown `drawn` to the first view, so its screen holds it.
    let mut second = fixture.held_viewer(&held);
    let items = second.until_event("owner");
    let Item::Snapshot(snapshot) = &items[0] else {
        panic!("stream does not begin with the snapshot: {items:?}");
    };
    assert!(String::from_utf8_lossy(snapshot).contains("drawn"));
    assert_eq!(events(&items, "resize")[0]["rows"], 24);
    // Both views type into the same agent, and both see what each typed.
    // Each view has its own connection, so the second line waits for the
    // first to be echoed; otherwise their arrival order is unspecified.
    second.input("hello\n");
    for viewer in [&mut first, &mut second] {
        let items = until_out(viewer, "line hello");
        assert!(items.iter().all(|item| !matches!(item, Item::Snapshot(_))));
    }
    first.input("again\n");
    for viewer in [&mut first, &mut second] {
        let items = until_out(viewer, "line again");
        assert!(items.iter().all(|item| !matches!(item, Item::Snapshot(_))));
    }
    first.input("done\n");
    first.finish();
    second.finish();
    assert_eq!(first.until_close(), json!({"reason":"finished"}));
    assert_eq!(second.until_close(), json!({"reason":"finished"}));
}

#[test]
fn server_close_replaced_reattaches_by_session_then_finished_stops() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let path = fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
stty -echo < /dev/tty
native=
previous=
for argument in "$@"; do
    case "$previous" in --session-id|--resume) native="$argument"; break;; esac
    previous="$argument"
done
[ -n "$native" ] || exit 2
mkdir -p "$CLAUDE_CONFIG_DIR/projects/fixture"
printf '%s\n' '{"type":"user","userType":"external","message":{"content":"Continue the same conversation"}}' > "$CLAUDE_CONFIG_DIR/projects/fixture/$native.jsonl"
printf '%s:%s:%s\n' "$$" "$LF_CAPTURE_KEY" "$*" >> "$HOME/launches"
printf 'provider %s ready\n' "$LF_CAPTURE_KEY"
read -r answer < /dev/tty
printf '%s\n' "$answer" >> "$HOME/answers"
"#,
    );
    let launch = |args: &[&str]| {
        let mut command = fixture.command(args);
        command
            .env("PATH", &path)
            .env("CLAUDE_CONFIG_DIR", fixture.home.path().join("claude"));
        Terminal::spawn_with_placement(command, Some(true))
    };
    let mut first = launch(&["-a", "claude", "resume"]);
    // The provider can log its launch before the Machine hosts its terminal.
    // Wait for output from this launch, not the previous screen shown on resume.
    let wait_ready = |viewer: &mut Terminal, launched: &str| {
        let capture = launched.split(':').nth(1).unwrap();
        viewer.wait_text(&format!("provider {capture} ready"));
    };
    let launches = fixture.launches(1);
    wait_ready(&mut first, &launches[0]);
    let session = session_of(&fixture.sql(), &launches[0]);
    let terminal = fixture.terminal_of(&session);
    let attach = || {
        let socket = loopflow_execution::machine::client::attach(
            &fixture.endpoint("machine"),
            &session.as_str().into(),
        )
        .unwrap();
        Viewer::new(socket).attach(json!({"kind":"attach","rows":24,"cols":80}))
    };
    let mut observer = attach();
    let (mut desktop, status) = fixture.desktop_session("resume", &terminal, &session, &path);
    let next = fixture
        .command(&["session", "restart", &session, "--prepare", "--json"])
        .env("PATH", &path)
        .env("CLAUDE_CONFIG_DIR", fixture.home.path().join("claude"))
        .output()
        .unwrap();
    assert!(next.status.success(), "{next:?}");
    assert_eq!(observer.until_close(), json!({"reason":"replaced"}));
    desktop.wait_exit();
    let ended = status.wait_for("ended", 1);
    assert_eq!(ended["close"], "replaced");
    first.wait_exit();
    fixture.held_ends(&terminal);
    assert_eq!(fixture.launches(1).len(), 1);
    assert!(!fixture.home.path().join("answers").exists());
    assert!(loopflow_execution::machine::client::attach(
        &fixture.endpoint("machine"),
        &session.as_str().into(),
    )
    .is_err());

    // Only an explicit resume starts the prepared replacement. Attachment just finds it.
    let mut second = launch(&["resume", &session]);
    wait_ready(&mut second, &fixture.launches(2)[1]);
    let successor = fixture.terminal_of(&session);
    assert_ne!(successor, terminal);
    let mut viewer = attach();
    viewer.input("once\n");
    assert_eq!(viewer.until_close(), json!({"reason":"finished"}));
    second.wait_exit();
    fixture.held_ends(&successor);
    assert_eq!(fixture.launches(2).len(), 2);
    assert_eq!(fixture.wait_file("answers"), "once\n");
    assert!(loopflow_execution::machine::client::attach(
        &fixture.endpoint("machine"),
        &session.as_str().into(),
    )
    .is_err());
}

#[test]
fn viewer_stream_close_passes_reason_unchanged() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let held = fixture.start_held(&["/bin/sh", "-c", "read -r line; printf 'last\\033]'; exit 7"]);
    let mut child = fixture
        .command(&["session", "resume", "--terminal", &held])
        .env("LF_VIEWER_STREAM", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(&frame(
            REQUEST,
            br#"{"id":1,"kind":"attach","rows":24,"cols":80}"#,
        ))
        .unwrap();
    let mut output = child.stdout.take().unwrap();
    assert_eq!(read_frame(&mut output).unwrap().0, REPLY);
    input.write_all(&frame(INPUT, b"finish\n")).unwrap();
    let mut ending = None;
    while let Some((tag, payload)) = read_frame(&mut output) {
        assert!(ending.is_none(), "close must be the final frame");
        if tag == CLOSE {
            ending = Some(payload);
        }
    }
    assert_eq!(ending.unwrap(), br#"{"reason":"finished"}"#);
    assert!(wait_for_viewer(child, Duration::from_secs(5))
        .status
        .success());
    fixture.held_ends(&held);
}

#[test]
fn decoded_relay_close_disables_input_and_keeps_the_exit_code() {
    decoded_relay_close_via("resume");
}

/// A released build's view execs the installed lf with the older relay verb.
#[test]
fn relay_marker_is_accepted_after_session_attach() {
    decoded_relay_close_via("attach");
}

fn decoded_relay_close_via(verb: &str) {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let path = fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
stty -echo < /dev/tty
printf '%s:%s:%s\n' "$$" "$LF_CAPTURE_KEY" "$*" >> "$HOME/launches"
printf 'ready\n'
read -r answer < /dev/tty
exit 7
"#,
    );
    let mut launch = fixture.command(&["-a", "claude", "resume"]);
    launch.env("PATH", &path);
    let first = Terminal::spawn_with_placement(launch, Some(true));
    let session = session_of(&fixture.sql(), &fixture.launches(1)[0]);
    let held = fixture.terminal_of(&session);
    first.stop();
    let (mut relay, status) = fixture.desktop_session(verb, &held, &session, &path);
    relay
        .child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"finish\n")
        .unwrap();
    let ended = status.wait_for("ended", 1);
    assert_eq!(relay.wait_exit().code(), Some(7));
    assert_eq!(ended["close"], "finished");
    fixture.held_ends(&held);
}

#[test]
fn server_status_terminal_gone_before_first_attach() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let terminal = TerminalId::new();
    let (mut relay, status) = fixture.desktop_relay(
        &["session", "resume", "--terminal", terminal.as_str()],
        "/usr/bin:/bin",
    );
    let ended = status.wait_for("ended", 1);
    assert_eq!(ended.get("close"), Some(&Value::Null));
    assert_eq!(
        ended["message"],
        "Session terminal ended; reattach to continue."
    );
    relay.wait_exit();
}

#[test]
fn server_status_open_failure_reports_its_error() {
    let fixture = Fixture::new();
    let service = ServerProof::start(&fixture, false);
    let path = fixture.waiting_provider();
    let session = service.prepare_held_session(None);
    // Provider preparation cannot write its context delivery under a file.
    std::fs::write(fixture.home.path().join("context-deliveries"), "").unwrap();
    let (mut relay, status) =
        fixture.desktop_relay(&["session", "resume", session.as_str()], &path);
    assert!(!relay.wait_exit().success());
    let ended = status.wait_for("ended", 0);
    assert_eq!(ended.get("close"), Some(&Value::Null));
    assert!(
        ended["message"].as_str().unwrap().contains("File exists"),
        "{ended}"
    );
}

#[test]
fn server_status_close_reason_for_retired_session() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let path = fixture.waiting_provider();
    let mut launch = fixture.command(&["-a", "claude", "resume"]);
    launch.env("PATH", &path);
    let _first = Terminal::spawn_with_placement(launch, Some(true));
    let session = session_of(&fixture.sql(), &fixture.launches(1)[0]);
    let held = fixture.terminal_of(&session);
    let (mut relay, status) = fixture.desktop_session("resume", &held, &session, &path);
    let (socket, answer) = fixture.held_entrance(&held);
    assert_eq!(answer, "hosted");
    let mut cleanup = Viewer::new(socket);
    for cause in ["task_completed", "task_abandoned"] {
        cleanup.request(json!({"kind":"close_notice", "cause":cause}));
        assert_eq!(cleanup.until_reply()["kind"], "busy");
        fixture.assert_held_hosted(&held);
    }
    cleanup.request(json!({"kind":"close_notice", "cause":"task_unassigned"}));
    assert_eq!(cleanup.until_reply()["kind"], "accepted");
    relay.wait_exit();
    let ended = status.wait_for("ended", 1);
    assert_eq!(ended["close"], "retired");
    assert_eq!(
        ended["message"],
        "Session terminal retired; resume when needed."
    );
    fixture.held_ends(&held);
}

#[test]
fn fresh_attach_replays_history_and_resizes_the_pty() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let held = fixture.start_held(&[
        "/bin/sh",
        "-c",
        "printf 'ready> '; read -r answer; stty size",
    ]);
    let mut first = fixture.held_viewer(&held);
    until_out(&mut first, "ready> ");
    let mut second = fixture.held_attach(&held, json!({"kind":"attach", "rows":12, "cols":40}));
    let Some(Item::Snapshot(snapshot)) = second.next() else {
        panic!("fresh viewer must start with terminal history");
    };
    assert!(snapshot.windows(7).any(|bytes| bytes == b"ready> "));
    second.input("done\n");
    until_out(&mut second, "12 40");
    second.finish();
}

#[test]
fn unviewed_held_session_is_not_resized_during_server_recovery() {
    let fixture = Fixture::new();
    let mut service = ServerProof::start(&fixture, false);
    let start = |name: &str| {
        let held = fixture.start_held(&[
            "python3",
            "-c",
            r#"
import os, signal, sys, tty
from pathlib import Path

tty.setraw(0)
home = Path.home()
name = sys.argv[1]
log = (home / name).open("wb", buffering=0)
def resized(*args):
    size = f"width={os.get_terminal_size().columns}\n".encode()
    log.write(size)
    os.write(1, size)

signal.signal(signal.SIGWINCH, resized)
if name == "wrapped":
    sys.stdout.buffer.write(b"\x1b[H" * 750_000)
    sys.stdout.buffer.flush()
os.write(1, b"before\x1b[6n")
assert sys.stdin.buffer.read(6) == b"\x1b[1;1R"
(home / (name + "-ready")).write_text("ready")
while os.read(0, 1) == b"?":
    os.write(1, b"online")
"#,
            name,
        ]);
        fixture.wait_file(&format!("{name}-ready"));
        held
    };
    let widths = |name: &str| std::fs::read_to_string(fixture.home.path().join(name)).unwrap();
    let idle = start("idle");
    let wrapped = start("wrapped");
    let active = start("active");
    let mut view = fixture.held_viewer(&active);
    until_out(&mut view, "width=80\n");
    for cols in [80, 100] {
        service.restart();
        service.ready();
        view = fixture.held_attach(
            &active,
            json!({"kind":"attach","rows":24,"cols":cols,"from":view.position}),
        );
        let caught_up = view.until_event("live");
        assert!(!caught_up
            .iter()
            .any(|item| matches!(item, Item::Snapshot(_))));
        view.input("?");
        until_out(&mut view, "online");
        assert_eq!(widths("idle"), "");
        assert_eq!(widths("wrapped"), "");
    }
    let mut repaint = fixture.held_viewer(&wrapped);
    let initial = repaint.until_event("owner");
    assert!(String::from_utf8_lossy(&out(&initial)).contains("before"));
    until_out(&mut repaint, "width=80\n");
    repaint.input("!");
    repaint.finish();
    assert_eq!(widths("wrapped"), "width=79\nwidth=80\n");

    let mut later = fixture.held_viewer(&idle);
    let initial = later.until_event("owner");
    assert!(String::from_utf8_lossy(&out(&initial)).contains("before"));
    until_out(&mut later, "width=80\n");

    // Handoff at a new width, then reclaim at the same width.
    let mut wide = fixture.held_attach(&active, json!({"kind":"attach","rows":24,"cols":120}));
    until_out(&mut wide, "width=120\n");
    view.request(json!({"kind":"resize","rows":24,"cols":120}));
    view.request(json!({"kind":"focus","focused":true}));
    until_owner(&mut wide, &view.id);
    view.request(json!({"kind":"resize","rows":24,"cols":120}));
    view.input("!");
    view.finish();
    later.input("!");
    later.finish();
    assert_eq!(widths("active"), "width=80\nwidth=100\nwidth=120\n");
    assert_eq!(widths("idle"), "width=80\n");
}

#[test]
fn wrapped_alt_screen_redraws_and_leaves_a_bounded_preview() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let held = fixture.start_held(&[
        "/bin/sh",
        "-c",
        r#"stty raw -echo
trap 'size=$(stty size); echo "$size" >> "$HOME/widths"; printf "\r\nredraw:%s\r\n" "$size"' WINCH
printf '\033[?1049h\033[?2004h\033[?1000h\033[?1006h\033[>1u'
for batch in 1 2 3 4 5 6 7; do
    awk 'BEGIN { for (i = 0; i < 10000; i++) printf "\033[H%064d", i }'
    printf '\033[6n'
    dd bs=1 count=6 of=/dev/null 2>/dev/null
done
printf 'frames-complete\033[6n'
dd ibs=1 obs=6 count=6 of="$HOME/frames-answered" 2>/dev/null
while [ ! -e "$HOME/stop-wrap" ]; do sleep 0.02; done
printf 'preview-end\033[6n\033]52;c;aGlzdG9yeQ==\007'
"#,
    ]);
    assert_eq!(fixture.wait_file("frames-answered"), "\x1b[1;1R");
    let dir = fixture.home.path().join("screens");
    std::fs::create_dir_all(&dir).unwrap();
    let legacy = dir.join(format!("{held}.ghostsnp"));
    std::fs::write(&legacy, b"legacy preview").unwrap();

    let mut same = fixture.held_viewer(&held);
    let initial = same.until_event("owner");
    assert!(matches!(initial.first(), Some(Item::Snapshot(_))));
    let snapshot = initial
        .iter()
        .filter_map(|item| match item {
            Item::Snapshot(bytes) => Some(bytes.as_slice()),
            _ => None,
        })
        .flatten()
        .copied()
        .collect();
    let snapshot = String::from_utf8(snapshot).unwrap();
    assert!(snapshot.len() <= 2_100_000);
    assert!(snapshot.contains("frames-complete"));
    assert!(!snapshot.contains("\x1b[6n"));
    for mode in [
        "\x1b[?1049h",
        "\x1b[?2004h",
        "\x1b[?1000h",
        "\x1b[?1006h",
        "\x1b[>1u",
    ] {
        assert!(snapshot.contains(mode), "missing replayed mode {mode:?}");
    }
    let redraw = until(&mut same, |items| {
        let stream = out(items);
        String::from_utf8_lossy(&stream)
            .split_once("redraw:24 79")
            .is_some_and(|(_, later)| later.contains("redraw:24 80"))
    });
    let sizes = events(&initial, "resize");
    assert_eq!(sizes.len(), 1);
    assert_eq!(sizes[0]["rows"], 24);
    assert_eq!(sizes[0]["cols"], 80);
    assert!(events(&redraw, "resize").is_empty());
    assert_eq!(fixture.wait_file("widths"), "24 79\n24 80\n");

    let mut changed = fixture.held_attach(&held, json!({"kind":"attach","rows":30,"cols":100}));
    let redraw = until(&mut changed, |items| {
        !events(items, "owner").is_empty()
            && String::from_utf8_lossy(&out(items)).contains("redraw:30 100")
    });
    assert!(matches!(redraw.first(), Some(Item::Snapshot(_))));
    let sizes = events(&redraw, "resize");
    assert_eq!(sizes.len(), 1);
    assert_eq!(sizes[0]["rows"], 30);
    assert_eq!(sizes[0]["cols"], 100);
    std::fs::write(fixture.home.path().join("stop-wrap"), "").unwrap();
    changed.finish();
    assert_eq!(fixture.wait_file("widths"), "24 79\n24 80\n30 100\n");
    fixture.held_ends(&held);
    let preview = fixture.wait_file(&format!("screens/{held}.screen"));
    let body = preview.strip_prefix("lf-terminal-screen/1\n").unwrap();
    assert!(body.len() <= 256 * 1024);
    assert!(body.contains("\x1b[?1049h"));
    assert!(body.contains("preview-end"));
    assert!(!body.contains("\x1b[6n") && !body.contains("\x1b]52"));
    assert!(!legacy.exists());
}

#[test]
fn resize_reaches_every_viewer_as_its_own_event_and_program_bytes_do_not() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let held = fixture.start_held(&["/bin/sh", "-c", ECHO_LINES]);
    fixture.wait_file("drawn");
    // The newest view sizes the terminal.
    let mut observer = fixture.held_viewer(&held);
    let mut sizer = fixture.held_viewer(&held);
    until_owner(&mut observer, &sizer.id);
    sizer.request(json!({"kind":"resize","rows":30,"cols":100}));
    let items = observer.until_event("resize");
    let resize = events(&items, "resize");
    assert_eq!(resize.last().unwrap()["cols"], 100);
    sizer.input("size\n");
    until_out(&mut observer, "30 100");
    sizer.input("fake\n");
    let items = until_out(&mut observer, "deadbeef");
    assert!(events(&items, "resize").is_empty(), "{items:?}");
    // Event sequence numbers are gapless per viewer and replies carry the latest.
    sizer.input("size\n");
    let items = until_out(&mut sizer, "30 100");
    let all: Vec<u64> = items
        .iter()
        .filter_map(|item| match item {
            Item::Event(event) => event["seq"].as_u64(),
            _ => None,
        })
        .collect();
    assert!(all.windows(2).all(|pair| pair[1] == pair[0] + 1), "{all:?}");
    sizer.request(json!({"kind":"controlled"}));
    let reply = sizer.until_reply();
    assert_eq!(reply["kind"], "controlled");
    assert!(reply["seq"].as_u64().unwrap() >= *all.last().unwrap());
    sizer.input("done\n");
    sizer.finish();
}

/// Legacy attaches, input and focus take the size and colors.
#[test]
fn the_latest_view_used_sizes_the_terminal_and_hands_size_back_as_it_leaves() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let held = fixture.start_held(&[
        "python3",
        "-c",
        r#"
import os, signal, sys, tty
from pathlib import Path

def report_size(*_):
    cols, rows = os.get_terminal_size(0)
    os.write(1, f"size:{rows} {cols}\r\n".encode())

tty.setraw(0)
signal.signal(signal.SIGWINCH, report_size)
Path.home().joinpath("drawn").write_text("ready")
for line in sys.stdin.buffer:
    if line == b"done\n":
        break
    os.write(1, b"received:" + line)
"#,
    ]);
    fixture.wait_file("drawn");
    let attach = |rows: u16, cols: u16, name: &str| {
        fixture.held_attach(
            &held,
            json!({"kind":"attach","rows":rows,"cols":cols,"name":name}),
        )
    };
    let dark = json!({"background":"#111111","foreground":"#eeeeee"});
    let mut first = attach(24, 80, "pane 1");
    until_out(&mut first, "size:24 80\r\n");
    first.request(json!({"kind":"theme","theme":dark}));
    first.until_event("theme");

    // Attaching sizes it; a view that reported no colors supplies no override.
    let mut second = attach(30, 90, "pane 2");
    let items = second.until_event("owner");
    let owner = events(&items, "owner")[0];
    assert_eq!(
        (&owner["viewer"], &owner["held"]),
        (&json!(second.id), &json!(true))
    );
    assert!(events(&items, "theme").is_empty(), "{items:?}");
    let items = until_owner(&mut first, &second.id);
    let lost = events(&items, "owner").pop().unwrap();
    assert_eq!(
        (&lost["name"], &lost["held"]),
        (&json!("pane 2"), &json!(false))
    );
    assert_eq!(events(&items, "resize").pop().unwrap()["cols"], 90);
    until_out(&mut second, "size:30 90\r\n");
    let mut third = attach(40, 120, "tmux %4");
    third.until_event("owner");
    until_out(&mut third, "size:40 120\r\n");

    // Typing sizes it, and its colors reach every view.
    // Observe input delivery and the PTY resize independently.
    first.input("typed\n");
    until(&mut first, |items| {
        let bytes = out(items);
        let output = String::from_utf8_lossy(&bytes);
        output.contains("received:typed\n") && output.contains("size:24 80\r\n")
    });
    for viewer in [&mut second, &mut third] {
        let id = first.id.clone();
        let items = until_owner(viewer, &id);
        assert_eq!(events(&items, "theme")[0]["theme"], dark);
        assert_eq!(events(&items, "resize").pop().unwrap()["cols"], 80);
    }

    // Gaining focus sizes it.
    second.request(json!({"kind":"focus","focused":true}));
    until_owner(&mut first, &second.id);
    until_out(&mut second, "size:30 90\r\n");

    // It leaves: the first view typed after the third attached, so it sizes.
    second.request(json!({"kind":"leave"}));
    drop(second);
    let first_id = first.id.clone();
    let items = until_owner(&mut first, &first_id);
    assert_eq!(events(&items, "owner").pop().unwrap()["held"], true);
    assert_eq!(events(&items, "resize").pop().unwrap()["cols"], 80);
    assert_eq!(events(&items, "theme")[0]["theme"], dark);
    until_out(&mut first, "size:24 80\r\n");
    until_owner(&mut third, &first_id);

    // The first leaves too: the one view left sizes it.
    first.request(json!({"kind":"leave"}));
    drop(first);
    let third_id = third.id.clone();
    let items = until_owner(&mut third, &third_id);
    let owner = events(&items, "owner").pop().unwrap().clone();
    assert_eq!(owner["held"], true);
    assert_eq!(events(&items, "resize").pop().unwrap()["cols"], 120);
    until_out(&mut third, "size:40 120\r\n");
    third.request(json!({"kind":"controlled"}));
    let reply = third.until_reply();
    assert_eq!(reply["viewed"], true, "{reply}");
    assert_eq!(reply["seq"], owner["seq"]);
    third.input("done\n");
    third.finish();
}

#[test]
fn an_unfocused_view_leaves_the_session_with_the_view_in_use() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let child = r#"
stty -echo
printf '\033[?1004hready\n'
read -r start
trap 'touch "$HOME/winch"' WINCH
printf 'watching\n'
while IFS= read -r line; do
    printf '%s\n' "$line" >> "$HOME/lines"
    stty size
    [ "$line" = done ] && exit 0
done
"#;
    let held = fixture.start_held(&["/bin/bash", "-c", child]);
    let mut first = fixture.held_attach(&held, json!({"kind":"attach","rows":40,"cols":120}));
    until_out(&mut first, "ready");
    first.input("start\n");
    until_out(&mut first, "watching");

    let background = json!({"kind":"attach","rows":24,"cols":80,"focused":false});
    let (socket, _) = fixture.held_entrance(&held);
    let mut second = Viewer::new(socket);
    second.request(background.clone());
    let reply = second.until_reply();
    assert_eq!(reply["owner"], first.id);
    second.accept(&reply);
    let items = until_owner(&mut second, &first.id);
    assert_eq!(events(&items, "owner")[0]["held"], false);
    assert_eq!(events(&items, "resize")[0]["cols"], 120);
    second.request(json!({"kind":"focus","focused":false}));
    second.request(json!({"kind":"controlled"}));
    second.until_reply();
    first.input("first\n");
    until_out(&mut first, "40 120");
    assert!(!fixture.home.path().join("winch").exists());

    second.request(json!({"kind":"focus","focused":true}));
    second.request(json!({"kind":"focus","focused":true}));
    until_owner(&mut first, &second.id);
    first.request(json!({"kind":"focus","focused":false}));
    first.request(json!({"kind":"controlled"}));
    first.until_reply();
    second.request(json!({"kind":"focus","focused":false}));
    second.request(json!({"kind":"focus","focused":false}));
    second.input("second\n");
    until_out(&mut second, "24 80");
    assert_eq!(fixture.wait_file("lines"), "first\n\x1b[I\x1b[Osecond\n");

    let mut third = fixture.held_attach(&held, background);
    until_owner(&mut third, &second.id);
    drop(second);
    let items = until_owner(&mut third, &first.id);
    assert_eq!(events(&items, "resize")[0]["cols"], 120);
    drop(first);
    let id = third.id.clone();
    let items = until_owner(&mut third, &id);
    assert_eq!(events(&items, "resize")[0]["cols"], 80);
    third.input("done\n");
    third.finish();
}

/// Every view's terminal answers the agent's queries; the agent hears only
/// the sizing view's answers. Another view's keys end an open paste first.
#[test]
fn only_the_sizing_views_terminal_answers_reach_the_agent() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let held = fixture.start_held(&["/bin/sh", "-c", ECHO_LINES]);
    fixture.wait_file("drawn");
    let mut first = fixture.held_viewer(&held);
    let mut second = fixture.held_viewer(&held);
    until_owner(&mut first, &second.id);
    // The second view sizes: the first's cursor report is dropped, its keys kept.
    first.input("\x1b[5;5Rfrom-first\n");
    // Typing made the first view the sizer, so now the second's is dropped.
    // Events follow the output read in the same pass, so the line may come first.
    until(&mut second, |items| {
        String::from_utf8_lossy(&out(items)).contains("line from-first\r")
            && events(items, "owner").last().unwrap()["viewer"] == first.id
    });
    second.input("\x1b]11;rgb:0000/0000/0000\x1b\\from-second\n");
    until_out(&mut first, "line from-second\r");
    // The second view sizes again: its answer reaches the agent unchanged.
    second.input("\x1b[9;9Rkept\n");
    until_out(&mut first, "line \x1b[9;9Rkept\r");
    // A paste left open in one view is closed before another view's keys.
    second.input("\x1b[200~partial");
    // The server reads a connection in order: once it answers, the paste is queued.
    second.request(json!({"kind":"controlled"}));
    second.until_reply();
    first.input("x\n");
    until_out(&mut second, "line \x1b[200~partial\x1b[201~x\r");
    first.input("done\n");
    first.finish();
}

#[test]
fn completed_task_cleanup_ends_its_held_shell_and_settles_jobs() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let task = "task_5e55105e000040008000000000000007";
    fixture.shell_task(task);
    let shell = fixture.shell(task, "cleanup-shell");
    let owner = shell.start(None, &[]);
    let mut viewer = shell.attach(&owner);
    viewer.input("sleep 60 & printf '%s\\n' $! > \"$HOME/job\"\r");
    let job = fixture.wait_file("job").trim().parse::<u32>().unwrap();
    let sql = fixture.sql();
    sql.execute("UPDATE tasks SET issue_title='Completed shell',issue_description='',updated_at=1,planning_state='completed',planning_completed_at='2000-01-01T00:00:00Z' WHERE id=?1", [task]).unwrap();
    sql.execute(
        "UPDATE workspaces SET base_commit='head',slug='task' WHERE work_id=?1",
        [task],
    )
    .unwrap();
    sql.execute(
        "INSERT INTO task_retirements(task_id,completion,checkout,branch,due_at,phase)
         SELECT tasks.id,planning_completed_at,c.path,c.branch,0,'waiting'
         FROM tasks JOIN workspaces c ON c.work_id=tasks.id WHERE tasks.id=?1",
        [task],
    )
    .unwrap();
    fixture.wait_recorded_hold(&owner, "viewed");
    // Sleep aged the recorded heartbeat past both grace periods.
    sql.execute(
        "UPDATE held_terminals SET viewer_hold_at=1 WHERE id=?1",
        [&owner],
    )
    .unwrap();
    let sweep = || {
        fixture
            .command(&["machine", "cleanup", task])
            .output()
            .unwrap()
    };
    let check_retained = || {
        let held = sweep();
        assert!(held.status.success(), "{held:?}");
        fixture.assert_held_hosted(&owner);
        let retained: bool = sql
            .query_row(
                "SELECT due_at IS NULL FROM task_retirements WHERE task_id=?1",
                [task],
                |r| r.get(0),
            )
            .unwrap();
        assert!(retained);
    };
    check_retained();

    // A lagging recorder can still show absence when the close reaches the host.
    sql.execute(
        "UPDATE held_terminals SET viewer_hold='absent',viewed=0,viewer_hold_at=1 WHERE id=?1",
        [&owner],
    )
    .unwrap();
    sql.execute(
        "UPDATE task_retirements SET due_at=1 WHERE task_id=?1",
        [task],
    )
    .unwrap();
    check_retained();
    fixture.wait_recorded_hold(&owner, "viewed");
    viewer.input("printf still-here > \"$HOME/after-cleanup\"\r");
    assert_eq!(fixture.wait_file("after-cleanup"), "still-here");

    drop(viewer);
    fixture.wait_recorded_hold(&owner, "absent");
    let waiting = sweep();
    assert!(waiting.status.success(), "{waiting:?}");
    fixture.assert_held_hosted(&owner);
    sql.execute(
        "UPDATE held_terminals SET viewer_hold_at=1 WHERE id=?1",
        [&owner],
    )
    .unwrap();
    sql.execute(
        "UPDATE task_retirements SET due_at=1 WHERE task_id=?1",
        [task],
    )
    .unwrap();
    let cleanup = sweep();
    assert!(!cleanup.status.success(), "a PR-less checkout must remain");
    assert!(
        String::from_utf8_lossy(&cleanup.stderr).contains("Retained PR-less checkout"),
        "{cleanup:?}"
    );
    fixture.held_ends(&owner);
    fixture.shell_settles(&owner);
    assert_shell_job_stopped(job);
    assert!(fixture.repo.path().is_dir());
}

fn assert_shell_job_stopped(job: u32) {
    // Zombies cannot execute or retain terminal descriptors.
    let output = Command::new("ps")
        .args(["-p", &job.to_string(), "-o", "stat="])
        .output()
        .unwrap();
    assert!(
        output.stdout.is_empty()
            || String::from_utf8_lossy(&output.stdout)
                .trim()
                .starts_with('Z')
    );
}

impl Fixture {
    fn shell_task(&self, task: &str) -> loopflow_execution::durable::MachineId {
        let output = self.command(&["machine", "id"]).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let store =
            loopflow_execution::store::open_sqlite(&self.home.path().join("loopflow.db")).unwrap();
        let directory = self.repo.path().canonicalize().unwrap();
        let directory = directory.to_str().unwrap();
        let repo =
            loopflow_execution::repository::location::ensure_repository(&store, directory).unwrap();
        let machine = loopflow_execution::store::machines::local_machine(&store)
            .unwrap()
            .id;
        self.sql()
            .execute(
                "INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,issue_description,created_at,updated_at)
             VALUES(?1,?2,'SHELL-1','Shell task','',1,1)",
                rusqlite::params![task, repo.as_str()],
            )
            .unwrap();
        self.sql()
            .execute(
                "INSERT INTO workspaces(work_id,path,branch,repo_id) VALUES(?1,?2,'task',(SELECT repository_id FROM tasks WHERE id=?1))",
                rusqlite::params![task, directory],
            )
            .unwrap();
        machine
    }

    fn shell(&self, task: &str, id: &str) -> Shell {
        let workspace: String = self
            .sql()
            .query_row("SELECT id FROM workspaces WHERE work_id=?1", [task], |r| {
                r.get(0)
            })
            .unwrap();
        Shell {
            socket: self.endpoint("machine"),
            workspace: WorkspaceId::parse(&workspace).unwrap(),
            id: id.to_owned(),
        }
    }

    /// Wait until the server confirms an ended shell left no jobs.
    fn shell_settles(&self, terminal: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self
            .sql()
            .query_row(
                "SELECT jobs_settled FROM desktop_shells WHERE terminal_id=?1",
                [terminal],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        {
            assert!(Instant::now() < deadline, "{terminal} jobs never settled");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

struct Shell {
    socket: PathBuf,
    workspace: WorkspaceId,
    id: String,
}

impl Shell {
    fn start(&self, bootstrap: Option<String>, command: &[&str]) -> String {
        let started = client::Connection::open_at(&self.socket)
            .unwrap()
            .request(ServerOperation::WorkspaceShellStart {
                workspace_id: self.workspace.clone(),
                machine: None,
                shell_id: self.id.clone(),
                rows: 24,
                cols: 80,
                bootstrap,
                command: command.iter().map(|arg| arg.to_string()).collect(),
            })
            .unwrap();
        started.result["terminal_id"].as_str().unwrap().to_owned()
    }

    fn ticket(&self) -> anyhow::Result<SessionAttached> {
        let answer = client::Connection::open_at(&self.socket)?.query(
            ServerOperation::WorkspaceShellAttach {
                workspace_id: self.workspace.clone(),
                machine: None,
                shell_id: self.id.clone(),
            },
        )?;
        Ok(serde_json::from_value(answer.result)?)
    }

    fn attach(&self, terminal: &str) -> Viewer {
        let ticket = self.ticket().unwrap();
        assert_eq!(ticket.terminal_id.as_str(), terminal);
        let socket = client::redeem_terminal(&self.socket, ticket).unwrap();
        Viewer::new(socket).attach(json!({"kind":"attach","rows":24,"cols":80}))
    }

    fn close(&self) {
        client::Connection::open_at(&self.socket)
            .unwrap()
            .request(ServerOperation::WorkspaceShellClose {
                workspace_id: self.workspace.clone(),
                machine: None,
                shell_id: self.id.clone(),
            })
            .unwrap();
    }
}

fn desktop_shell_bootstrap() -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../swift/LoopflowMac/GhosttyResources/share/ghostty");
    let mut files = std::collections::BTreeMap::new();
    for (destination, source) in [
        (".zshenv", "task-zshenv"),
        ("bash-env", "task-bash-env"),
        (
            "ghostty/shell-integration/zsh/.zshenv",
            "shell-integration/zsh/.zshenv",
        ),
        (
            "ghostty/shell-integration/zsh/ghostty-integration",
            "shell-integration/zsh/ghostty-integration",
        ),
        (
            "ghostty/shell-integration/bash/ghostty.bash",
            "shell-integration/bash/ghostty.bash",
        ),
        (
            "ghostty/shell-integration/bash/bash-preexec.sh",
            "shell-integration/bash/bash-preexec.sh",
        ),
        (
            "ghostty/shell-integration/fish/vendor_conf.d/ghostty-shell-integration.fish",
            "shell-integration/fish/vendor_conf.d/ghostty-shell-integration.fish",
        ),
    ] {
        files.insert(
            destination.to_owned(),
            std::fs::read_to_string(root.join(source)).unwrap(),
        );
    }
    serde_json::to_string(&json!({
        "script": std::fs::read_to_string(root.join("task-shell.sh")).unwrap(),
        "files": files,
    }))
    .unwrap()
}

#[test]
fn desktop_shell_reopens_an_unbound_workspace_without_title_commands() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let task = "task_5e55105e000040008000000000000009";
    let machine = fixture.shell_task(task);
    let shell = fixture.shell(task, "unbound");
    let path = fixture.named_provider("tmux", "#!/bin/sh\ntouch \"$HOME/tmux-called\"\n");
    fixture
        .sql()
        .execute(
            "UPDATE workspaces SET work_id=NULL WHERE id=?1",
            [shell.workspace.as_str()],
        )
        .unwrap();
    let launch = || {
        let mut cmd = fixture.command(&[
            "server",
            "shell",
            "--workspace",
            shell.workspace.as_str(),
            "--machine",
            machine.as_str(),
            "--id",
            &shell.id,
        ]);
        cmd.env("PATH", &path)
            .env("TMUX", "/tmp/lf-fixture-tmux,1,0")
            .env("TMUX_PANE", "%1");
        cmd.current_dir(fixture.home.path());
        cmd
    };
    let bootstrap = json!({"script": "exec /bin/sh -i", "files": {}});
    let mut start = launch();
    start.args(["--bootstrap", &bootstrap.to_string()]);
    let mut first = Terminal::spawn(start);
    // The startup script can run before the server records the terminal.
    // Only an attached viewer can send this command to the shell.
    first
        .child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"pwd -P > \"$HOME/checkout\"; echo $$ > \"$HOME/first-pid\"\r")
        .unwrap();
    let pid = fixture.wait_file("first-pid");
    assert_eq!(
        Path::new(fixture.wait_file("checkout").trim()),
        fixture.repo.path().canonicalize().unwrap()
    );
    let owner = shell.ticket().unwrap().terminal_id;
    first.stop();

    let mut second = Terminal::spawn(launch());
    second
        .child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"echo $$ > \"$HOME/second-pid\"\r")
        .unwrap();
    assert_eq!(fixture.wait_file("second-pid"), pid);
    shell.close();
    second.wait_exit();
    assert!(!fixture.home.path().join("tmux-called").exists());
    fixture.shell_settles(owner.as_str());
}

fn desktop_shell(
    fixture: &Fixture,
    service: &ServerProof<'_>,
) -> (Shell, Terminal, ConnectionStatus) {
    let task = "task_5e55105e000040008000000000000009";
    let machine = fixture.shell_task(task);
    let shell = fixture.shell(task, "desktop");
    let status = ConnectionStatus::new(fixture.home.path().join("connection.sock"));
    let bootstrap = json!({"script": "exec /bin/sh -i", "files": {}});
    let mut cmd = service.command(&[
        "server",
        "shell",
        "--workspace",
        shell.workspace.as_str(),
        "--machine",
        machine.as_str(),
        "--id",
        &shell.id,
        "--bootstrap",
        &bootstrap.to_string(),
    ]);
    cmd.env("LF_SERVER_STATUS", &status.path);
    let view = Terminal::spawn_with_placement(cmd, Some(true));
    let connected = status.wait_for("connected", 0);
    assert_eq!(connected["native_ready"], true);
    (shell, view, status)
}

#[test]
fn server_status_close_reason_for_retired_shell() {
    let fixture = Fixture::new();
    let service = ServerProof::start(&fixture, false);
    let (shell, mut view, status) = desktop_shell(&fixture, &service);
    let owner = shell.ticket().unwrap().terminal_id;
    shell.close();
    view.wait_exit();
    let ended = status.wait_for("ended", 0);
    assert_eq!(ended["close"], "retired");
    assert_eq!(ended["message"], "Shell ended");
    assert!(!String::from_utf8_lossy(&view.screen.lock().unwrap()).contains("Session terminal"));
    fixture.shell_settles(owner.as_str());
}

#[test]
fn desktop_shell_reconnect_keeps_the_same_process_and_reports_exit() {
    let fixture = Fixture::new();
    let mut service = ServerProof::start(&fixture, false);
    let (shell, mut view, status) = desktop_shell(&fixture, &service);
    view.keyboard
        .as_mut()
        .unwrap()
        .write_all(b"echo $$ > $HOME/before\r")
        .unwrap();
    let pid = fixture.wait_file("before");
    let owner = shell.ticket().unwrap().terminal_id;
    service.stop();
    status.wait_for("reconnecting", 1);
    view.keyboard
        .as_mut()
        .unwrap()
        .write_all(b"touch $HOME/replayed\r")
        .unwrap();
    service.restart();
    service.ready();
    let connected = status.wait_for("connected", 1);
    assert_eq!(connected["native_ready"], true);
    assert_eq!(shell.ticket().unwrap().terminal_id, owner);
    view.wait_text("\x1b[5n");
    view.keyboard
        .as_mut()
        .unwrap()
        .write_all(b"\x1b[0necho $$ > $HOME/after; exit\r")
        .unwrap();
    assert_eq!(fixture.wait_file("after"), pid);
    assert!(!fixture.home.path().join("replayed").exists());
    view.wait_exit();
    let ended = status.wait_for("ended", 1);
    assert_eq!(ended["message"], "Shell ended");
    assert_eq!(ended["close"], "finished");
    fixture.shell_settles(owner.as_str());
}

#[test]
fn desktop_shell_reconnects_without_replay_and_close_settles_its_jobs() {
    shell_reconnects_and_settles(false);
    shell_reconnects_and_settles(true);
}

fn shell_reconnects_and_settles(integrated: bool) {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let task = "task_5e55105e000040008000000000000005";
    fixture.shell_task(task);
    let shell = fixture.shell(task, "desktop-shell");
    let command = [
        "/bin/sh",
        "-c",
        "printf '%s\\n' \"$1\" >> \"$HOME/launches\"",
        "initial",
        "$(literal); spaced argument",
    ];
    let owner = shell.start(integrated.then(desktop_shell_bootstrap), &command);
    assert_eq!(
        fixture.wait_file("launches").trim(),
        "$(literal); spaced argument"
    );
    let mut viewer = shell.attach(&owner);
    viewer.input("export RETAINED=still-here; sleep 30 & printf 'job:%s\\n' $! > \"$HOME/job\"; printf 'state-ready\\n'\r");
    until_out(&mut viewer, "state-ready");
    viewer.input(
        "printf 'integration:%s\\n' \"${GHOSTTY_RESOURCES_DIR-unset}\" > \"$HOME/integration\"\r",
    );
    let integration = fixture.wait_file("integration");
    viewer.input("command -v lf > \"$HOME/lf-path\"; printf '%s\\n' \"$LF_TERMINAL_ID\" > \"$HOME/terminal-id\"\r");
    assert_eq!(
        fixture.wait_file("lf-path").trim(),
        env!("CARGO_BIN_EXE_lf")
    );
    assert!(fixture
        .wait_file("terminal-id")
        .trim()
        .ends_with(".desktop-shell"));
    if integrated {
        assert!(integration.contains("shell-resources"), "{integration}");
    } else {
        assert_eq!(integration.trim(), "integration:unset");
        assert!(!fixture.home.path().join("shell-resources").exists());
    }
    let job = fixture
        .wait_file("job")
        .trim()
        .strip_prefix("job:")
        .unwrap()
        .parse::<u32>()
        .unwrap();
    drop(viewer);
    // Nobody viewing it ends nothing.
    std::thread::sleep(Duration::from_secs(4));
    assert!(fixture.held_running(&owner));
    assert_eq!(shell.start(None, &command), owner);
    let mut returning = shell.attach(&owner);
    returning.input("printf 'value:%s\\n' \"$RETAINED\"\r");
    until_out(&mut returning, "value:still-here");
    assert_eq!(fixture.wait_file("launches").lines().count(), 1);
    shell.close();
    until_out(&mut returning, "Shell closed");
    assert_eq!(returning.until_close(), json!({"reason":"retired"}));
    fixture.held_ends(&owner);
    fixture.shell_settles(&owner);
    assert_shell_job_stopped(job);
    // After retirement, retries still name the original terminal and never replay argv.
    let checkout = fixture.repo.path();
    let retired = checkout.with_extension("retired");
    std::fs::rename(checkout, &retired).unwrap();
    let original = shell.start(None, &command);
    let ended = shell.ticket().unwrap_err();
    std::fs::rename(&retired, checkout).unwrap();
    assert_eq!(original, owner);
    let error = ended
        .downcast_ref::<loopflow_execution::engine::Error>()
        .unwrap();
    assert_eq!(error.code, loopflow_execution::engine::ErrorCode::NotFound);
    assert_eq!(error.data.as_ref().unwrap()["terminal_id"], owner);
    assert_eq!(fixture.wait_file("launches").lines().count(), 1);
}

#[test]
fn desktop_shell_repeated_lifecycles_leave_no_jobs() {
    let fixture = Fixture::new();
    let _server = fixture.machine_server();
    let task = "task_5e55105e000040008000000000000006";
    fixture.shell_task(task);
    for cycle in 0..3 {
        let id = format!("cycle-{cycle}");
        let shell = fixture.shell(task, &id);
        let _ = std::fs::remove_file(fixture.home.path().join("shell-pid"));
        let owner = shell.start(None, &[]);
        let mut viewer = shell.attach(&owner);
        viewer
            .input("sleep 30 & printf '%s\\n' $$ > \"$HOME/shell-pid\"; printf 'cycle-ready\\n'\r");
        until_out(&mut viewer, "cycle-ready");
        let pid = fixture
            .wait_file("shell-pid")
            .trim()
            .parse::<u32>()
            .unwrap();
        drop(viewer);
        shell.close();
        fixture.held_ends(&owner);
        fixture.shell_settles(&owner);
        let inventory = Command::new("ps")
            .args(["-axo", "pid=,stat="])
            .output()
            .unwrap();
        assert!(inventory.status.success());
        for row in String::from_utf8_lossy(&inventory.stdout).lines() {
            let mut fields = row.split_whitespace();
            let process = fields.next().unwrap().parse::<i32>().unwrap();
            let state = fields.next().unwrap();
            // SAFETY: getsid only inspects the enumerated PID; a raced exit is absent.
            let session = unsafe { libc::getsid(process) };
            assert!(
                session != pid as i32 || state.starts_with('Z'),
                "cycle {cycle} retained PTY process {process}"
            );
        }
        let settled: bool = fixture
            .sql()
            .query_row(
                "SELECT jobs_settled FROM desktop_shells WHERE substr(id,instr(id,'.')+1)=?1",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(settled, "cycle {cycle}");
    }
    let (total, settled): (u32, u32) = fixture
        .sql()
        .query_row(
            "SELECT count(*),sum(jobs_settled) FROM desktop_shells WHERE task_id=?1",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((total, settled), (3, 3));
}

#[path = "transport/ssh_shells.rs"]
mod ssh_shells;

// Server adapter proofs keep the existing owner/provider fixture and its
// protocol. The service must never become another execution authority.
struct ServerProof<'a> {
    remote_address: Option<std::net::SocketAddr>,
    fixture: &'a Fixture,
    child: Option<Child>,
    supervised: bool,
    executable: PathBuf,
}

impl<'a> ServerProof<'a> {
    fn new(fixture: &'a Fixture, supervised: bool) -> Self {
        // The server observes an installed Machine; startup creates no Work.
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(loopflow_execution::store::open_ephemeral_store(
                &loopflow_execution::store::StorageConfig::sqlite(
                    fixture.home.path().join("loopflow.db"),
                ),
            ))
            .unwrap();
        Self::uninitialized(fixture, supervised)
    }

    fn uninitialized(fixture: &'a Fixture, supervised: bool) -> Self {
        Self {
            fixture,
            child: None,
            supervised,
            remote_address: None,
            executable: env!("CARGO_BIN_EXE_lf").into(),
        }
    }

    fn start(fixture: &'a Fixture, supervised: bool) -> Self {
        let mut service = Self::new(fixture, supervised);
        if supervised {
            let mut child = Command::new("uv")
                .args([
                    "run",
                    "python",
                    "scripts/test_server_registration.py",
                    "--lf",
                    env!("CARGO_BIN_EXE_lf"),
                    "--home",
                ])
                .arg(fixture.home.path())
                .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
            let mut ready = String::new();
            BufReader::new(child.stdout.as_mut().unwrap())
                .read_line(&mut ready)
                .unwrap();
            service.executable = ready.trim().into();
            assert!(
                service.executable.is_file(),
                "Signed helper not ready: {ready}"
            );
            service.child = Some(child);
        } else {
            service.child = Some(service.launch());
        }
        let instance = service.ready();
        if supervised {
            // Concurrent Desktop/CLI setup must obtain the same installed helper.
            let results = std::thread::scope(|scope| {
                let ensure = || service.command(&["install", "server"]).output().unwrap();
                let first = scope.spawn(ensure);
                let second = scope.spawn(ensure);
                [first.join().unwrap(), second.join().unwrap()]
            });
            for result in results {
                assert!(
                    result.status.success(),
                    "{}",
                    String::from_utf8_lossy(&result.stderr)
                );
                let reading: Value = serde_json::from_slice(&result.stdout).unwrap();
                assert_eq!(
                    reading["instance"], instance,
                    "Setup must not replace a ready helper"
                );
            }
        }
        service
    }

    // Every part of the installed proof uses the executable being replaced,
    // including subprocesses that resolve the public lf entry through LF_BIN.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.fixture.command_from(&self.executable, args);
        command.env("LF_BIN", &self.executable);
        command
    }

    fn prepare_held_session(&self, task: Option<&str>) -> LfSessionId {
        let mut argv = vec!["-a", "claude", "resume", "--prepare", "--json"];
        if let Some(task) = task {
            argv.extend(["--task", task]);
        }
        let prepared = self.command(&argv).output().unwrap();
        assert!(prepared.status.success(), "{prepared:?}");
        let prepared: Value = serde_json::from_slice(&prepared.stdout).unwrap();
        prepared["id"].as_str().unwrap().into()
    }

    fn start_held_session(&self, session: &LfSessionId) -> String {
        let started = self
            .connect()
            .request(held_session_open(
                session,
                &uuid::Uuid::new_v4().to_string(),
            ))
            .unwrap();
        started.result["terminal_id"].as_str().unwrap().to_owned()
    }

    fn launch(&self) -> Child {
        let tailscale = self.fixture.home.path().join("bin/tailscale");
        let path = if tailscale.exists() {
            "/usr/bin:/bin".to_owned()
        } else {
            std::env::var("PATH").unwrap_or_default()
        };
        let mut command = self.command(&["server", "run"]);
        command.env_remove("SHELL");
        command
            .env("PATH", self.fixture.path_with_bin(&path))
            .env_remove("RUST_LOG")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn ready(&self) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Ok(connection) = loopflow_execution::machine::client::Connection::open_at(
                &self.fixture.endpoint("machine"),
            ) {
                if self.remote_address.is_none_or(|address| {
                    std::net::TcpStream::connect_timeout(&address, Duration::from_millis(100))
                        .is_ok()
                }) {
                    return connection.welcome().instance.clone();
                }
            }
            assert!(
                Instant::now() < deadline,
                "Server service did not become ready: {:?}",
                std::fs::read_to_string(self.fixture.home.path().join("installed-helper.log"))
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn restart(&mut self) {
        if self.supervised {
            let child = self.child.as_mut().unwrap();
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(b"replace\n")
                .unwrap();
            let mut ready = String::new();
            BufReader::new(child.stdout.as_mut().unwrap())
                .read_line(&mut ready)
                .unwrap();
            assert_eq!(ready.trim(), "replaced");
        } else {
            self.stop();
            self.child = Some(self.launch());
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            if !self.supervised {
                let _ = child.kill();
            }
            drop(child.stdin.take());
            let _ = child.wait();
        }
    }

    fn connect(&self) -> loopflow_execution::machine::client::Connection {
        let connection = loopflow_execution::machine::client::Connection::open_at(
            &self.fixture.endpoint("machine"),
        )
        .unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        connection
    }

    fn request(&self, operation: Value) -> Value {
        self.connect()
            .request(
                serde_json::from_value::<loopflow::server::wire::Operation>(operation).unwrap(),
            )
            .unwrap()
            .result
    }

    fn mobile_status(&self) -> Value {
        self.request(json!({"kind":"server.mobile.status"}))
    }

    fn wait_for_mobile(&self, description: &str, reached: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let status = self.mobile_status();
            if reached(&status) {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "Expected {description}, last mobile status {status}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn configure_remote(&self, configuration: Value) -> Value {
        self.request(json!({"kind":"server.mobile.configure","configuration":configuration}))
            ["configuration"]
            .clone()
    }
}

impl Drop for ServerProof<'_> {
    fn drop(&mut self) {
        self.stop();
    }
}

struct ConnectionStatus {
    path: PathBuf,
    listener: UnixListener,
    state: std::cell::RefCell<ConnectionStatusState>,
}

#[derive(Default)]
struct ConnectionStatusState {
    socket: Option<UnixStream>,
    received: Vec<u8>,
    reading: Option<Value>,
}

impl ConnectionStatus {
    fn new(path: PathBuf) -> Self {
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self {
            path,
            listener,
            state: Default::default(),
        }
    }

    fn reading(&self) -> Option<Value> {
        let mut state = self.state.borrow_mut();
        if state.socket.is_none() {
            if let Ok((stream, _)) = self.listener.accept() {
                stream.set_nonblocking(true).unwrap();
                state.socket = Some(stream);
            }
        }
        let mut bytes = [0; 8192];
        while let Some(socket) = &mut state.socket {
            match socket.read(&mut bytes) {
                Ok(0) => {
                    state.socket = None;
                    break;
                }
                Ok(n) => state.received.extend_from_slice(&bytes[..n]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("status: {error}"),
            }
        }
        while let Some(end) = state.received.iter().position(|b| *b == b'\n') {
            let line: Vec<_> = state.received.drain(..=end).collect();
            state.reading = Some(serde_json::from_slice(&line).unwrap());
        }
        state.reading.clone()
    }

    fn wait_for(&self, state: &str, generation: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match self.reading() {
                Some(reading)
                    if reading["state"] == state
                        && reading["generation"].as_u64().unwrap() >= generation =>
                {
                    return reading
                }
                reading => assert!(
                    Instant::now() < deadline,
                    "Expected {state}, got {reading:?}"
                ),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn custom_home_ensure_starts_replaces_and_exits_on_home_removal() {
    let fixture = Fixture::new();
    let home = fixture.home.path().canonicalize().unwrap();
    let binaries = tempfile::Builder::new()
        .prefix("lf-bins")
        .tempdir_in("/tmp")
        .unwrap();
    let lf_a = binaries.path().join("lf-a");
    let lf_b = binaries.path().join("lf-b");
    std::fs::copy(env!("CARGO_BIN_EXE_lf"), &lf_a).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_lf"), &lf_b).unwrap();
    #[cfg(target_os = "macos")]
    {
        let signed = Command::new("codesign")
            .args([
                "--force",
                "--sign",
                "-",
                "--identifier",
                "com.loopflow.test.replacement-b",
            ])
            .arg(&lf_b)
            .output()
            .unwrap();
        assert!(
            signed.status.success(),
            "codesign lf-b: {}",
            String::from_utf8_lossy(&signed.stderr)
        );
    }
    #[cfg(target_os = "linux")]
    {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&lf_b)
            .unwrap();
        file.write_all(b"\n# second build\n").unwrap();
    }
    let sha_a = loopflow_execution::installation::ArtifactIdentity::capture(
        loopflow_execution::installation::ArtifactRole::Cli,
        &lf_a,
    )
    .unwrap()
    .sha256;
    let sha_b = loopflow_execution::installation::ArtifactIdentity::capture(
        loopflow_execution::installation::ArtifactRole::Cli,
        &lf_b,
    )
    .unwrap()
    .sha256;
    assert_ne!(
        sha_a, sha_b,
        "replacement binary must have a distinct digest"
    );

    // Ensure cleanup if an assertion fails before home removal.
    struct RemoveHome(PathBuf);
    impl Drop for RemoveHome {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = RemoveHome(home.clone());

    let ensure_with = |binary: &Path| {
        let mut command = fixture.command_from(binary, &["install", "server"]);
        command.env("LF_BIN", binary);
        command.output().unwrap()
    };

    // Concurrent custom-home ensure calls start one detached server with no OS registration.
    let results = std::thread::scope(|scope| {
        let first = scope.spawn(|| ensure_with(&lf_a));
        let second = scope.spawn(|| ensure_with(&lf_a));
        [first.join().unwrap(), second.join().unwrap()]
    });
    let readings = results.map(|result| {
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    });
    assert_eq!(readings[0]["ready"], true);
    assert_eq!(readings[0]["executable_sha256"], sha_a);
    assert_eq!(readings[0]["instance"], readings[1]["instance"]);
    let first_instance = readings[0]["instance"].as_str().unwrap().to_owned();
    assert!(!home.join("server.plist").exists());
    #[cfg(target_os = "macos")]
    {
        let digest = hex::encode(Sha256::digest(home.as_os_str().as_encoded_bytes()));
        // SAFETY: geteuid has no preconditions.
        let euid = unsafe { libc::geteuid() };
        let target = format!("gui/{euid}/com.loopflow.server.{}", &digest[..16]);
        assert!(
            !Command::new("/bin/launchctl")
                .args(["print", &target])
                .output()
                .unwrap()
                .status
                .success(),
            "custom home must not register a launchd job ({target})"
        );
    }

    // Replacing with a different build retires the detached server cleanly.
    let replaced = ensure_with(&lf_b);
    assert!(
        replaced.status.success(),
        "{}",
        String::from_utf8_lossy(&replaced.stderr)
    );
    let second: Value = serde_json::from_slice(&replaced.stdout).unwrap();
    assert_eq!(second["ready"], true);
    assert_eq!(second["executable_sha256"], sha_b);
    assert_ne!(second["instance"].as_str().unwrap(), first_instance);

    // Deleting the custom home makes its detached server exit on its own.
    // Retry on ENOTEMPTY if SQLite creates a -wal/-shm file mid-removal.
    let lock_path = fixture.endpoint("machine").with_extension("lock");
    for attempt in 0..10 {
        match std::fs::remove_dir_all(&home) {
            Ok(()) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty && attempt < 9 => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => panic!("remove_dir_all({}): {error}", home.display()),
        }
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(lock) = std::fs::File::open(&lock_path) {
            if fs2::FileExt::try_lock_exclusive(&lock).is_ok() {
                let _ = fs2::FileExt::unlock(&lock);
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "detached custom-home server did not exit after home removal"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn server_status_does_not_install_or_create_work() {
    let fixture = Fixture::uninitialized();
    let result = fixture.command(&["server", "status"]).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let status: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(status["ready"], false);
    assert!(status["instance"].is_null());
    assert_eq!(status["work"], json!({"state":"unknown","error":null}));
    assert!(!fixture.endpoint("machine").exists());
    assert!(!fixture.home.path().join("server.plist").exists());
    assert!(!fixture.home.path().join("loopflow.db").exists());
}

#[test]
fn work_readiness_on_an_uninitialized_machine_does_not_create_work() {
    let fixture = Fixture::uninitialized();
    let mut server = ServerProof::uninitialized(&fixture, false);
    server.child = Some(server.launch());
    let instance = server.ready();
    let output = server.command(&["server", "status"]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let cli: Value = serde_json::from_slice(&output.stdout).unwrap();
    let served = server.request(json!({"kind":"server.status"}));
    for status in [cli, served] {
        assert_eq!(status["instance"], instance);
        assert_eq!(status["ready"], true, "{status}");
        assert_eq!(status["work"], json!({"state":"ready","error":null}));
    }
    assert!(!fixture.home.path().join("loopflow.db").exists());
}

fn mobile_host(fixture: &Fixture, status: &Value, pem: String) -> tailscale::Daemon {
    fixture.named_provider(
        "tailscale",
        "#!/bin/sh\necho called >> \"$HOME/tailscale-invocations\"\nexit 1\n",
    );
    tailscale::Daemon::start(fixture.home.path(), status, pem)
}

#[test]
fn server_mobile_changes_preserve_local_connections_and_saved_disable() {
    use tailscale::text;
    use tokio_tungstenite::tungstenite::Message;
    let fixture = Fixture::new();
    let certificate =
        rcgen::generate_simple_self_signed(vec!["fixture.tail.ts.net".into()]).unwrap();
    let pem = certificate.cert.pem();
    let mut status = tailscale::status(1);
    status["Self"]["TailscaleIPs"] = json!(["127.0.0.1", "2001:db8::1"]);
    let daemon = mobile_host(
        &fixture,
        &status,
        format!("{}{pem}", certificate.signing_key.serialize_pem()),
    );
    let mut service = ServerProof::start(&fixture, false);
    let instance = service.ready();
    let roadmap = json!({"kind":"work.ls","root":null,"depth":null,"include_ended":true});
    let mut watch = service.connect();
    let watched = watch
        .subscribe(
            serde_json::from_value::<loopflow::lf::commands::read::Read>(roadmap.clone()).unwrap(),
        )
        .unwrap();
    let initial = watch.reading(&watched).unwrap().expect("a reading");
    assert!(initial["unavailable"].is_null(), "{initial}");
    let proposed = tailscale::approval(0);
    // Delay the external certificate response so the caller can disconnect
    // after admission, before setup finishes. Closing before admission would
    // merely drop an unauthenticated request, not lose an admitted result.
    daemon.hold_certificate.send_replace(true);
    let mut abandoned = service.connect();
    abandoned
        .send(
            serde_json::from_value::<loopflow::server::wire::Operation>(
                json!({"kind":"server.mobile.configure","configuration":proposed}),
            )
            .unwrap(),
        )
        .unwrap();
    daemon.wait_for("/localapi/v0/cert/fixture.tail.ts.net?type=pair&min_validity=24h");
    assert_eq!(service.mobile_status()["ready"], false);
    drop(abandoned);
    daemon.hold_certificate.send_replace(false);
    let ready = service.wait_for_mobile("setup after the caller disconnected", |s| {
        s["ready"] == true
    });
    assert!(ready["error"].is_null());
    let config = ready["configuration"].clone();
    let saved = fixture.home.path().join("mobile.yaml");
    let persisted: Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    assert_eq!(persisted, config);
    let port = reqwest::Url::parse(config["endpoint"].as_str().expect("enabled endpoint"))
        .unwrap()
        .port()
        .unwrap();
    let connect = |path: &str| tailscale::connect(port, &pem, path);
    let remote_watch = |reader: &mut tokio_tungstenite::tungstenite::WebSocket<_>| {
        reader
            .send(Message::Text(
                json!({"type":"hello","revision":loopflow::server::wire::REVISION,"min_revision":loopflow::server::wire::MIN_REVISION,"client":{
                    "kind":"test","platform":"test","name":"proof","version":"0"}})
                .to_string()
                .into(),
            ))
            .unwrap();
        let welcome = text(reader);
        assert_eq!(welcome["type"], "welcome");
        assert!(welcome["machine"]["id"].is_string(), "{welcome}");
        reader
            .send(Message::Text(
                json!({"type":"subscribe","id":"remote-watch","operation":roadmap})
                    .to_string()
                    .into(),
            ))
            .unwrap();
        assert_eq!(text(reader)["result"], Value::Null);
        assert_eq!(text(reader)["type"], "reading");
    };
    let closed = |reader: &mut tokio_tungstenite::tungstenite::WebSocket<_>| loop {
        match reader.read() {
            Err(tokio_tungstenite::tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                panic!("phone remained connected: {error}")
            }
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
    };
    let mut reader = connect("/v1/machine").unwrap();
    remote_watch(&mut reader);
    assert_eq!(service.configure_remote(config.clone()), config);
    service.configure_remote(Value::Null);
    closed(&mut reader);
    let off = service.mobile_status();
    assert_eq!(off["ready"], false);
    assert_eq!(off["configuration"]["enabled"], false);
    watch.checkpoint(&watched, 9).unwrap();
    while watch.reading(&watched).unwrap().expect("a reading")["answers"] != 9 {}

    assert_eq!(
        service.ready(),
        instance,
        "Setup must not restart the local service"
    );
    service.configure_remote(config.clone());
    let mut reader = connect("/v1/machine").unwrap();
    remote_watch(&mut reader);
    daemon.wait_for("/localapi/v0/status?peers=false");
    daemon.wait_for("/localapi/v0/status?peers=false");
    daemon.status.send_replace(tailscale::status(2));
    // An account switch closes a phone that is already reading.
    closed(&mut reader);
    watch.checkpoint(&watched, 10).unwrap();
    while watch.reading(&watched).unwrap().expect("a reading")["answers"] != 10 {}

    assert_eq!(service.ready(), instance);
    let unavailable = service.wait_for_mobile("owner change", |s| s["error"].is_string());
    assert_eq!(unavailable["ready"], false);
    assert_eq!(unavailable["configuration"]["enabled"], true);
    assert!(unavailable["error"]
        .as_str()
        .unwrap()
        .contains("Tailscale account changed"));
    drop(daemon);
    std::fs::remove_file(fixture.home.path().join("tailscaled.sock")).unwrap();
    // Let restoration observe a stopped daemon, then bring back the same owner.
    service.wait_for_mobile("stopped daemon", |s| s["error"] != unavailable["error"]);
    let replacement = mobile_host(
        &fixture,
        &status,
        format!("{}{pem}", certificate.signing_key.serialize_pem()),
    );
    // The original saved approval recovers automatically; the caller does not
    // need to turn access on again after a transient Tailscale outage.
    service.wait_for_mobile("recovery on the approved account", |s| s["ready"] == true);
    let mut recovered = connect("/v1/machine").unwrap();
    remote_watch(&mut recovered);
    replacement
        .status
        .send_replace(json!({"BackendState":"NeedsLogin"}));
    closed(&mut recovered);
    assert_eq!(service.ready(), instance);
    replacement.status.send_replace(status);
    service.restart();
    service.ready();
    service.wait_for_mobile("saved listener after restart", |s| s["ready"] == true);
    assert!(connect("/v1/machine").is_ok());
    // Foreign device identity is rejected even with a valid HTTPS connection.
    replacement
        .peer
        .send_replace(json!({"Node":{"StableID":"foreign","User":2},"UserProfile":{"ID":2}}));
    assert!(connect("/v1/machine").is_err());
    service.configure_remote(Value::Null);
    service.restart();
    service.ready();
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    // A saved approval does not migrate to a new Tailscale owner after restart.
    service.configure_remote(config.clone());
    replacement.status.send_replace(tailscale::status(2));
    service.restart();
    service.ready();
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    let mobile = service.wait_for_mobile("saved approval refused after owner change", |s| {
        s["error"]
            .as_str()
            .is_some_and(|error| error.contains("Tailscale account changed"))
    });
    assert_eq!(mobile["ready"], false);
    assert_eq!(mobile["configuration"]["owner"]["user"], 1);
    drop(service);
    let offline = fixture
        .command(&["server", "mobile", "--status"])
        .output()
        .unwrap();
    assert!(offline.status.success());
    let offline: Value = serde_json::from_slice(&offline.stdout).unwrap();
    assert_eq!(offline["configuration"]["enabled"], true);
    assert_eq!(offline["ready"], false);
    assert!(offline["error"].is_string());
    assert!(fixture
        .command(&["server", "mobile", "--off"])
        .output()
        .unwrap()
        .status
        .success());
    let persisted: Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(saved).unwrap()).unwrap();
    let mut disabled = config;
    disabled["enabled"] = json!(false);
    assert_eq!(persisted, disabled);
    let off = fixture
        .command(&["server", "mobile", "--status"])
        .output()
        .unwrap();
    assert!(off.status.success());
    assert!(serde_json::from_slice::<Value>(&off.stdout).unwrap()["error"].is_null());
    assert!(!fixture.home.path().join("server.plist").exists());
    assert!(!fixture.home.path().join("tailscale-invocations").exists());
}

#[test]
fn server_mobile_setup_repairs_obsolete_settings_and_occupied_ports() {
    let fixture = Fixture::new();
    let certificate =
        rcgen::generate_simple_self_signed(vec!["fixture.tail.ts.net".into()]).unwrap();
    let status = tailscale::status(1);
    let daemon = mobile_host(
        &fixture,
        &status,
        format!(
            "{}{}",
            certificate.signing_key.serialize_pem(),
            certificate.cert.pem()
        ),
    );
    let saved = fixture.home.path().join("mobile.yaml");
    let preferences = fixture.home.path().join("config.yaml");
    let unrelated = "agent: claude\n";
    std::fs::write(&preferences, unrelated).unwrap();
    let settings = json!({"enabled":true,"endpoint":"https://obsolete.tail.ts.net:8443"});
    std::fs::write(&saved, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
    let service = ServerProof::start(&fixture, false);
    let instance = service.ready();
    let initial = service.mobile_status();
    assert_eq!(initial["ready"], false);
    assert!(initial["error"].is_string());
    let setup = || {
        let output = fixture
            .command(&["server", "mobile"])
            .env(
                "PATH",
                format!(
                    "{}:/usr/bin:/bin",
                    fixture.home.path().join("bin").display()
                ),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    daemon.hold_certificate.send_replace(true);
    let pending = fixture
        .command(&["server", "mobile"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    daemon.wait_for("/localapi/v0/cert/fixture.tail.ts.net?type=pair&min_validity=24h");
    let off = fixture
        .command(&["server", "mobile", "--off"])
        .output()
        .unwrap();
    assert!(
        off.status.success(),
        "{}",
        String::from_utf8_lossy(&off.stderr)
    );
    let cancelled = pending.wait_with_output().unwrap();
    assert!(!cancelled.status.success());
    assert!(String::from_utf8_lossy(&cancelled.stderr).contains("superseded"));
    assert_eq!(service.mobile_status()["ready"], false);
    daemon.hold_certificate.send_replace(false);
    let first = setup();
    assert_eq!(service.ready(), instance);
    assert_eq!(first["owner"], json!({"node":"node1","user":1}));
    let persisted: Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    assert_eq!(persisted, first);
    assert_eq!(std::fs::read_to_string(&preferences).unwrap(), unrelated);
    let machine = service.connect().welcome().machine.clone();
    assert!(
        machine.as_ref().is_some_and(|m| m["id"].is_string()),
        "{machine:?}"
    );

    let port = reqwest::Url::parse(first["endpoint"].as_str().unwrap())
        .unwrap()
        .port()
        .unwrap();
    drop(service);
    let occupied = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let service = ServerProof::start(&fixture, false);
    let instance = service.ready();
    let mobile = service.wait_for_mobile("occupied port", |s| {
        s["error"]
            .as_str()
            .is_some_and(|error| error.contains("Could not listen"))
    });
    assert_eq!(mobile["ready"], false);
    assert_eq!(
        mobile["configuration"], first,
        "Restoration must keep the saved address"
    );
    let repaired = setup();
    assert_ne!(repaired["endpoint"], first["endpoint"]);
    assert_eq!(repaired["owner"], first["owner"]);
    assert_eq!(service.ready(), instance);
    let ready = service.mobile_status();
    assert_eq!(ready["ready"], true);
    assert_eq!(ready["configuration"], repaired);
    let persisted: Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    assert_eq!(persisted, repaired);
    let repaired_port = reqwest::Url::parse(repaired["endpoint"].as_str().unwrap())
        .unwrap()
        .port()
        .unwrap();
    let address = ("127.0.0.1", repaired_port);
    assert_eq!(
        std::net::TcpListener::bind(address).unwrap_err().kind(),
        std::io::ErrorKind::AddrInUse
    );
    service.configure_remote(Value::Null);
    let _released = std::net::TcpListener::bind(address)
        .expect("disable releases the mobile listener before replying");
    drop(occupied);

    drop(service);
    std::fs::write(&saved, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
    let off = fixture
        .command(&["server", "mobile", "--off"])
        .output()
        .unwrap();
    assert!(
        off.status.success(),
        "{}",
        String::from_utf8_lossy(&off.stderr)
    );
    let persisted: Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    assert_eq!(
        persisted,
        json!({}),
        "Offline disable clears obsolete mobile settings"
    );
    assert!(!fixture.home.path().join("server.plist").exists());

    assert_eq!(std::fs::read_to_string(preferences).unwrap(), unrelated);
    // A damaged file stays available for inspection.
    let invalid = "enabled: [unfinished";
    std::fs::write(&saved, invalid).unwrap();
    let off = fixture
        .command(&["server", "mobile", "--off"])
        .output()
        .unwrap();
    assert!(!off.status.success());
    assert_eq!(std::fs::read_to_string(saved).unwrap(), invalid);
}

#[test]
fn server_startup_cancels_its_pending_installer_when_pane_closes() {
    let fixture = Fixture::new();
    let directory = fixture.home.path().join("native-pane");
    std::fs::create_dir(&directory).unwrap();
    let installer = fixture.home.path().join("installer");
    std::fs::write(
        &installer,
        "#!/bin/sh\nprintf '%s' \"$$\" > \"$HOME/installer-pid\"\nexec sleep 60\n",
    )
    .unwrap();
    std::fs::set_permissions(&installer, std::fs::Permissions::from_mode(0o755)).unwrap();
    let terminal = uuid::Uuid::new_v4().to_string();
    let mut command = fixture.command(&[
        "session",
        "resume",
        "--terminal",
        &terminal,
        "--session",
        "session_5e55105e000040008000000000000009",
    ]);
    command
        .env("LF_BIN", &installer)
        .env("LF_SERVER", "1")
        .env("LF_SERVER_STATUS", directory.join("status.sock"));
    let mut relay = Terminal::stream(command);
    let pid = fixture.wait_file("installer-pid").parse::<i32>().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
    assert!(relay.wait_exit().success());
    // SAFETY: signal zero only inspects the fixture's recorded installer PID.
    let rc = unsafe { libc::kill(pid, 0) };
    assert_eq!(rc, -1, "cancelled setup must be reaped");
}

/// Ends a process the test cannot otherwise reach, including on panic.
struct KillOnDrop(libc::pid_t);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        // SAFETY: the pid was read from this test's own agent or holder.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

fn alive(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn command_line(pid: libc::pid_t) -> (libc::pid_t, String) {
    let output = Command::new("ps")
        .args(["-o", "ppid=,command=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let line = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let (parent, command) = line.split_once(' ').unwrap_or((&line, ""));
    (
        parent.trim().parse().unwrap_or(0),
        command.trim().to_owned(),
    )
}

/// Desktop's viewer can disappear with a draft still in the provider's editor.
/// Reopening and Refresh add views beside any other; none replaces that
/// provider, accepted input or another view.
#[test]
fn desktop_crash_reopen_keeps_draft_and_submits_new_input_once() {
    let fixture = Fixture::new();
    let service = ServerProof::start(&fixture, false);
    let path = fixture.provider(
        r#"#!/bin/bash
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
stty -echo -icanon min 1 < /dev/tty
printf '%s:%s:%s\n' "$$" "$LF_CAPTURE_KEY" "$*" >> "$HOME/launches"
printf 'editor-ready\r\n'
draft=
while IFS= read -r -n 1 char < /dev/tty; do
    if [ -z "$char" ]; then
        printf '%s\n' "$draft" >> "$HOME/answers"
        printf 'received:%s\r\n' "$draft"
        draft=
    else
        draft="$draft$char"
        printf 'draft:%s\r\n' "$draft"
    fi
done
"#,
    );
    let mut launch = fixture.command(&["-a", "claude", "resume"]);
    launch.env("PATH", &path);
    let mut first = Terminal::spawn(launch);
    let launched = fixture.launches(1).pop().unwrap();
    let provider: libc::pid_t = launched.split(':').next().unwrap().parse().unwrap();
    let provider_guard = KillOnDrop(provider);
    let session = session_of(&fixture.sql(), &launched);
    let held = fixture.terminal_of(&session);
    let agent: String = fixture
        .sql()
        .query_row(
            "SELECT agent_process_id FROM agent_sessions WHERE id=?1",
            [&session],
            |row| row.get(0),
        )
        .unwrap();
    first.wait_text("editor-ready");
    first
        .child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"unsent-")
        .unwrap();
    first.wait_text("draft:unsent-");
    first.stop();

    let open = |name: &str| {
        let status = ConnectionStatus::new(fixture.home.path().join(name));
        let mut command = service.command(&["session", "resume", &session]);
        command
            .env("PATH", &path)
            .env("LF_SERVER", "1")
            .env("LF_SERVER_STATUS", &status.path);
        let mut view = Terminal::spawn(command);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let reading = status.reading();
            if reading.as_ref().is_some_and(|reading| {
                reading["state"] == "connected" && reading["native_ready"] == true
            }) {
                break;
            }
            view.assert_viewing("the Desktop recovery viewer");
            assert!(Instant::now() < deadline, "not ready: {reading:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        (view, status)
    };
    let type_into = |view: &mut Terminal, text: &str| {
        view.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    };
    let (mut reopened, status) = open("reopened.sock");
    type_into(&mut reopened, "draft\n");
    reopened.wait_text("received:unsent-draft");
    // Another view joins; both type into the same provider.
    let mut visitor = service.command(&["session", "resume", &session]);
    visitor.env("PATH", &path);
    let mut visitor = Terminal::spawn(visitor);
    visitor.wait_text("received:unsent-draft");
    type_into(&mut visitor, "other-viewer\n");
    reopened.wait_text("received:other-viewer");
    type_into(&mut reopened, "from-desktop\n");
    visitor.wait_text("received:from-desktop");
    reopened.assert_viewing("the Desktop view beside another");
    assert_eq!(status.reading().unwrap()["state"], "connected");
    reopened.stop();
    drop(status);
    // Refresh displays the same provider beside the other view.
    let (mut refreshed, _status) = open("refreshed.sock");
    type_into(&mut visitor, "still-elsewhere\n");
    refreshed.wait_text("received:still-elsewhere");
    visitor.assert_viewing("the other view after Desktop Refresh");
    type_into(&mut refreshed, "after-refresh\n");
    visitor.wait_text("received:after-refresh");
    // The other view detaches; Desktop keeps typing.
    type_into(&mut visitor, "\x1d");
    assert!(visitor.wait_exit().success());
    type_into(&mut refreshed, "after-visitor\n");
    refreshed.wait_text("received:after-visitor");
    assert_eq!(
        fixture.wait_file("answers"),
        "unsent-draft\nother-viewer\nfrom-desktop\nstill-elsewhere\nafter-refresh\nafter-visitor\n"
    );
    assert_eq!(fixture.launches(1), vec![launched.clone()]);
    assert_eq!(session_of(&fixture.sql(), &launched), session);
    assert_eq!(fixture.terminal_of(&session), held);
    let current_agent: String = fixture
        .sql()
        .query_row(
            "SELECT agent_process_id FROM agent_sessions WHERE id=?1",
            [&session],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(current_agent, agent);
    assert!(alive(provider));
    refreshed.stop();
    drop(provider_guard);
    fixture.held_ends(&held);
}

#[test]
fn a_resumed_relay_keeps_focus_across_server_restarts() {
    let fixture = Fixture::new();
    let mut service = ServerProof::start(&fixture, false);
    let path = fixture.provider(
        r#"#!/bin/bash
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
printf '%s' "${LF_RELAY_FOCUSED+present}" > "$HOME/provider-focus"
stty raw -echo < /dev/tty
printf '%s:%s:%s\n' "$$" "$LF_CAPTURE_KEY" "$*" >> "$HOME/launches"
for marker in blurred typed; do
    IFS= read -r -d R answer < /dev/tty
    printf 'observed-%s' "$marker"
done
read -r answer < /dev/tty
"#,
    );
    let mut launch = fixture.command(&["-a", "claude", "resume"]);
    launch.env("PATH", &path).env("LF_RELAY_FOCUSED", "0");
    let mut first = Terminal::spawn_with_placement(launch, Some(true));
    let launched = fixture.launches(1).pop().unwrap();
    let provider: libc::pid_t = launched.split(':').next().unwrap().parse().unwrap();
    let provider_guard = KillOnDrop(provider);
    let session = session_of(&fixture.sql(), &launched);
    let held = fixture.terminal_of(&session);
    assert_eq!(
        std::fs::read(fixture.home.path().join("provider-focus")).unwrap(),
        b""
    );
    // Wait until the launching relay has attached so the server has finished
    // hosting the held terminal before `wide_view` connects to `held.sock`.
    first.wait_text("\x1b[?1004h");
    first.stop();

    let wide_view = || fixture.held_attach(&held, json!({"kind":"attach","cols":120,"rows":40}));
    let owner = |cols: u64| {
        let (socket, _) = fixture.held_entrance(&held);
        let mut probe = Viewer::new(socket);
        probe.request(json!({"kind":"attach","focused":false,"cols":40,"rows":20}));
        let reply = probe.until_reply();
        probe.accept(&reply);
        let items = probe.until_event("owner");
        assert_eq!(events(&items, "resize")[0]["cols"], cols);
        reply["owner"].as_str().unwrap().to_owned()
    };
    let mut wide = wide_view();
    let mut regular = service.command(&["session", "resume", &session]);
    regular.env("PATH", &path);
    let mut regular = Terminal::spawn_with_placement(regular, Some(true));
    regular.wait_text("\x1b[?1004h");
    let regular_id = owner(80);
    assert_ne!(regular_id, wide.id);
    until_owner(&mut wide, &regular_id);
    regular.stop();
    let wide_id = wide.id.clone();
    until_owner(&mut wide, &wide_id);

    let mut piped = service.command(&["session", "resume", &session]);
    piped.env("PATH", &path);
    let mut piped = Terminal::spawn(piped);
    piped.wait_text("\x1b[?1004h");
    assert_eq!(owner(120), wide.id);
    piped.stop();

    let mut passive = service.command(&["session", "resume", &session, "--unfocused"]);
    passive.env("PATH", &path);
    let mut passive = Terminal::spawn_with_placement(passive, Some(true));
    passive.wait_text("\x1b[?1004h");
    assert_eq!(owner(120), wide.id);
    passive.stop();

    let status = ConnectionStatus::new(fixture.home.path().join("connection.sock"));
    let mut command = service.command(&["session", "resume", &session]);
    command
        .env("PATH", &path)
        .env("LF_RELAY_FOCUSED", "0")
        .env("LF_SERVER", "1")
        .env("LF_SERVER_STATUS", &status.path);
    let mut view = Terminal::spawn_with_placement(command, Some(true));
    let ready = |after: u64| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let reading = status.reading();
            if reading.as_ref().is_some_and(|reading| {
                reading["state"] == "connected"
                    && reading["native_ready"] == true
                    && reading["generation"].as_u64().unwrap() > after
            }) {
                return reading.unwrap()["generation"].as_u64().unwrap();
            }
            assert!(Instant::now() < deadline, "not ready: {reading:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let mut generation = ready(0);
    fixture.wait_for_placement(&session, "desktop-shell");
    assert_eq!(owner(120), wide.id);
    for (keys, marker, focused) in [
        (b"x\x1b[O\x1b[1;1R".as_slice(), "observed-blurred", false),
        (b"yR".as_slice(), "observed-typed", true),
    ] {
        view.keyboard.as_mut().unwrap().write_all(keys).unwrap();
        view.wait_text(marker);
        service.stop();
        status.wait_for("reconnecting", generation + 1);
        // The Session's attach write can replace the viewer's placement with
        // the held terminal ID. Replayed readiness must record the pane again.
        fixture
            .sql()
            .execute(
                "UPDATE agent_sessions SET attached_terminal_id=?2 WHERE id=?1",
                rusqlite::params![session, held],
            )
            .unwrap();
        // Give the new server a sizing view before allowing the relay to reconnect.
        let pid = view.child.id() as libc::pid_t;
        // SAFETY: this fixture owns the live viewer process.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
        service.child = Some(service.launch());
        service.ready();
        wide = wide_view();
        // SAFETY: resume the same viewer after its replacement peer is attached.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);
        generation = ready(generation);
        fixture.wait_for_placement(&session, "desktop-shell");
        assert_eq!(owner(if focused { 80 } else { 120 }) != wide.id, focused);
        if !focused {
            view.wait_text("\x1b[5n");
            view.keyboard
                .as_mut()
                .unwrap()
                .write_all(b"\x1b[0n")
                .unwrap();
        }
    }
    view.stop();
    drop(provider_guard);
    fixture.held_ends(&held);
}

/// A managed launch refused for a stopped server started no provider, so the
/// next launch starts that conversation fresh instead of resuming one that
/// never ran (real Claude answers `--resume` with "No conversation found").
/// The refused launch is piped, so it runs unheld and checks the server
/// before its provider starts.
#[test]
fn a_launch_refused_for_a_stopped_server_leaves_nothing_to_resume() {
    let fixture = Fixture::new();
    let path = fixture.waiting_provider();
    // The selected installation's `lf install server` reaches no supervisor.
    let refusing = fixture.home.path().join("lf-refusing-install");
    std::fs::write(
        &refusing,
        format!(
            "#!/bin/sh\nif [ \"$1 $2\" = \"install server\" ]; then exit 1; fi\nexec {} \"$@\"\n",
            env!("CARGO_BIN_EXE_lf")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&refusing, std::fs::Permissions::from_mode(0o755)).unwrap();
    let refused = fixture
        .command(&["-a", "claude", "resume"])
        .env("PATH", &path)
        .env("LF_BIN", &refusing)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains("Loopflow server is not running"),
        "{stderr}"
    );

    let _service = ServerProof::start(&fixture, false);
    fixture.resume_starts_a_new_thread(&path, 1);
}

/// A launch that could not find the provider's CLI named a Claude conversation
/// that Claude never wrote. The next launch starts it fresh; `--resume` on that
/// name answers "No conversation found" and the conversation never opens.
/// Started by `lf open`, the launcher's error answers the opening and the log keeps it.
#[test]
fn a_launch_that_found_no_provider_leaves_nothing_to_resume() {
    let fixture = Fixture::new();
    // lf appends its tool directories to any PATH, so a Claude Code installed
    // in one of the system's is found and nothing here is missing.
    let bare = "/usr/bin:/bin:/usr/sbin:/sbin";
    let server_path = fixture.path_with_bin(&std::env::var("PATH").unwrap_or_default());
    let searched = loopflow_execution::os_process::tool_path(&server_path, fixture.home.path());
    if let Some(found) = searched
        .split(':')
        .map(|dir| Path::new(dir).join("claude"))
        .find(|claude| claude.exists())
    {
        eprintln!("skipped: this Machine has {}", found.display());
        return;
    }
    let _service = ServerProof::start(&fixture, false);
    let missing = fixture
        .command(&["-a", "claude", "resume"])
        .env("PATH", bare)
        .env("LF_OPEN_RECEIPT", fixture.home.path().join("receipt"))
        .env_remove("RUST_LOG")
        .output()
        .unwrap();
    // The start failed before the CLI attached to any terminal.
    let shown = String::from_utf8_lossy(&missing.stderr);
    assert_eq!(
        shown.matches("'claude' is not installed").count(),
        1,
        "{missing:?}"
    );
    assert!(missing.stdout.is_empty(), "{missing:?}");
    let live: i64 = fixture
        .sql()
        .query_row(
            "SELECT count(*) FROM held_terminals WHERE ended_at IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(live, 0);
    let log = std::fs::read_to_string(fixture.home.path().join("logs/lf.log")).unwrap();
    assert!(log.contains("'claude' is not installed"), "{log}");
    // The launcher answered the opening with its own error, before the pane's status line.
    let reason = std::fs::read_to_string(fixture.home.path().join("receipt")).unwrap();
    assert!(reason.starts_with("'claude' is not installed"), "{reason}");
    assert!(!reason.contains("status"), "{reason}");

    let path = fixture.waiting_provider();
    fixture.resume_starts_a_new_thread(&path, 1);
}

/// A provider that started and exited before saving anything (a failed
/// login, a trust prompt refused, a crash, Ctrl+C before typing) leaves a
/// recorded thread with no transcript. The next launch starts it fresh with
/// `--session-id`; `--resume` would answer "No conversation found".
#[test]
fn a_provider_that_exits_before_saving_starts_fresh_next_time() {
    let fixture = Fixture::new();
    let _service = ServerProof::start(&fixture, false);
    let path = fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
printf '%s:%s:%s\n' "$$" "$LF_CAPTURE_KEY" "$*" >> "$HOME/launches"
if [ ! -e "$HOME/exited" ]; then : > "$HOME/exited"; exit 1; fi
stty -echo < /dev/tty
printf 'ready for %s\r\n' "$*"
read -r answer < /dev/tty
"#,
    );
    let exited = fixture
        .command(&["-a", "claude", "resume"])
        .env("PATH", &path)
        .output()
        .unwrap();
    let first = fixture.launches(1).pop().unwrap();
    assert!(first.contains("--session-id "), "{first} {exited:?}");

    let launched = fixture.resume_starts_a_new_thread(&path, 2);
    let sql = fixture.sql();
    assert_eq!(session_of(&sql, &launched), session_of(&sql, &first));
}

/// The server reads every held terminal's Program Status, viewed or not:
/// an agent asking a question with no view open is waiting on its person.
#[test]
fn a_held_terminal_with_no_view_reports_that_it_waits() {
    let fixture = Fixture::new();
    let _service = ServerProof::start(&fixture, false);
    let path = fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
printf '%s:%s:%s\n' "$$" "$LF_CAPTURE_KEY" "$*" >> "$HOME/launches"
printf '\033]7501;state=working:app=claude-code\033\\'
while [ ! -e "$HOME/ask" ]; do sleep 0.05; done
printf 'May I?\r\n\033]7501;state=blocked:app=claude-code\033\\'
read -r answer < /dev/tty
"#,
    );
    let mut launch = fixture.command(&["-a", "claude", "resume"]);
    launch.env("PATH", &path);
    let first = Terminal::spawn_with_placement(launch, Some(true));
    let launched = fixture.launches(1).pop().unwrap();
    let provider: libc::pid_t = launched.split(':').next().unwrap().parse().unwrap();
    let provider_guard = KillOnDrop(provider);
    let session = session_of(&fixture.sql(), &launched);
    let held = fixture.terminal_of(&session);
    first.stop();
    let available = || {
        let listed = fixture
            .command(&["session", "list", "--json", "--all"])
            .output()
            .unwrap();
        assert!(listed.status.success(), "{listed:?}");
        let listed: Value = serde_json::from_slice(&listed.stdout).unwrap();
        listed
            .as_array()
            .into_iter()
            .flatten()
            .chain(listed["sessions"].as_array().into_iter().flatten())
            .find(|row| row["id"] == session.as_str())
            .map(|row| row["availability"] == "available")
    };
    assert_eq!(available(), Some(false), "a working agent waits on nobody");
    std::fs::write(fixture.home.path().join("ask"), "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while available() != Some(true) {
        assert!(
            Instant::now() < deadline,
            "the question with no view open never read as waiting"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(provider_guard);
    fixture.held_ends(&held);
}

fn held_session_open(session: &LfSessionId, request: &str) -> ServerOperation {
    ServerOperation::SessionOpen {
        take_over: false,
        session_id: session.clone(),
        request: request.to_owned(),
        rows: 40,
        cols: 60,
        work_id: None,
        machine: None,
        settings: None,
        placement: None,
    }
}

#[test]
fn held_harnesses_hand_detached_queries_over_to_the_viewer() {
    use loopflow_harness::HarnessKind;

    for harness in HarnessKind::ALL {
        let fixture = Fixture::new();
        let name = harness.as_str();
        fixture.named_provider(
            name,
            concat!(
                "#!/bin/sh\n",
                "case \" $* \" in *' app-server '*) exec python3 '",
                env!("CARGO_MANIFEST_DIR"),
                "/../loopflow-execution/tests/support/native_codex.py' \"$@\";; esac\n",
                r#"
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
stty raw -echo < /dev/tty || exit 1
printf '\033[2Jone\r\ntwo\r\n\033[6n'
dd ibs=1 obs=6 count=6 of="$HOME/detached-answer" < /dev/tty 2>/dev/null
while [ ! -e "$HOME/start-live-query" ]; do sleep 0.02; done
printf 'live-query\033[6n'
dd ibs=1 obs=7 count=7 of="$HOME/live-answer" < /dev/tty 2>/dev/null
"#,
            ),
        );
        let _server = fixture.machine_server();
        let prepared = fixture
            .command(&["-a", name, "resume", "--prepare", "--json"])
            .output()
            .unwrap();
        assert!(prepared.status.success(), "{name}: {prepared:?}");
        let prepared: Value = serde_json::from_slice(&prepared.stdout).unwrap();
        let session = prepared["id"].as_str().unwrap().into();
        let started =
            loopflow_execution::machine::client::Connection::open_at(&fixture.endpoint("machine"))
                .unwrap()
                .request(held_session_open(&session, "detached-query"))
                .unwrap_or_else(|error| panic!("{name} did not start: {error:#}"));
        let terminal = started.result["terminal_id"].as_str().unwrap();
        assert_eq!(fixture.wait_file("detached-answer"), "\x1b[3;1R", "{name}");

        let mut view = fixture.held_viewer(terminal);
        let Some(Item::Snapshot(snapshot)) = view.next() else {
            panic!("{name} must start with replay");
        };
        let replay = String::from_utf8_lossy(&snapshot);
        assert!(replay.contains("one\r\ntwo"), "{name}: {replay:?}");
        assert!(!replay.contains("\x1b[6n"), "{name}: {replay:?}");
        std::fs::write(fixture.home.path().join("start-live-query"), "").unwrap();
        until_out(&mut view, "live-query\x1b[6n");
        view.input("\x1b[9;27R");
        assert_eq!(fixture.wait_file("live-answer"), "\x1b[9;27R", "{name}");
        view.finish();
        fixture.held_ends(terminal);
    }
}

#[test]
fn server_restart_refreshes_only_new_held_sessions() {
    use loopflow_execution::installation::{file_sha256, server::EpochFence};

    let fixture = Fixture::new();
    let home = fixture.home.path();
    fixture.named_provider(
        "login-shell",
        r#"#!/bin/sh
test "$1" = -ilc || exit 1
# The first boot takes longer than the old two-second probe budget.
if [ ! -f "$HOME/profile-runs" ]; then /bin/sleep 3; fi
printf 'profile ran\n' >> "$HOME/profile-runs"
printf 'startup chatter without a newline'
export PATH="$HOME/bin:/usr/bin:/bin"
export LOOPFLOW_QA_SNAPSHOT="$(/bin/cat "$HOME/profile-value")
value=with=equals"
export LF_SNAPSHOT=no TERM=dumb COLORTERM=none
eval "$2" || exit
printf 'logout chatter\n'
"#,
    );
    fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
case ":$PATH:" in *":$HOME/.opencode/bin:"*) repaired=yes;; *) repaired=no;; esac
printf 'value=%s\nLF=%s\nTERM=%s\nCOLORTERM=%s\nrepaired=%s\n' \
    "${LOOPFLOW_QA_SNAPSHOT-unset}" "${LF_SNAPSHOT-unset}" "$TERM" "$COLORTERM" "$repaired" > "$HOME/launch-env"
echo "$$" > "$HOME/provider-pid"
printf 'ready\n'
read -r answer < /dev/tty
printf 'still=%s\n' "${LOOPFLOW_QA_SNAPSHOT-unset}"
"#,
    );
    let service = ServerProof::new(&fixture, false);
    let selected = file_sha256(&service.executable).unwrap();
    let restart = |args: &[&str]| {
        let output = service
            .command(args)
            .env("SHELL", home.join("bin/login-shell"))
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let status: client::Status = serde_json::from_slice(&output.stdout).unwrap();
        assert!(status.ready);
        assert_eq!(status.executable_sha256.as_ref(), Some(&selected));
        let instance = status.instance.unwrap();
        assert_eq!(instance, service.connect().welcome().instance);
        instance
    };
    std::fs::write(home.join("profile-value"), "at-boot").unwrap();
    let before = restart(&["server", "restart"]);
    std::fs::write(home.join("profile-value"), "after-restart").unwrap();
    let open = |expected: &str| {
        let session = service.prepare_held_session(None);
        let terminal = service.start_held_session(&session);
        let mut viewer = fixture.held_viewer(&terminal);
        until_out(&mut viewer, "ready");
        let launch = std::fs::read_to_string(home.join("launch-env")).unwrap();
        assert_eq!(
            launch,
            format!("value={expected}\nLF=unset\nTERM=xterm-256color\nCOLORTERM=truecolor\nrepaired=yes\n"),
        );
        (terminal, viewer)
    };
    let finish = |terminal: &str, mut viewer: Viewer, expected: &str| {
        viewer.input("done\n");
        until_out(&mut viewer, &format!("still={expected}"));
        viewer.finish();
        fixture.held_ends(terminal);
    };
    let (terminal, viewer) = open("at-boot\nvalue=with=equals");
    let provider = fixture.wait_file("provider-pid").trim().parse().unwrap();
    let holder = command_line(provider).0;
    assert!(
        command_line(holder).1.contains("holder run"),
        "provider {provider}, parent {holder}"
    );
    drop(viewer);
    assert_eq!(
        std::fs::read_to_string(home.join("profile-runs")).unwrap(),
        "profile ran\n"
    );
    let after = restart(&["server", "restart", "--json"]);
    assert_ne!(before, after);
    assert_eq!(command_line(provider).0, holder);
    finish(&terminal, fixture.held_viewer(&terminal), "at-boot");
    let (terminal, viewer) = open("after-restart\nvalue=with=equals");
    finish(&terminal, viewer, "after-restart");
    assert_eq!(
        std::fs::read_to_string(home.join("profile-runs")).unwrap(),
        "profile ran\nprofile ran\n"
    );

    // A failed probe can emit a complete environment. The server still
    // discards it and finds the provider on its inherited, repaired PATH.
    let local_bin = home.join(".local/bin");
    std::fs::create_dir_all(&local_bin).unwrap();
    std::fs::rename(home.join("bin/claude"), local_bin.join("claude")).unwrap();
    std::fs::write(
        home.join("bin/login-shell"),
        "#!/bin/sh\nexport LOOPFLOW_QA_SNAPSHOT=discard-me\neval \"$2\"\nexit 1\n",
    )
    .unwrap();
    // A detached server still owns admission after losing its socket.
    std::fs::remove_file(fixture.endpoint("machine")).unwrap();
    assert_ne!(restart(&["server", "restart"]), after);
    let (terminal, viewer) = open("unset");
    finish(&terminal, viewer, "unset");
    EpochFence::lock(home).unwrap().stop_server().unwrap();
}

#[test]
fn unshared_pty_requires_take_over_before_resume_or_handoff() {
    let fixture = Fixture::new();
    let path = fixture.waiting_provider();
    let service = ServerProof::start(&fixture, false);
    let mut launch = service.command(&["-i", "-a", "claude", ":", "keep typing"]);
    launch.env("PATH", &path);
    take_controlling_terminal(&mut launch);
    let mut original = Terminal::spawn_with_placement(launch, Some(false));
    original.wait_text("ready for");
    let line = fixture.launches(1).pop().unwrap();
    let pid: libc::pid_t = line.split(':').next().unwrap().parse().unwrap();
    let session = session_of(&fixture.sql(), &line);
    let attachment = || {
        fixture
            .sql()
            .query_row(
                "SELECT agent_process_id FROM agent_sessions
             WHERE id=?1 AND agent_pid=?2 AND held_terminal_id IS NULL AND start_failure IS NULL",
                rusqlite::params![session, pid],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    };
    let before = attachment();
    for args in [
        vec!["resume", &session],
        vec!["open", "--session", &session, "--here"],
        vec!["-a", "codex", "resume", &session],
    ] {
        let output = service.command(&args).env("PATH", &path).output().unwrap();
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && text.contains("--take-over") && text.contains("--fork"),
            "{output:?}"
        );
        assert_eq!(attachment(), before);
        assert!(alive(pid));
    }
    for flag in [None, Some("--take-over"), Some("--fork")] {
        let output = service
            .command(&["resume", &session, "--prepare", "--json"])
            .args(flag)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let record: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(record["id"] != session, flag == Some("--fork"));
        let argv = record["open_argv"].as_array().unwrap();
        assert!(!argv.iter().any(|arg| arg == "--take-over"));
        assert_eq!(attachment(), before);
    }

    // Binding a running chat changes its routing but leaves the original PTY in charge.
    let task = loopflow_model::id::WorkId::new();
    fixture.shell_task(task.as_str());
    let bound = service
        .command(&["session", "bind", &session, "--work", task.as_str()])
        .output()
        .unwrap();
    assert!(bound.status.success(), "{bound:?}");
    let id = session.as_str().into();
    let mut client = service.connect();
    client.send(held_session_open(&id, "implicit")).unwrap();
    let reply = client.receive().unwrap().unwrap();
    let ServerMessage::Error {
        code,
        data: Some(data),
        ..
    } = reply
    else {
        panic!("expected refusal, got {reply:?}");
    };
    assert_eq!(code, loopflow_execution::engine::ErrorCode::Conflict);
    assert_eq!(
        data,
        json!({"reason":"take_over_required","session_id":session})
    );
    assert_eq!(attachment(), before);
    original.assert_viewing("unshared client");
    assert!(alive(pid));

    // The CLI forwards explicit permission to session.open for a bound chat.
    let mut confirm = service.command(&["resume", &session, "--take-over"]);
    confirm.env("PATH", &path);
    let mut viewer = Terminal::spawn_with_placement(confirm, Some(false));
    viewer.wait_text("ready for");
    original.wait_exit();
    assert!(!alive(pid));
    let terminal = fixture.terminal_of(&session);
    viewer
        .keyboard
        .as_mut()
        .unwrap()
        .write_all(b"done\n")
        .unwrap();
    assert!(viewer.wait_exit().success());
    fixture.held_ends(&terminal);
}

#[test]
fn session_open_starts_one_held_terminal() {
    let fixture = Fixture::new();
    fixture.waiting_provider();
    let service = ServerProof::start(&fixture, false);
    let session = service.prepare_held_session(None);
    let open = |session: &LfSessionId, progress: &mut Vec<String>| {
        service
            .connect()
            .request_reporting(
                held_session_open(session, "phone-open"),
                loopflow_execution::machine::client::PeerScope::Resident,
                None,
                loopflow_execution::engine::ErrorCode::OutcomeUnknown,
                None,
                &mut |step| progress.push(step),
            )
            .map_err(loopflow_execution::machine::client::RequestError::into_error)
    };
    let mut progress = Vec::new();
    let started = open(&session, &mut progress).unwrap();
    assert!(
        progress.iter().any(|step| step == "Preparing claude"),
        "{progress:?}"
    );
    progress.clear();
    let terminal = started.result["terminal_id"].as_str().unwrap().to_owned();
    // A repeat after a lost answer starts nothing.
    let repeated = open(&session, &mut progress).unwrap();
    assert_eq!(repeated.result["terminal_id"], terminal.as_str());
    assert!(progress.is_empty(), "{progress:?}");
    let missing = open(
        &"session_00000000000040008000000000000099".into(),
        &mut progress,
    )
    .unwrap_err();
    assert!(
        format!("{missing:#}").contains("Session is unavailable"),
        "{missing:#}"
    );

    let launch = fixture.launches(1).pop().unwrap();
    let capture = launch.split(':').nth(1).unwrap();
    let receipt = fixture
        .home
        .path()
        .join("runs")
        .join(&capture[..2])
        .join(capture)
        .join("terminal.json");
    assert!(
        !receipt.exists(),
        "startup wrote an exit receipt before the provider exited"
    );
    let mut viewer = fixture.held_viewer(&terminal);
    until_out(&mut viewer, "ready for");
    viewer.input("done\n");
    viewer.finish();
    fixture.held_ends(&terminal);
    let receipt: Value = serde_json::from_slice(&std::fs::read(receipt).unwrap()).unwrap();
    assert_eq!(receipt["outcome"], "completed");
}

#[test]
fn session_open_feeds_claude_a_large_first_message_then_viewer_input() {
    let fixture = Fixture::new();
    fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
case "$*" in *first-message-marker*) exit 11;; esac
if env | grep -Fq first-message-marker; then exit 12; fi
cat > "$HOME/first-input" || exit 13
stty -echo < /dev/tty || exit 14
printf 'ready for keys\n'
IFS= read -r answer < /dev/tty || exit 15
printf 'received: %s\n' "$answer"
"#,
    );
    let service = ServerProof::start(&fixture, false);
    let session = service.prepare_held_session(None);
    let marker = "first-message-marker";
    // Short words exercise 400 KB of stdin without a single 400 KB tokenizer piece.
    let message = format!(
        "{marker}\n{}{marker}",
        "large initial input\n".repeat(20_000)
    );
    fixture
        .sql()
        .execute(
            "UPDATE agent_sessions SET request=?2 WHERE id=?1",
            rusqlite::params![session.as_str(), message],
        )
        .unwrap();

    let terminal = service.start_held_session(&session);
    let mut viewer = fixture.held_viewer(&terminal);
    until_out(&mut viewer, "ready for keys");
    let input = std::fs::read_to_string(fixture.home.path().join("first-input")).unwrap();
    assert!(input.contains(&message), "Claude's first message changed");
    viewer.input("through the terminal\n");
    until_out(&mut viewer, "received: through the terminal");
    viewer.finish();
    fixture.held_ends(&terminal);
}

#[test]
fn session_open_failure_answers_once_and_leaves_no_live_terminal() {
    let fixture = Fixture::new();
    fixture.waiting_provider();
    let service = ServerProof::start(&fixture, false);
    let session = service.prepare_held_session(None);
    // Provider preparation cannot write its context delivery under a file.
    std::fs::write(fixture.home.path().join("context-deliveries"), "").unwrap();
    let mut client = service.connect();
    client
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let id = client
        .send(held_session_open(&session, "first-open"))
        .unwrap();
    let progress = client.receive().unwrap().unwrap();
    assert!(
        matches!(&progress, ServerMessage::Progress { id: of, step } if of == &id && step == "Preparing claude"),
        "{progress:?}"
    );
    let reply = client.receive().unwrap().unwrap();
    let ServerMessage::Error {
        id: Some(of),
        machine: Some(message),
        ..
    } = reply
    else {
        panic!("expected the start error, got {reply:?}");
    };
    assert_eq!(of, id);
    assert!(message.contains("File exists"), "{message}");
    let next = client.send(ServerOperation::ServerDiagnostics {}).unwrap();
    let reply = client.receive().unwrap().unwrap();
    assert!(
        matches!(&reply, ServerMessage::Response { id, .. } if id == &next),
        "{reply:?}"
    );

    let (live, failure): (i64, String) = fixture
        .sql()
        .query_row(
            "SELECT (SELECT count(*) FROM held_terminals WHERE ended_at IS NULL), start_failure
             FROM agent_sessions WHERE id=?1",
            [session.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(live, 0);
    assert_eq!(failure, message);
}

#[test]
fn antigravity_steer_restarts_the_provider_in_the_same_terminal() {
    antigravity_steer_restarts(AntigravityWake::Warm);
}

#[test]
fn antigravity_steer_rolls_over_a_cold_thread_in_the_same_terminal() {
    antigravity_steer_restarts(AntigravityWake::Cold);
}

#[test]
fn antigravity_steer_rolls_over_a_cold_server_thread_without_a_draft() {
    antigravity_steer_restarts(AntigravityWake::ColdServer);
}

#[test]
fn a_slow_antigravity_wake_keeps_its_original_steer_after_the_claim_expires() {
    antigravity_steer_restarts(AntigravityWake::SlowExit);
}

enum AntigravityWake {
    Warm,
    Cold,
    ColdServer,
    SlowExit,
}

fn open_held_antigravity(fixture: &Fixture) -> (MachineServer, Terminal) {
    let path = fixture.named_provider(
        "agy",
        r#"#!/bin/sh
if [ "$1" = --version ]; then printf '1.5.13\n'; exit; fi
if [ "$1" = server ]; then exec python3 "$HOME/bin/agy_fixture.py" "$@"; fi
printf '%s:%s:\n' "$$" "$LF_CAPTURE_KEY" >> "$HOME/launches"
if [ -n "$LF_LAUNCH_STEERS" ]; then
  printf 'steer opened in the same terminal\r\n'
fi
exec python3 "$HOME/bin/agy_fixture.py" "$@"
"#,
    );
    std::fs::write(
        fixture.home.path().join("bin/agy_fixture.py"),
        include_bytes!("../../loopflow-execution/tests/support/agy_cli.py"),
    )
    .unwrap();
    std::fs::write(fixture.home.path().join("tui-hold"), "").unwrap();
    let server =
        MachineServer::start_with_path(env!("CARGO_BIN_EXE_lf"), fixture.home.path(), &path);
    let mut command = fixture.command(&["-a", "agy", "resume"]);
    command.env("PATH", path);
    (server, Terminal::spawn_with_placement(command, Some(true)))
}

fn age_antigravity_thread(home: &Path, session: &str, thread: &str) {
    let history = rusqlite::Connection::open(home.join("history.db")).unwrap();
    assert!(
        history
            .execute(
                "UPDATE turns SET started_at=unixepoch()-4201,ended_at=unixepoch()-4200,
                usage_at=unixepoch()-4200,peak_input_tokens=210000
             WHERE session_id=?1 AND provider_thread=?2",
                [session, thread],
            )
            .unwrap()
            > 0
    );
}

#[test]
fn antigravity_steer_keeps_the_draft_and_timer_on_a_cold_server_thread() {
    let fixture = Fixture::new();
    let home = fixture.home.path();
    std::fs::write(home.join("agy-server-mode"), "").unwrap();
    std::fs::write(home.join("agy-timer"), "").unwrap();
    std::fs::write(home.join("tui-new"), "Start a timer").unwrap();
    let (_service, mut view) = open_held_antigravity(&fixture);
    let pid: libc::pid_t = fixture.wait_file("tui-ready").parse().unwrap();
    let session = session_of(&fixture.sql(), &fixture.launches(1)[0]);
    let terminal = fixture.terminal_of(&session);
    let timer_thread = || -> String {
        fixture
            .sql()
            .query_one(
                "SELECT s.provider_thread FROM agent_sessions s JOIN session_activity a
             ON s.id=a.session_id AND s.agent_process_id=a.agent_process_id
             WHERE s.id=?1 AND s.agent_pid=?2 AND a.yielded=1 AND a.open_tools=1",
                rusqlite::params![session, pid],
                |row| row.get(0),
            )
            .unwrap()
    };
    let thread = timer_thread();
    std::fs::remove_file(home.join("tui-new")).unwrap();
    std::fs::write(home.join("agy-check-wake"), "").unwrap();
    let json = |args: &[&str]| -> Value {
        let output = fixture.command(args).arg("--json").output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let cold_wake = |view: &mut Terminal, message: &str| {
        age_antigravity_thread(home, &session, &thread);
        let receipt = json(&["steer", &session, message]);
        view.wait_text(message);
        receipt
    };

    let mut keyboard = view.keyboard.take().unwrap();
    keyboard.write_all(b"unsent ").unwrap();
    view.wait_text("unsent ");
    // Neither the wake's prompt nor its Stop should consume the draft.
    for message in ["PELICAN", "HERON"] {
        let receipt = cold_wake(&mut view, message);
        assert!(
            receipt["delivery"]["sentence"]
                .as_str()
                .unwrap()
                .contains("is set to wake"),
            "{receipt}"
        );
        assert!(!alive(fixture.wait_file("wake-pid").parse().unwrap()));
        assert!(alive(pid), "{message} restarted a drafted terminal");
        assert_eq!(timer_thread(), thread);
        let page = json(&["session", "steers", &session]);
        assert_eq!(page["pending"], 0);
        assert!(page["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["steer"]["id"] == receipt["steer_id"]
                && item["delivered_at"].is_number()));
    }

    keyboard.write_all(b"draft\n").unwrap();
    view.wait_text("answer to: unsent draft");
    assert_eq!(timer_thread(), thread);

    cold_wake(&mut view, "EGRET");
    assert!(!alive(pid), "viewer submission should allow cold rollover");
    view.wait_text("steer opened in the same terminal");
    assert_eq!(fixture.terminal_of(&session), terminal);
    keyboard.write_all(b"/exit\n").unwrap();
    assert!(view.wait_exit().success());
    fixture.held_ends(&terminal);
}

fn antigravity_steer_restarts(wake: AntigravityWake) {
    let fixture = Fixture::new();
    let home = fixture.home.path();
    let first_turn = home.join("tui-new");
    let previous = "Earlier request in the old thread";
    let cold = matches!(wake, AntigravityWake::Cold | AntigravityWake::ColdServer);
    if matches!(wake, AntigravityWake::ColdServer) {
        std::fs::write(home.join("agy-server-mode"), "").unwrap();
    }
    let slow = matches!(wake, AntigravityWake::SlowExit);
    if cold {
        std::fs::write(&first_turn, previous).unwrap();
    }
    if slow {
        std::fs::write(home.join("tui-term-once"), "wait-for-release").unwrap();
    }
    let (_service, mut view) = open_held_antigravity(&fixture);
    let old_pid: libc::pid_t = fixture.wait_file("tui-ready").parse().unwrap();
    let first = fixture.launches(1).pop().unwrap();
    let session = session_of(&fixture.sql(), &first);
    let terminal = fixture.terminal_of(&session);
    let (holder, _) = command_line(old_pid);
    let thread = || {
        fixture
            .sql()
            .query_row(
                "SELECT provider_thread FROM agent_sessions WHERE id=?1",
                [&session],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap()
    };
    let old_thread = cold.then(|| thread().expect("first turn recorded a thread"));
    if let Some(thread) = &old_thread {
        std::fs::remove_file(first_turn).unwrap();
        age_antigravity_thread(home, &session, thread);
    }
    std::fs::remove_file(home.join("tui-ready")).unwrap();
    let original = "use the other table";
    let late = "read this at the next boundary";
    let steer = fixture
        .command(&["steer", &session, original])
        .output()
        .unwrap();
    assert!(steer.status.success(), "{steer:?}");
    // The PID is published after the opening hooks. Exiting any earlier can
    // leave an unread steer that wakes the stopped session again.
    let new_pid = if slow {
        assert_eq!(fixture.wait_file("term-received"), old_pid.to_string());
        check_expired_wake(&fixture, &session, original, late)
    } else {
        fixture.wait_file("tui-ready").parse().unwrap()
    };

    view.wait_text("steer opened in the same terminal");
    #[derive(serde::Deserialize)]
    struct Opening {
        args: Vec<String>,
        input: String,
    }
    let received = std::fs::read(home.join("received.json")).unwrap();
    let Opening { args, input } = serde_json::from_slice(&received).unwrap();
    assert_eq!(
        args.first().is_some_and(|arg| arg == "--server"),
        matches!(wake, AntigravityWake::ColdServer)
    );
    assert!(input.contains(original), "{input}");
    let arguments = args.join("\n");
    assert_eq!(arguments.matches(original).count(), 1, "{arguments}");
    assert!(!arguments.contains(late), "{arguments}");
    if cold {
        for excerpt in ["210000 tokens", "conversation.md", previous] {
            assert!(input.contains(excerpt), "{input}");
        }
        assert!(
            !args.iter().any(|arg| arg == "--conversation"),
            "{arguments}"
        );
    }
    assert_ne!(old_pid, new_pid);
    assert!(!alive(old_pid));
    assert_eq!(command_line(new_pid).0, holder);
    assert!(command_line(holder).1.contains("holder run"));
    assert_eq!(fixture.terminal_of(&session), terminal);

    view.keyboard
        .as_mut()
        .unwrap()
        .write_all(b"/exit\n")
        .unwrap();
    assert!(view.wait_exit().success());
    fixture.held_ends(&terminal);
    if cold {
        assert_ne!(thread(), old_thread);
    }
    let sql = fixture.sql();
    let (released, delivered): (bool, bool) = sql
        .query_row(
            "SELECT attached_lf_process_id IS NULL, EXISTS(
           SELECT 1 FROM steer_delivered WHERE session_id=?1 AND delivered_at IS NOT NULL
         ) FROM agent_sessions WHERE id=?1",
            [&session],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(released && delivered);
    assert_eq!(fixture.launches(2).len(), 2);
}

fn check_expired_wake(fixture: &Fixture, session: &str, original: &str, late: &str) -> libc::pid_t {
    use loopflow_model::id::SteerId;
    use loopflow_storage::steer::SteerDeliveryMode;

    // Age the claim while the outgoing provider is blocked in its SIGTERM handler.
    let home = fixture.home.path();
    let original_id: SteerId = fixture
        .sql()
        .query_one(
            "UPDATE steer_delivered SET claimed_at=claimed_at-60
             WHERE session_id=?1 AND delivered_at IS NULL RETURNING steer_id",
            [session],
            |row| row.get(0),
        )
        .unwrap();
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    let late_id = store
        .save_session_steer(
            session,
            "Fixture author",
            late,
            SteerDeliveryMode::Immediate,
        )
        .unwrap()
        .id;
    let check_receipts = |delivered: bool| {
        for id in [&original_id, &late_id] {
            let reader = &store.steer_recipients(id).unwrap().readers[0];
            assert_eq!(reader.session.as_str(), session);
            assert_eq!(reader.start_failure, None);
            assert_eq!(reader.delivered, delivered, "{id}");
            if !delivered {
                assert!(!reader.claimed, "{id}");
            }
        }
    };
    check_receipts(false);
    std::fs::write(home.join("release"), "").unwrap();

    let pid = fixture.wait_file("tui-ready").parse().unwrap();
    check_receipts(true);

    #[derive(serde::Deserialize)]
    struct Turn {
        inline: [String; 1],
        context: String,
    }
    let heard = std::fs::read(home.join("tui-heard.json")).unwrap();
    let [Turn {
        inline: [message],
        context,
    }]: [Turn; 1] = serde_json::from_slice(&heard).unwrap();
    assert_eq!(message.matches(late).count(), 1, "{message}");
    assert!(!message.contains(original), "{message}");
    assert!(
        !context.contains(original) && !context.contains(late),
        "{context}"
    );
    pid
}

fn open_held_codex(fixture: &Fixture, args: &[&str]) -> (MachineServer, Terminal) {
    let script = concat!(
        "#!/bin/sh\nexec python3 '",
        env!("CARGO_MANIFEST_DIR"),
        "/../loopflow-execution/tests/support/native_codex.py' \"$@\"\n",
    );
    let path = fixture.named_provider("codex", script);
    let home = fixture.home.path();
    std::fs::write(home.join("idle-terminal"), "").unwrap();
    let server = MachineServer::start_with_path(env!("CARGO_BIN_EXE_lf"), home, &path);
    let mut command = fixture.command(args);
    command.env("PATH", path);
    (server, Terminal::spawn_with_placement(command, Some(true)))
}

#[test]
fn idle_shutdown_stops_both_codex_processes_only_after_the_viewer_leaves() {
    let fixture = Fixture::new();
    let home = fixture.home.path();
    std::fs::write(
        home.join("config.yaml"),
        "session: {idle_shutdown_seconds: 2}\n",
    )
    .unwrap();
    let (_server, view) = open_held_codex(&fixture, &["-a", "codex", "resume"]);
    let client: libc::pid_t = fixture.wait_file("idling").parse().unwrap();
    let input = fixture.wait_file("launched");
    let sql = fixture.sql();
    let session = session_of(&sql, &format!("0:{}:", input.trim()));
    let terminal = fixture.terminal_of(&session);
    fixture.wait_held_viewed(&terminal);
    let (agent, provider): (String, libc::pid_t) = sql
        .query_row(
            "SELECT agent_process_id,agent_pid FROM agent_sessions WHERE id=?1",
            [&session],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_ne!(client, provider);
    sql.execute(
        "INSERT INTO session_activity(session_id,attachment_token,observed_at,open_tools,pending_input,yielded,agent_process_id)
         SELECT id,attachment_token,unixepoch()-3600,0,0,1,agent_process_id FROM agent_sessions WHERE id=?1
         ON CONFLICT(session_id) DO UPDATE SET observed_at=excluded.observed_at,yielded=1",
        [&session],
    ).unwrap();
    std::thread::sleep(Duration::from_millis(1200)); // cross one sweep with a live TUI viewer
    assert!(fixture.held_running(&terminal));
    assert!(alive(client) && alive(provider));

    drop(view);
    fixture.held_ends(&terminal);
    assert!(!alive(client) && !alive(provider));
    let dormant: bool = sql
        .query_row(
            "SELECT idle_stopped_at=agent_ended_at AND agent_exit_code IS NULL
            AND completed_at IS NULL AND attached_lf_process_id IS NULL
            AND agent_process_id=?2 FROM agent_sessions WHERE id=?1",
            rusqlite::params![session, agent],
            |row| row.get(0),
        )
        .unwrap();
    assert!(dormant);
    let card = fixture
        .command(&["session", "show", &session, "--json"])
        .output()
        .unwrap();
    assert!(card.status.success(), "{card:?}");
    let card: Value = serde_json::from_slice(&card.stdout).unwrap();
    assert_eq!(card["session"]["state"], "closed", "{card}");
    assert!(card["session"]["outlook"].is_null(), "{card}");
}

fn seed_cold_codex_thread(fixture: &Fixture, session: &str, old_thread: &str) {
    let home = fixture.home.path();
    let input_thread: Option<String> = fixture.sql().query_row(
        "SELECT c.provider_thread FROM session_inputs c JOIN agent_sessions s ON s.current_capture=c.seq WHERE s.id=?1",
        [session], |row| row.get(0),
    ).unwrap();
    assert_eq!(input_thread.as_deref(), Some(old_thread));
    let rollout = home.join(format!(
        ".codex/sessions/2026/01/01/rollout-{old_thread}.jsonl"
    ));
    writeln!(
        std::fs::OpenOptions::new()
            .append(true)
            .open(rollout)
            .unwrap(),
        "{}",
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[
            {"type":"input_text","text":"Earlier request in the old thread"}
        ]}})
    )
    .unwrap();
    let history = loopflow_storage::history::fixture_writer(&home.join("loopflow.db"));
    assert_eq!(
        history
            .execute(
                "INSERT INTO turns(session_id,provider_thread,provider_turn,started_at,ended_at,
                    usage_at,usage_final,usage_partial,peak_input_tokens,status)
                 VALUES(?1,?2,'turn-0',unixepoch()-4201,unixepoch()-4200,
                    unixepoch()-4200,1,0,210000,'completed')
                 ON CONFLICT(session_id,provider_thread,provider_turn) DO UPDATE SET
                    started_at=excluded.started_at,ended_at=excluded.ended_at,
                    usage_at=excluded.usage_at,usage_final=1,usage_partial=0,
                    peak_input_tokens=excluded.peak_input_tokens,status=excluded.status",
                rusqlite::params![session, old_thread],
            )
            .unwrap(),
        1
    );
}

#[test]
fn idle_shutdown_wakes_cold_codex_in_one_opening_turn() {
    use loopflow_model::id::WorkId;

    for trigger in [
        "checkpoint",
        "conductor notice",
        "Chat",
        "TUI",
        "non-dormant Chat",
    ] {
        let fixture = Fixture::new();
        let home = fixture.home.path();
        let mut argv = vec!["-a", "codex"];
        let work = matches!(trigger, "checkpoint" | "conductor notice").then(|| {
            support::register_task_without_pr(
                home,
                &fixture.repo.path().canonicalize().unwrap(),
                "main",
                &fixture.repo.head_sha(),
            )
        });
        if trigger == "conductor notice" {
            argv.extend(["--work", "task-pr-tests"]);
        }
        argv.push("resume");
        if trigger == "checkpoint" {
            argv.extend(["--task", "INF-123"]);
        }
        std::fs::write(
            home.join("config.yaml"),
            "session: {idle_shutdown_seconds: 2}\n",
        )
        .unwrap();
        let (_server, view) = open_held_codex(&fixture, &argv);
        let old_client = fixture.wait_file("idling").parse().unwrap();
        let sql = fixture.sql();
        let input = fixture.wait_file("launched");
        let session = session_of(&sql, &format!("0:{}:", input.trim()));
        let terminal = fixture.terminal_of(&session);
        if trigger == "checkpoint" {
            let work = work.as_ref().unwrap();
            work.store
                .sqlite
                .set_work_attended(&work.task.id, true, None)
                .unwrap();
        }
        let thread = || {
            sql.query_row(
                "SELECT provider_thread FROM agent_sessions WHERE id=?1",
                [&session],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
        };
        let old_thread = thread();
        seed_cold_codex_thread(&fixture, &session, &old_thread);
        sql.execute(
            "UPDATE session_activity SET yielded=1,open_tools=0,pending_input=0 WHERE session_id=?1",
            [&session],
        ).unwrap();
        fixture.wait_held_viewed(&terminal);
        drop(view);
        fixture.held_ends(&terminal);
        assert!(!alive(old_client), "{trigger}");
        let dormant = || {
            sql.query_row(
                "SELECT idle_stopped_at IS NOT NULL AND completed_at IS NULL FROM agent_sessions WHERE id=?1",
                [&session],
                |row| row.get::<_, bool>(0),
            ).unwrap()
        };
        assert!(dormant(), "{trigger}");
        if trigger == "non-dormant Chat" {
            // Keep the same stopped thread, but give it the exit record of a
            // person who quit instead of a stop marked by the idle sweep.
            sql.execute(
                "UPDATE agent_sessions SET idle_stopped_at=NULL,agent_exit_code=0 WHERE id=?1",
                [&session],
            )
            .unwrap();
            assert!(!dormant());
        }
        std::fs::remove_file(home.join("native-turns.json")).unwrap();
        std::fs::write(home.join("wait-approval"), "").unwrap();
        let mut connection =
            loopflow_execution::machine::client::Connection::open_at(&fixture.endpoint("machine"))
                .unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let expected = match trigger {
            "checkpoint" | "conductor notice" => {
                let work = work.as_ref().unwrap();
                let owner: String = sql
                    .query_row(
                        "SELECT coalesce(task_id,wave_id) FROM agent_sessions WHERE id=?1",
                        [&session],
                        |row| row.get(0),
                    )
                    .unwrap();
                let child = WorkId::new();
                sql.execute(
                    "INSERT INTO tasks(id,repository_id,parent_task_id,issue_identifier,issue_title,created_at,updated_at)
                     SELECT ?1,repository_id,id,'INF-124','Child Work',unixepoch(),unixepoch() FROM tasks WHERE id=?2",
                    rusqlite::params![child.as_str(), owner],
                ).unwrap();
                if trigger == "checkpoint" {
                    let before = work
                        .store
                        .sqlite
                        .task_update_reading(&work.task.id)
                        .unwrap();
                    work.store
                        .sqlite
                        .save_task_update(
                            &work.task.id,
                            before.as_deref(),
                            before.as_deref().unwrap_or("{}"),
                            &[("update:-:dormant-proof".into(), "Passive progress".into())],
                        )
                        .unwrap();
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while !sql
                        .query_row(
                            "SELECT (SELECT seq FROM steer_wake_reading WHERE id=1)>=seq
                         FROM steers WHERE source='update:-:dormant-proof'",
                            [],
                            |row| row.get::<_, bool>(0),
                        )
                        .unwrap()
                    {
                        assert!(
                            Instant::now() < deadline,
                            "watcher did not read the passive update"
                        );
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    assert!(dormant(), "passive progress cannot wake a Session");
                    sql.execute_batch(&format!(
                        "BEGIN;
                         INSERT INTO runs(run_id,task_id,graph,step,updated_at)
                          VALUES('run_checkpoint','{child}','{{\"name\":\"feature\",\"steps\":[]}}','review',unixepoch());
                         INSERT INTO run_steps(id,run_id,started_at,stop_kind,stop_generation,stop_payload)
                          VALUES('step_00000000000000000000000000000001','run_checkpoint',unixepoch(),'checkpoint',1,'{{}}');
                         COMMIT;"
                    )).unwrap();
                    let checkpoints = work.store.sqlite.waiting_checkpoints().unwrap();
                    assert!(
                        matches!(
                            &checkpoints[0].addressee,
                            loopflow_model::contract::CheckpointParty::Session { session_id }
                                if session_id.as_str() == session
                        ),
                        "{checkpoints:?}"
                    );
                    Some("and is closed, so it is yours to answer")
                } else {
                    sql.execute(
                        "UPDATE tasks SET planning_state='completed' WHERE id=?1",
                        [child.as_str()],
                    )
                    .unwrap();
                    Some("which this conversation conducts, was completed")
                }
            }
            "Chat" | "non-dormant Chat" => {
                let operation = serde_json::from_value::<loopflow::server::wire::Operation>(
                    json!({"kind":"steer.send", "sender_session_id": null,"target":{"kind":"session","session_id":session},
                        "body":"Use the other table","delivery":"immediate","work_id":null,"machine":null}),
                ).unwrap();
                connection.request(operation).unwrap();
                Some("Use the other table")
            }
            "TUI" => {
                connection
                    .request(held_session_open(&session.as_str().into(), "cold-open"))
                    .unwrap();
                None
            }
            _ => unreachable!(),
        };
        let turns: Value = serde_json::from_str(&fixture.wait_file("native-turns.json")).unwrap();
        assert_eq!(turns.as_array().unwrap().len(), 1, "{trigger}: {turns}");
        let text = turns[0]["items"][0]["content"][0]["text"].as_str().unwrap();
        for excerpt in ["210000 tokens", "Earlier request in the old thread"] {
            assert!(text.contains(excerpt), "{trigger}: {text}");
        }
        if let Some(expected) = expected {
            assert_eq!(text.matches(expected).count(), 1, "{trigger}: {text}");
        } else {
            assert!(!text.contains("<lf:steers>"), "{trigger}: {text}");
        }
        if trigger == "checkpoint" {
            assert_eq!(text.matches("Passive progress").count(), 1, "{text}");
        }
        assert_ne!(thread(), old_thread, "{trigger}");
        assert_ne!(fixture.terminal_of(&session), terminal, "{trigger}");
        assert!(!dormant(), "{trigger}");
    }
}

#[test]
fn held_codex_rolls_over_the_cold_thread_and_keeps_the_terminal() {
    let fixture = Fixture::new();
    let home = fixture.home.path();
    std::fs::write(home.join("wait-approval"), "").unwrap();
    let (_server, mut view) = open_held_codex(&fixture, &["-a", "codex", "resume"]);
    let old_client: libc::pid_t = fixture.wait_file("idling").parse().unwrap();
    let input = fixture.wait_file("launched");
    let session = session_of(&fixture.sql(), &format!("0:{}:", input.trim()));
    let terminal = fixture.terminal_of(&session);
    let identities = || {
        fixture
            .sql()
            .query_row(
                "SELECT attached_pid,agent_pid,provider_thread FROM agent_sessions WHERE id=?1",
                [&session],
                |row| {
                    Ok((
                        row.get::<_, libc::pid_t>(0)?,
                        row.get::<_, libc::pid_t>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .unwrap()
    };
    let (_, old_server, old_thread) = identities();
    assert_ne!(old_client, old_server);
    seed_cold_codex_thread(&fixture, &session, &old_thread);
    assert_eq!(
        fixture
            .sql()
            .execute(
                "UPDATE session_activity SET yielded=1,open_tools=0 WHERE session_id=?1",
                [&session],
            )
            .unwrap(),
        1
    );

    let steer = fixture
        .command(&["steer", &session, "use the other table"])
        .output()
        .unwrap();
    assert!(steer.status.success(), "{steer:?}");
    view.wait_text("permission pending");
    let (client, app_server, thread) = identities();
    assert_ne!(client, old_client);
    assert_ne!(app_server, old_server);
    assert_ne!(thread, old_thread);
    assert_eq!(fixture.terminal_of(&session), terminal);
    let turns: Value = serde_json::from_str(&fixture.wait_file("native-turns.json")).unwrap();
    let text = turns[0]["items"][0]["content"][0]["text"].as_str().unwrap();
    for excerpt in [
        "210000 tokens",
        "conversation.md",
        "Earlier request in the old thread",
        "use the other table",
    ] {
        assert!(text.contains(excerpt), "{text}");
    }
    let delivered: bool = fixture.sql().query_row(
        "SELECT EXISTS(SELECT 1 FROM steer_delivered WHERE session_id=?1 AND delivered_at IS NOT NULL)",
        [&session],
        |row| row.get(0),
    ).unwrap();
    assert!(delivered);
    view.keyboard
        .as_mut()
        .unwrap()
        .write_all(b"decline\n")
        .unwrap();
    assert!(view.wait_exit().success());
    fixture.held_ends(&terminal);
}

#[test]
fn held_inbox_providers_roll_over_cold_threads_and_keep_drafts() {
    use loopflow_harness::HarnessKind::{Claude, OpenCode, Pi};
    for (harness, draft) in [
        (Claude, false),
        (Claude, true),
        (OpenCode, false),
        (Pi, false),
    ] {
        let fixture = Fixture::new();
        let home = fixture.home.path();
        let name = harness.as_str();
        let path = fixture.named_provider(
            name,
            "#!/bin/sh\nexec python3 \"$LF_HOME/held_rollover.py\" \"$0\" \"$@\"\n",
        );
        std::fs::write(
            home.join("held_rollover.py"),
            include_str!("support/held_rollover.py"),
        )
        .unwrap();
        let _server = MachineServer::start_with_path(env!("CARGO_BIN_EXE_lf"), home, &path);
        let mut command = fixture.command(&["-a", name, "resume"]);
        command.env("PATH", &path);
        let mut view = Terminal::spawn_with_placement(command, Some(true));
        view.wait_text("original client ready");
        let first = fixture.launches(1).pop().unwrap();
        let session = session_of(&fixture.sql(), &first);
        let terminal = fixture.terminal_of(&session);
        let pid = first.split(':').next().unwrap();

        let previous = "Earlier request in the old thread";
        let old = match harness {
            Claude => {
                let thread = uuid::Uuid::new_v4().to_string();
                let projects = loopflow_harness::transcript::live::claude_project(
                    &home.join(".claude"),
                    fixture.repo.path(),
                );
                std::fs::create_dir_all(&projects).unwrap();
                std::fs::write(
                    projects.join(format!("{thread}.jsonl")),
                    json!({"type":"user","userType":"external","message":{"content":previous}})
                        .to_string(),
                )
                .unwrap();
                thread
            }
            Pi => {
                let source = home.join("old-pi.jsonl");
                std::fs::write(&source, json!({"type":"message","id":"request","message":{"role":"user","content":previous}}).to_string()).unwrap();
                source.to_str().unwrap().to_owned()
            }
            OpenCode => {
                let data = home.join(".local/share/opencode");
                std::fs::create_dir_all(&data).unwrap();
                let db = rusqlite::Connection::open(data.join("opencode.db")).unwrap();
                db.execute_batch(
                    "CREATE TABLE session_message(id,session_id,type,seq,data);
                     CREATE TABLE session_v2(id TEXT PRIMARY KEY);
                     INSERT INTO session_v2 VALUES('ses_old');",
                )
                .unwrap();
                db.execute(
                    "INSERT INTO session_message VALUES('request','ses_old','user',1,?1)",
                    [json!({"text":previous}).to_string()],
                )
                .unwrap();
                "ses_old".to_owned()
            }
            _ => unreachable!(),
        };
        let endpoint = home.join("old-endpoint");
        let key = home.join(format!("{pid}.key"));
        let listener = draft.then(|| {
            let listener = UnixListener::bind(&endpoint).unwrap();
            listener.set_nonblocking(true).unwrap();
            std::fs::write(&key, "fixture-peer-key").unwrap();
            std::fs::write(
                home.join(format!("{pid}.json")),
                json!({"sessionId":old,"messagingSocketPath":endpoint}).to_string(),
            )
            .unwrap();
            view.keyboard
                .as_mut()
                .unwrap()
                .write_all(b"unsent draft")
                .unwrap();
            view.wait_text("unsent draft");
            listener
        });
        let sql = fixture.sql();
        sql.execute(
            "UPDATE agent_sessions SET provider_thread=?2,skill='default',agent_socket=?3,agent_inbox=?4 WHERE id=?1",
            rusqlite::params![session, old, endpoint.to_str(), key.to_str()],
        ).unwrap();
        sql.execute(
            "UPDATE session_inputs SET provider_thread=?2 WHERE seq=(SELECT current_capture FROM agent_sessions WHERE id=?1)",
            rusqlite::params![session, old],
        ).unwrap();
        sql.execute(
            "INSERT INTO session_activity(session_id,attachment_token,observed_at,open_tools,pending_input,yielded,agent_process_id)
             SELECT id,attachment_token,unixepoch(),0,0,1,agent_process_id FROM agent_sessions WHERE id=?1
             ON CONFLICT(session_id) DO UPDATE SET yielded=1",
            [&session],
        ).unwrap();
        loopflow_storage::history::fixture_writer(&home.join("loopflow.db"))
            .execute(
                "INSERT INTO turns(session_id,provider_thread,provider_turn,started_at,ended_at,
                usage_at,usage_final,usage_partial,peak_input_tokens)
             VALUES(?1,?2,'turn',unixepoch()-4201,unixepoch()-4200,unixepoch()-4200,1,0,210000)",
                rusqlite::params![session, old],
            )
            .unwrap();

        let steer = fixture
            .command(&["steer", &session, "use the other table"])
            .output()
            .unwrap();
        assert!(steer.status.success(), "{name}: {steer:?}");
        if let Some(listener) = listener {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut peer = loop {
                match listener.accept() {
                    Ok((peer, _)) => break peer,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            Instant::now() < deadline,
                            "the drafted client did not get its steer"
                        );
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            // The sender writes and closes without waiting for an ack. macOS
            // can reject SO_RCVTIMEO once that peer has already disconnected.
            peer.set_nonblocking(true).unwrap();
            let mut message = Vec::new();
            loop {
                match peer.read_to_end(&mut message) {
                    Ok(_) => break,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "inbox message did not finish");
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(error) => panic!("{error}"),
                }
            }
            let message = String::from_utf8(message).unwrap();
            assert!(message.contains("use the other table"), "{message}");
            assert_eq!(fixture.launches(1), [first]);
            assert_eq!(fixture.terminal_of(&session), terminal);
            view.keyboard
                .as_mut()
                .unwrap()
                .write_all(b"\x15/exit\n")
                .unwrap();
            assert!(view.wait_exit().success());
            fixture.held_ends(&terminal);
            continue;
        }
        view.wait_text("accepted rollover");
        let second = fixture.launches(2).pop().unwrap();
        assert_ne!(first, second);
        assert_eq!(session_of(&sql, &second), session);
        assert_eq!(fixture.terminal_of(&session), terminal);
        let text = fixture.wait_file("opening-input");
        for excerpt in [
            "210000 tokens",
            "conversation.md",
            previous,
            "use the other table",
        ] {
            assert!(text.contains(excerpt), "{name}: {text}");
        }
        let (new_thread, skill, delivered): (String, String, bool) = sql.query_row(
            "SELECT provider_thread,skill,EXISTS(SELECT 1 FROM steer_delivered WHERE session_id=?1 AND delivered_at IS NOT NULL)
             FROM agent_sessions WHERE id=?1", [&session], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
        ).unwrap();
        assert_ne!(new_thread, old, "{name}");
        assert_eq!(skill, "default", "{name}");
        assert!(delivered, "{name}");
        view.keyboard
            .as_mut()
            .unwrap()
            .write_all(b"/exit\n")
            .unwrap();
        assert!(view.wait_exit().success());
        fixture.held_ends(&terminal);
    }
}

#[test]
fn held_codex_keeps_its_app_server_across_server_restart() {
    let fixture = Fixture::new();
    let mut service = ServerProof::start(&fixture, false);
    let script = concat!(
        "#!/bin/sh\nexec python3 '",
        env!("CARGO_MANIFEST_DIR"),
        "/../loopflow-execution/tests/support/native_codex.py' \"$@\"\n",
    );
    let path = fixture.named_provider("codex", script);
    std::fs::write(fixture.home.path().join("wait-approval"), "").unwrap();
    let mut command = fixture.command(&["-a", "codex", "resume"]);
    command.env("PATH", &path);
    let mut view = Terminal::spawn_with_placement(command, Some(true));
    view.wait_text("permission pending");
    let key = fixture.wait_file("launched");
    let session = session_of(&fixture.sql(), &format!("0:{}:", key.trim()));
    let terminal = fixture.terminal_of(&session);
    let identities = || {
        fixture
            .sql()
            .query_row(
                "SELECT attached_pid, agent_pid FROM agent_sessions WHERE id=?1",
                [&session],
                |row| Ok((row.get::<_, libc::pid_t>(0)?, row.get::<_, libc::pid_t>(1)?)),
            )
            .unwrap()
    };
    let (client, app_server) = identities();
    let _client = KillOnDrop(client);
    let _app_server = KillOnDrop(app_server);
    assert_ne!(client, app_server);
    let (holder, client_command) = command_line(client);
    assert!(client_command.contains("--remote"), "{client_command}");
    let (_, holder_command) = command_line(holder);
    assert!(holder_command.contains("holder run"), "{holder_command}");
    assert!(command_line(app_server).1.contains("app-server"));

    service.stop();
    assert!(alive(app_server));
    service.child = Some(service.launch());
    service.ready();
    assert_eq!(identities(), (client, app_server));

    let mut reattached =
        Terminal::spawn_with_placement(fixture.command(&["resume", &session]), Some(true));
    reattached.wait_text("permission pending");
    reattached
        .keyboard
        .as_mut()
        .unwrap()
        .write_all(b"decline\n")
        .unwrap();
    assert!(reattached.wait_exit().success());
    assert!(view.wait_exit().success());
    fixture.held_ends(&terminal);
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(app_server) {
        assert!(
            Instant::now() < deadline,
            "app-server outlived its held client"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn epoch_fence_retires_the_server_even_without_its_listener_path() {
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::Operation;
    use loopflow_execution::installation::server::EpochFence;

    let fixture = Fixture::new();
    let mut service = ServerProof::start(&fixture, false);
    let mut client = service.connect();
    client
        .request(Operation::Read(Read::ConfigCatalog {}))
        .unwrap();
    std::fs::remove_file(fixture.endpoint("machine")).unwrap();
    let mut fence = EpochFence::lock(fixture.home.path()).unwrap();
    assert!(fence.was_running().unwrap());
    fence.stop_server().unwrap();
    assert!(service
        .child
        .as_mut()
        .unwrap()
        .try_wait()
        .unwrap()
        .is_some());
    assert!(client
        .request(Operation::Read(Read::ConfigCatalog {}))
        .is_err());
    assert!(!fixture.endpoint("machine").exists());
    let competing = service.command(&["server", "run"]).output().unwrap();
    assert!(!competing.status.success(), "{competing:?}");
    assert!(String::from_utf8_lossy(&competing.stderr).contains("already running"));
}

#[test]
fn work_readiness_replaces_a_stalled_server_and_reattaches_the_same_holder() {
    use loopflow_execution::installation::server::EpochFence;
    use loopflow_execution::machine::wire::WorkReadinessState;

    let fixture = Fixture::new();
    let home = fixture.home.path();
    let path = fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
echo "$$" > "$HOME/provider-pid"
echo waiting
while [ ! -e "$HOME/online" ]; do sleep 0.05; done
echo recovered
while [ ! -e "$HOME/stop" ]; do sleep 0.05; done
"#,
    );
    let service = ServerProof::start(&fixture, false);
    let mut command = fixture.command(&["-a", "claude", "resume"]);
    command.env("PATH", path);
    let mut view = Terminal::spawn_with_placement(command, Some(true));
    view.wait_text("waiting");
    let provider = fixture.wait_file("provider-pid").trim().parse().unwrap();
    let holder = command_line(provider).0;
    assert!(command_line(holder).1.contains("holder run"));

    // Point the old server at a locked database. Restore the original
    // before installation so only the in-flight probe remains blocked.
    let db = home.join("loopflow.db");
    let saved = home.join("saved.db");
    let blocked = home.join("blocked.db");
    let lock = rusqlite::Connection::open(&blocked).unwrap();
    lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
    std::fs::hard_link(&db, &saved).unwrap();
    std::fs::rename(blocked, &db).unwrap();
    let stalled = client::status_at(&fixture.endpoint("machine"));
    std::fs::rename(saved, db).unwrap();
    assert_eq!(
        stalled.work.state,
        WorkReadinessState::Stalled,
        "{stalled:?}"
    );

    let started = Instant::now();
    let result = service.command(&["install", "server"]).output().unwrap();
    assert!(result.status.success(), "{result:?}");
    let replacement: client::Status = serde_json::from_slice(&result.stdout).unwrap();
    assert!(started.elapsed() >= Duration::from_secs(4));
    assert_ne!(replacement.instance, stalled.instance);
    assert_eq!(replacement.executable_sha256, stalled.executable_sha256);
    assert_eq!(replacement.work.state, WorkReadinessState::Ready);
    assert_eq!(command_line(provider).0, holder);
    std::fs::write(home.join("online"), "").unwrap();
    view.wait_text("recovered");
    view.assert_viewing("the original relay");
    std::fs::write(home.join("stop"), "").unwrap();
    assert!(view.wait_exit().success());
    EpochFence::lock(home).unwrap().stop_server().unwrap();
}

#[test]
fn held_session_survives_server_restart() {
    let fixture = Fixture::new();
    let mut service = ServerProof::start(&fixture, false);
    let home = fixture.home.path();
    let path = fixture.provider(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
[ -z "${RESUME_FIXTURE+x}" ] || exit 11
printf '%s:%s:%s\n' "$$" "$LF_CAPTURE_KEY" "$*" >> "$HOME/launches"
printf 'restart:before\n'
while [ ! -e "$HOME/offline" ]; do sleep 0.05; done
printf 'restart:offline-one\nrestart:offline-two\n'
printf 'written' > "$HOME/offline-written"
while [ ! -e "$HOME/online" ]; do sleep 0.05; done
printf 'restart:online\n'
while [ ! -e "$HOME/stop" ]; do sleep 0.05; done
exit 3
"#,
    );
    let mut command = fixture.command(&["-a", "claude", "resume"]);
    command.env("PATH", &path).env("RESUME_FIXTURE", "supplied");
    let mut view = Terminal::spawn_with_placement(command, Some(true));
    let started = fixture.launches(1).pop().unwrap();
    let agent: libc::pid_t = started.split(':').next().unwrap().parse().unwrap();
    let _agent = KillOnDrop(agent);
    let session = session_of(&fixture.sql(), &started);
    let terminal = fixture.terminal_of(&session);
    let (holder, agent_command) = command_line(agent);
    let (_, holder_command) = command_line(holder);
    assert!(agent_command.contains("claude"), "{agent_command}");
    assert!(holder_command.contains("holder run"), "{holder_command}");

    view.wait_text("restart:before");

    // Stop the server before asking the agent to write into the holder's ring.
    let server = service.child.take().unwrap();
    // SAFETY: the fixture's own server process.
    unsafe { libc::kill(server.id() as libc::pid_t, libc::SIGTERM) };
    let mut server = server;
    assert!(
        server.wait().unwrap().success(),
        "SIGTERM must exit cleanly"
    );
    assert!(!fixture.endpoint("machine").exists());
    // Restore the incomplete claim a server killed during the handoff leaves.
    let identity = || {
        fixture
            .sql()
            .query_row(
                "SELECT attached_pid, attached_os_started_at, agent_pid, agent_os_started_at
         FROM agent_sessions WHERE id=?1",
                [&session],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                    ))
                },
            )
            .unwrap()
    };
    let recorded = identity();
    assert_eq!(recorded.0, Some(i64::from(agent)));
    assert!(recorded.1.is_some());
    assert_eq!((recorded.2, recorded.3), (recorded.0, recorded.1));
    fixture.sql().execute(
        "UPDATE agent_sessions SET attached_pid=?2, agent_pid=NULL, agent_os_started_at=NULL WHERE id=?1",
        rusqlite::params![session, server.id()],
    ).unwrap();
    let stopped = view.screen.lock().unwrap().len();
    std::fs::write(home.join("offline"), "").unwrap();
    fixture.wait_file("offline-written");
    assert!(alive(agent), "the agent ended with its server");
    view.assert_viewing("the view of a stopped server");

    service.child = Some(service.launch());
    service.ready();
    assert_eq!(identity(), recorded, "adoption should complete the handoff");
    // The relay emits this terminal query when it finishes catching up.
    view.wait_text("\x1b[5n");
    std::fs::write(home.join("online"), "").unwrap();
    view.wait_text("restart:online");
    let screen = view.screen.lock().unwrap().clone();
    let text = String::from_utf8_lossy(&screen[stopped..]);
    assert!(
        !text.contains("\x1b[?1047l\x1b[?47l") && !text.contains("\x1b[2J"),
        "the view was repainted: {text:?}"
    );
    let messages: Vec<_> = text
        .split("restart:")
        .skip(1)
        .map(|message| message.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(
        messages,
        ["offline-one", "offline-two", "online"],
        "{text:?}"
    );

    // SIGKILL the server; the agent exits 3 while neither viewer can observe its close.
    let (mut desktop, status) = fixture.desktop_session("resume", &terminal, &session, &path);
    service.stop();
    status.wait_for("reconnecting", 2);
    std::fs::write(home.join("stop"), "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while alive(agent) {
        assert!(Instant::now() < deadline, "the agent did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
    service.child = Some(service.launch());
    service.ready();
    let ended = || {
        fixture
            .sql()
            .query_row(
                "SELECT ended_at IS NOT NULL, exit_code FROM held_terminals WHERE id=?1",
                [&terminal],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, Option<i64>>(1)?)),
            )
            .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ended().0 {
        assert!(Instant::now() < deadline, "the exit was never recorded");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(ended(), (true, Some(3)));
    let holders = home.join("holders");
    let receipts: Vec<_> = std::fs::read_dir(&holders)
        .unwrap()
        .flatten()
        .flat_map(|build| std::fs::read_dir(build.path()).unwrap().flatten())
        .map(|entry| entry.file_name())
        .collect();
    assert!(
        !receipts
            .iter()
            .any(|name| name.to_string_lossy() == terminal),
        "the terminal's directory outlived its settlement: {receipts:?}"
    );
    let reading = status.wait_for("ended", 2);
    assert_eq!(reading.get("close"), Some(&Value::Null));
    assert_eq!(
        reading["message"],
        "Session terminal ended while disconnected; reattach to continue."
    );
    desktop.wait_exit();

    // The CLI view ends as the agent did, not as a refused attach.
    assert_eq!(view.wait_exit().code(), Some(3));
    // The same line a view connected at the exit prints.
    view.wait_text("claude exited with 3.");
    let screen = String::from_utf8_lossy(&view.screen.lock().unwrap()).into_owned();
    assert!(!screen.contains("is not running"), "{screen:?}");
}

#[test]
fn sigterm_drains_personal_plan_apply_without_accepting_another() {
    use loopflow::server::wire::{
        ClientIdentity, ClientMessage, Hello, Operation, MACHINE_CLIENT, REVISION,
    };
    use loopflow_model::durable::MachineId;
    use loopflow_model::plan::{PlanApplyRequest, SyncScope, PLAN_PROTOCOL_VERSION};

    let fixture = Fixture::new();
    let mut service = ServerProof::start(&fixture, false);
    let socket = fixture.endpoint("machine");
    let scope = SyncScope::personal_root();
    let machine = MachineId::new();
    let stream = UnixStream::connect(&socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(6)))
        .unwrap();
    let mut connection = BufReader::new(stream);
    fn send(connection: &mut BufReader<UnixStream>, message: &ClientMessage) {
        serde_json::to_writer(connection.get_mut(), message).unwrap();
        connection.get_mut().write_all(b"\n").unwrap();
    }
    fn receive(connection: &mut BufReader<UnixStream>) -> Option<ServerMessage> {
        let mut line = String::new();
        match connection.read_line(&mut line) {
            Ok(0) => None,
            Ok(_) => Some(serde_json::from_str(&line).unwrap()),
            // A later upload can still be queued when the server closes
            // without reading it.
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => None,
            Err(error) => panic!("read Machine answer: {error}"),
        }
    }
    send(
        &mut connection,
        &ClientMessage::Hello(Hello {
            revision: REVISION,
            min_revision: REVISION,
            client: ClientIdentity {
                kind: MACHINE_CLIENT.into(),
                name: "spoke".into(),
                platform: "test".into(),
                version: "fixture".into(),
            },
        }),
    );
    assert!(matches!(
        receive(&mut connection),
        Some(ServerMessage::Welcome(_))
    ));
    let upload = |seq| ClientMessage::Request {
        id: format!("upload-{seq}"),
        operation: Operation::Server(ServerOperation::PlanApply(PlanApplyRequest {
            protocol_version: PLAN_PROTOCOL_VERSION,
            scope: scope.clone(),
            sender_machine: machine.clone(),
            sender_seq: seq,
            records: vec![],
        })),
        idempotency_key: None,
    };
    let sql = fixture.sql();
    sql.execute_batch("BEGIN IMMEDIATE").unwrap();
    send(&mut connection, &upload(1));
    send(
        &mut connection,
        &ClientMessage::Mark {
            id: "after-upload".into(),
            mark: 1,
        },
    );
    assert!(
        matches!(receive(&mut connection),
            Some(ServerMessage::Error { id: Some(id), .. }) if id == "after-upload"
        ),
        "the server must admit the first upload before SIGTERM"
    );

    let child = service.child.as_mut().unwrap();
    // SAFETY: the fixture's own server process.
    let signaled = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    assert_eq!(signaled, 0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while socket.exists() {
        assert!(
            Instant::now() < deadline,
            "SIGTERM did not unlink the Machine socket"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(UnixStream::connect(&socket).is_err());
    send(&mut connection, &upload(2));
    sql.execute_batch("COMMIT").unwrap();
    let answer = receive(&mut connection);
    assert!(
        matches!(&answer, Some(ServerMessage::Response { id, .. }) if id == "upload-1"),
        "{answer:?}"
    );
    assert!(receive(&mut connection).is_none());
    assert!(child.wait().unwrap().success());
    let seq: i64 = sql
        .query_row(
            "SELECT seq FROM plan_received WHERE repository_id=?1 AND sender_machine=?2",
            rusqlite::params![scope.channel_id(), machine.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(seq, 1);
}

/// A view whose server turns out to be another build becomes the installed
/// lf as a fresh view of the same terminal: it repaints from the server's
/// screen and reads live output, and the agent ticks on across the switch.
#[test]
fn a_held_view_meeting_another_build_reopens_as_the_installed_lf() {
    let fixture = Fixture::new();
    let mut service = ServerProof::start(&fixture, false);
    let home = fixture.home.path();
    let script = format!(
        "echo $$ > {home}/agent.pid; i=0; while :; do i=$((i+1)); printf 'tick:%d\\n' $i; sleep 0.1; done",
        home = home.display()
    );
    let terminal = fixture.start_held(&["/bin/sh", "-c", &script]);
    let mut view =
        Terminal::spawn(service.command(&["session", "resume", "--terminal", &terminal]));
    view.wait_text("tick:3");
    let agent: libc::pid_t = std::fs::read_to_string(home.join("agent.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let _agent = KillOnDrop(agent);
    let relay = view.child.id();

    // While no server runs, a server of another build takes the entrance.
    service.stop();
    let entrance = fixture.endpoint("held");
    let _ = std::fs::remove_file(&entrance);
    let other = UnixListener::bind(&entrance).unwrap();
    other.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut reconnect = loop {
        match other.accept() {
            Ok((socket, _)) => break socket,
            Err(_) => {
                assert!(Instant::now() < deadline, "the view never reconnected");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };
    reconnect.set_nonblocking(false).unwrap();
    let mut named = Vec::new();
    let mut byte = [0];
    while reconnect.read(&mut byte).unwrap() == 1 && byte[0] != b'\n' {
        named.push(byte[0]);
    }
    let named: Value = serde_json::from_slice(&named).unwrap();
    assert_eq!(
        named,
        json!({ "terminal": terminal, "revision": HELD_REVISION })
    );
    drop(other);

    // This build's server is up by the time the other build answers.
    service.child = Some(service.launch());
    service.ready();
    let switched = view.screen.lock().unwrap().len();
    reconnect
        .write_all(
            format!(
                "{}\n",
                json!({ "answer": "hosted", "revision": HELD_REVISION + 1 })
            )
            .as_bytes(),
        )
        .unwrap();
    drop(reconnect);
    let ticks = |screen: &[u8]| -> Vec<u32> {
        String::from_utf8_lossy(screen)
            .split("tick:")
            .skip(1)
            .filter_map(|tick| {
                tick.split(|c: char| !c.is_ascii_digit())
                    .next()?
                    .parse()
                    .ok()
            })
            .collect()
    };
    let last = *ticks(&view.screen.lock().unwrap()).iter().max().unwrap();
    view.wait_text(&format!("tick:{}", last + 10));
    view.assert_viewing("the replaced view");
    assert_eq!(view.child.id(), relay, "the view became a new process");
    assert!(alive(agent), "the agent ended across the switch");
    let screen = view.screen.lock().unwrap().clone();
    let text = String::from_utf8_lossy(&screen[switched..]).into_owned();
    assert!(
        text.contains("\x1b[?1047l\x1b[?47l"),
        "the replacement did not repaint: {text:?}"
    );
    let after: Vec<u32> = ticks(text.as_bytes());
    assert!(
        after.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "live output skipped or repeated: {after:?}"
    );
    view.stop();
}

/// A holder that does not answer while a server starts keeps its terminals:
/// their views wait and continue once it answers. Gone instead, its terminals
/// and its row settle with an unknown outcome.
#[test]
fn a_held_view_waits_for_a_holder_stopped_at_server_startup() {
    let fixture = Fixture::new();
    let mut service = ServerProof::start(&fixture, false);
    let home = fixture.home.path();
    let script = format!(
        "echo $$ > {home}/agent.pid; i=0; while :; do i=$((i+1)); printf 'tick:%d\\n' $i; sleep 0.1; done",
        home = home.display()
    );
    let terminal = fixture.start_held(&["/bin/sh", "-c", &script]);
    let deadline = Instant::now() + Duration::from_secs(20);
    let agent: libc::pid_t = loop {
        if let Some(pid) = std::fs::read_to_string(home.join("agent.pid"))
            .ok()
            .and_then(|pid| pid.trim().parse().ok())
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "the agent never started");
        std::thread::sleep(Duration::from_millis(20));
    };
    let _agent = KillOnDrop(agent);
    let holder = command_line(agent).0;
    let signal = |signal| {
        // SAFETY: the holder this fixture's server started.
        assert_eq!(unsafe { libc::kill(holder, signal) }, 0);
    };
    let mut view =
        Terminal::spawn(service.command(&["session", "resume", "--terminal", &terminal]));
    view.wait_text("tick:3");
    let ticks = |screen: &[u8]| -> Vec<u32> {
        String::from_utf8_lossy(screen)
            .split("tick:")
            .skip(1)
            .filter_map(|tick| {
                tick.split(|c: char| !c.is_ascii_digit())
                    .next()?
                    .parse()
                    .ok()
            })
            .collect()
    };

    // The holder is stopped while a new server starts.
    service.stop();
    signal(libc::SIGSTOP);
    let stopped = view.screen.lock().unwrap().len();
    let before = ticks(&view.screen.lock().unwrap())
        .into_iter()
        .max()
        .unwrap();
    service.child = Some(service.launch());
    service.ready();
    assert_eq!(fixture.held_entrance(&terminal).1, "waiting");
    std::thread::sleep(Duration::from_millis(800));
    view.assert_viewing("the view of a stopped holder");

    // It answers: the view continues from its position.
    signal(libc::SIGCONT);
    view.wait_text(&format!("tick:{}", before + 5));
    let after = ticks(&view.screen.lock().unwrap()[stopped..]);
    assert_eq!(after.first(), Some(&(before + 1)), "{after:?}");
    assert!(
        after.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "the stream skipped or repeated output: {after:?}"
    );

    // Stopped again at the next server's startup, then killed: gone.
    service.stop();
    signal(libc::SIGSTOP);
    service.child = Some(service.launch());
    service.ready();
    assert_eq!(fixture.held_entrance(&terminal).1, "waiting");
    signal(libc::SIGKILL);
    fixture.held_ends(&terminal);
    let code: Option<i64> = fixture
        .sql()
        .query_row(
            "SELECT exit_code FROM held_terminals WHERE id=?1",
            [&terminal],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(code, None, "nobody saw the agent exit");
    assert_eq!(fixture.held_entrance(&terminal).1, "ended");
    assert!(!view.wait_exit().success());
}

/// `session.attach` for a terminal whose holder has not answered this server
/// is told to ask again, never that the terminal ended; once the holder
/// answers, the same request attaches. A ticket for a terminal that ended
/// before it was presented is refused by name.
#[test]
fn session_attach_waits_for_a_holder_stopped_at_server_startup() {
    use loopflow::server::wire::{Operation, ServerOperation};
    use loopflow_execution::engine::{Error, ErrorCode};

    let fixture = Fixture::new();
    let mut service = ServerProof::start(&fixture, false);
    let home = fixture.home.path();
    let script = format!(
        "echo $$ > {home}/agent.pid; i=0; while [ ! -e {home}/stop ]; do i=$((i+1)); printf 'tick:%d\\n' $i; sleep 0.1; done",
        home = home.display()
    );
    fixture.provider(&format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.302'; exit; fi\n{script}\n"
    ));
    let session = service.prepare_held_session(None);
    let terminal = service.start_held_session(&session);
    let deadline = Instant::now() + Duration::from_secs(20);
    let agent: libc::pid_t = loop {
        if let Some(pid) = std::fs::read_to_string(home.join("agent.pid"))
            .ok()
            .and_then(|pid| pid.trim().parse().ok())
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "the agent never started");
        std::thread::sleep(Duration::from_millis(20));
    };
    let _agent = KillOnDrop(agent);
    let holder = command_line(agent).0;
    let signal = |signal| {
        // SAFETY: the holder this fixture's server started.
        assert_eq!(unsafe { libc::kill(holder, signal) }, 0);
    };
    let ticket = |service: &ServerProof, terminal_id: Option<&str>| {
        service
            .connect()
            .request(Operation::Server(ServerOperation::SessionAttach {
                session_id: session.clone(),
                terminal_id: terminal_id.map(|id| serde_json::from_value(json!(id)).unwrap()),
                work_id: None,
                machine: None,
            }))
    };
    let refused = |failure: anyhow::Error| failure.downcast::<Error>().unwrap();

    // The holder is stopped while a new server starts.
    service.stop();
    signal(libc::SIGSTOP);
    service.child = Some(service.launch());
    service.ready();
    for named in [None, Some(terminal.as_str())] {
        let waiting = refused(ticket(&service, named).unwrap_err());
        assert_eq!(waiting.code, ErrorCode::Unavailable, "{waiting:?}");
        let data = waiting.data.unwrap();
        assert_eq!(data["terminal_id"], terminal.as_str(), "{data}");
        assert_eq!(data["retry"], true, "{data}");
    }

    // It answers: asking again attaches to the same agent.
    signal(libc::SIGCONT);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut socket = loop {
        match loopflow_execution::machine::client::attach(&fixture.endpoint("machine"), &session) {
            Ok(socket) => break socket,
            Err(failure) => {
                let waiting = refused(failure);
                assert_eq!(waiting.code, ErrorCode::Unavailable, "{waiting:?}");
                assert!(Instant::now() < deadline, "the holder was never taken up");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    socket
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    socket
        .write_all(&frame(
            REQUEST,
            json!({"id":1,"kind":"attach","rows":24,"cols":80})
                .to_string()
                .as_bytes(),
        ))
        .unwrap();
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains("tick:") {
        let (tag, payload) = read_frame(&mut socket).expect("the bridge closed before output");
        if tag == SNAPSHOT || tag == OUT {
            seen.extend(payload);
        }
    }
    drop(socket);

    // A ticket issued while the terminal ran, presented after it ended.
    let issued = ticket(&service, Some(&terminal)).unwrap();
    std::fs::write(home.join("stop"), "").unwrap();
    fixture.held_ends(&terminal);
    let mut bridge = UnixStream::connect(fixture.endpoint("machine")).unwrap();
    bridge
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    bridge
        .write_all(
            format!(
                "{}\n",
                json!({"type":"attach","ticket":issued.result["ticket"]})
            )
            .as_bytes(),
        )
        .unwrap();
    let mut answer = String::new();
    BufReader::new(bridge).read_line(&mut answer).unwrap();
    let answer: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(answer["type"], "error", "{answer}");
    assert_eq!(answer["code"], "not_found", "{answer}");
    assert_eq!(answer["data"]["terminal_id"], terminal.as_str(), "{answer}");
}

/// How many threads `pid` runs.
fn thread_count(pid: u32) -> usize {
    if let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) {
        return tasks.count();
    }
    let output = Command::new("ps")
        .args(["-M", "-p", &pid.to_string()])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout).lines().count() - 1
}

/// One server thread hosts every held terminal and its views: starting more
/// terminals and viewing them adds no thread each.
#[test]
fn server_threads_do_not_grow_with_held_terminals() {
    let fixture = Fixture::new();
    let service = ServerProof::start(&fixture, false);
    let home = fixture.home.path();
    let server = service.child.as_ref().unwrap().id();
    let start = || {
        let script = format!(
            "while [ ! -e {}/stop ]; do echo tick; sleep 0.1; done",
            home.display()
        );
        let terminal = fixture.start_held(&["/bin/sh", "-c", &script]);
        let (view, answer) = fixture.held_entrance(&terminal);
        assert_eq!(answer, "hosted");
        (terminal, view)
    };
    let mut held = vec![start()];
    let one = thread_count(server);
    const MORE: usize = 8;
    held.extend((0..MORE).map(|_| start()));
    // The runtime's own pool may add a worker; a thread per terminal or per
    // view would add at least MORE.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let many = thread_count(server);
        if many <= one + 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "{many} server threads with {} held terminals, {one} with one",
            MORE + 1
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    std::fs::write(home.join("stop"), "").unwrap();
    for (terminal, _view) in &held {
        fixture.held_ends(terminal);
    }
}

#[test]
fn abandoned_task_cleanup_waits_for_the_shell_viewer_and_its_jobs() {
    let fixture = Fixture::new();
    let path = fixture.named_provider(
        "gh",
        "#!/bin/sh\n[ \"$1 $2\" = 'pr list' ] || exit 1\necho '[]'\n",
    );
    let checkout = fixture
        .repo
        .create_named_worktree("task")
        .canonicalize()
        .unwrap();
    let task = "task_5e55105e000040008000000000000008";
    fixture.shell_task(task);
    let sql = fixture.sql();
    sql.execute(
        "UPDATE workspaces SET path=?2,base_commit=?3,slug='task' WHERE work_id=?1",
        rusqlite::params![task, checkout.to_str().unwrap(), fixture.repo.head_sha()],
    )
    .unwrap();
    let _server = fixture.machine_server();
    let shell = fixture.shell(task, "abandoned-shell");
    let owner = shell.start(None, &[]);
    let mut viewer = shell.attach(&owner);
    fixture.wait_recorded_hold(&owner, "viewed");

    // Startup maintenance can prune a finished checkout. Let it finish its
    // initial pruning pass, before it refreshes SQLite's planner statistics.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sql
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='sqlite_stat1')",
            [],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    {
        assert!(
            Instant::now() < deadline,
            "startup maintenance did not finish"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // Only the host knows this idle shell still has a viewer.
    sql.execute(
        "UPDATE held_terminals SET viewer_hold='absent',viewed=0,viewer_hold_at=1 WHERE id=?1",
        [&owner],
    )
    .unwrap();
    sql.execute("UPDATE tasks SET abandoned_at=1 WHERE id=?1", [task])
        .unwrap();
    let sweep = || {
        fixture
            .command(&["machine", "cleanup", task])
            .env("PATH", &path)
            .output()
            .unwrap()
    };
    let held = sweep();
    assert!(
        String::from_utf8_lossy(&held.stderr).contains("Retained by an open Task terminal viewer"),
        "{held:?}"
    );
    fixture.assert_held_hosted(&owner);
    assert!(checkout.is_dir());
    let retained: bool = sql
        .query_row(
            "SELECT due_at IS NULL AND retry_at IS NULL AND failures=0
             FROM task_retirements WHERE task_id=?1",
            [task],
            |r| r.get(0),
        )
        .unwrap();
    assert!(retained);
    viewer.input("sleep 60 & printf '%s\\n' $! > \"$HOME/job\"\r");
    let job = fixture.wait_file("job").trim().parse::<u32>().unwrap();

    drop(viewer);
    fixture.wait_recorded_hold(&owner, "absent");
    let closing = sweep();
    if !closing.status.success() {
        assert!(
            String::from_utf8_lossy(&closing.stderr)
                .contains("Waiting for Workspace shell jobs to settle"),
            "{closing:?}"
        );
        assert!(checkout.is_dir());
    }
    fixture.held_ends(&owner);
    fixture.shell_settles(&owner);
    assert_shell_job_stopped(job);
    if !closing.status.success() {
        // Settlement can finish after the close reply. Advance to the scheduled retry.
        sql.execute(
            "UPDATE task_retirements SET retry_at=0 WHERE task_id=?1",
            [task],
        )
        .unwrap();
        let retired = sweep();
        assert!(retired.status.success(), "{retired:?}");
    }
    assert!(!checkout.exists());
}

/// Task cleanup ends an abandoned Task's unviewed held conversation: a held
/// terminal has no process to signal, so the server ends it on the notice.
#[test]
fn task_cleanup_ends_an_abandoned_tasks_held_terminal() {
    let fixture = Fixture::new();
    let service = ServerProof::start(&fixture, false);
    let task = "task_5e55105e000040008000000000000008";
    fixture.shell_task(task);
    fixture.sql().execute("UPDATE tasks SET issue_title='Abandoned held',issue_description='',updated_at=1 WHERE id=?1", [task]).unwrap();
    fixture
        .sql()
        .execute(
            "UPDATE workspaces SET base_commit='head',slug='task' WHERE work_id=?1",
            [task],
        )
        .unwrap();
    fixture.provider(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.302'; exit; fi\nexec sleep 600\n",
    );
    let session = service.prepare_held_session(Some(task));
    let terminal = service.start_held_session(&session);
    let sweep = || {
        fixture
            .command(&["machine", "cleanup", task])
            .output()
            .unwrap()
    };
    // An open Task keeps its conversation even with no viewer.
    let _ = sweep();
    fixture.assert_held_hosted(&terminal);
    let viewer = fixture.held_viewer(&terminal);
    fixture.wait_recorded_hold(&terminal, "viewed");
    let sql = fixture.sql();
    sql.execute(
        "UPDATE held_terminals SET viewer_hold_at=1 WHERE id=?1",
        [&terminal],
    )
    .unwrap();
    sql.execute("UPDATE tasks SET abandoned_at=1 WHERE id=?1", [task])
        .unwrap();
    let held = sweep();
    assert!(held.status.success(), "{held:?}");
    fixture.assert_held_hosted(&terminal);
    drop(viewer);
    fixture.wait_recorded_hold(&terminal, "absent");
    let _ = sweep();
    fixture.held_ends(&terminal);
}
