//! A registry hosting terminals that a holder on another thread keeps.

use crate::process::{attachment, SessionAttachment};
use crate::session_record::{SessionCaptureSpec, SessionGraphMembership, SessionRecorder};
use crate::store::session_projection;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use super::super::hosted::{read_kept, write_kept};
use super::super::wire::{frame, parse_position, Decoder, Incoming, Request, Tag};
use super::{connect, exit_record_file, DraftBoundary, ProviderReceipt, Registry, Start};
use crate::journal::TestLedgerGuard;
use crate::terminal_holder::{serve, Place};
use loopflow_model::id::{LfSessionId, TerminalId};

/// Stands in for the executable hash both the holder and the server compute.
const BUILD: &str = "feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface";

/// This build's holder, serving on a thread under the test's LF home.
fn holder() -> Place {
    let place = Place::of(BUILD).unwrap();
    let (ready, listening) = std::sync::mpsc::channel();
    let served = place.clone();
    std::thread::spawn(move || {
        crate::terminal_holder::TEST_IDLE.set(Duration::from_secs(60));
        serve(&served, BUILD, move || ready.send(()).unwrap()).unwrap()
    });
    listening.recv_timeout(Duration::from_secs(10)).unwrap();
    place
}

fn shell(session: Option<&LfSessionId>, request: &str, script: &str) -> Start {
    Start {
        session: session.cloned(),
        request: request.into(),
        launch: crate::terminal_holder::wire::Launch {
            command: crate::os_process::ProviderLaunch {
                argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
                cwd: "/".into(),
                env: [("PATH".into(), "/usr/bin:/bin".into())].into(),
                ..Default::default()
            },
            placement: None,
        },
        rows: 24,
        cols: 80,
    }
}

/// A controlling view of `terminal`.
struct View {
    socket: UnixStream,
    decoder: Decoder,
    seen: Vec<u8>,
    /// Every frame tag received, in order.
    tags: Vec<Tag>,
    /// The PTY output received in out frames after the last position.
    out: Vec<u8>,
    /// The PTY position the screen shows.
    position: Option<u64>,
}

impl View {
    fn attach(terminal: &TerminalId) -> Self {
        Self::attach_from(terminal, None)
    }

    fn attach_from(terminal: &TerminalId, from: Option<u64>) -> Self {
        Self::attach_sized(terminal, from, 80)
    }

    fn attach_sized(terminal: &TerminalId, from: Option<u64>, cols: u16) -> Self {
        let waiting = super::waiting(terminal).to_string();
        let mut socket = None;
        wait_until("the server to admit the viewer", || {
            match connect(terminal) {
                Ok(connection) => {
                    socket = Some(connection);
                    true
                }
                Err(error) if error.to_string() == waiting => false,
                Err(error) => panic!("viewer attach failed: {error:#}"),
            }
        });
        let mut socket = socket.unwrap();
        let attach = Incoming {
            id: 1,
            request: Request::Attach {
                focused: None,
                rows: 24,
                cols,
                name: None,
                from,
            },
        };
        socket
            .write_all(&frame(Tag::Request, &serde_json::to_vec(&attach).unwrap()))
            .unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        Self {
            socket,
            decoder: Decoder::default(),
            seen: Vec::new(),
            tags: Vec::new(),
            out: Vec::new(),
            position: from,
        }
    }

    fn type_in(&mut self, bytes: &[u8]) {
        self.socket.write_all(&frame(Tag::Input, bytes)).unwrap();
    }

    /// Read the snapshot and output until they hold `text`.
    fn wait_for(&mut self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !String::from_utf8_lossy(&self.seen).contains(text) {
            assert!(
                Instant::now() < deadline,
                "view never showed {text:?}: {:?}",
                String::from_utf8_lossy(&self.seen)
            );
            let mut bytes = [0; 8192];
            match self.socket.read(&mut bytes) {
                Ok(0) => panic!(
                    "view closed before {text:?}: {:?}",
                    String::from_utf8_lossy(&self.seen)
                ),
                Ok(n) => self.decoder.extend(&bytes[..n]),
                Err(_) => continue,
            }
            while let Some((tag, payload)) = self.decoder.next().unwrap() {
                self.tags.push(tag);
                match tag {
                    Tag::Position => {
                        self.position = Some(parse_position(&payload).unwrap());
                        self.out.clear();
                    }
                    Tag::Out => {
                        self.out.extend(&payload);
                        *self
                            .position
                            .as_mut()
                            .expect("out frames follow a position") += payload.len() as u64;
                    }
                    _ => {}
                }
                if matches!(tag, Tag::Snapshot | Tag::Out | Tag::Aside) {
                    self.seen.extend(payload);
                }
            }
        }
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn held_capture(ledger: &TestLedgerGuard) -> SessionRecorder {
    SessionRecorder::begin_at(
        ledger.home(),
        SessionCaptureSpec {
            harness: "agy".into(),
            model: None,
            surface: "tui".into(),
            cwd: ledger.home().into(),
            repo: None,
            worktree: None,
            skill: None,
            subjects: vec![],
            graph: SessionGraphMembership::Independent,
            work: None,
        },
    )
    .unwrap()
}

#[test]
fn a_cycle_keeps_the_view_and_the_next_child_can_still_be_recovered() {
    use crate::terminal_holder::{client::Client, wire::Frame};
    use loopflow_model::id::WorkId;
    use loopflow_storage::work::task::NewTask;

    let ledger = TestLedgerGuard::new();
    let store = crate::journal::process_ledger().unwrap();
    let capture = held_capture(&ledger);
    let session = store
        .session_for_artifact(&capture.artifact_key())
        .unwrap()
        .unwrap();
    let repo = loopflow_test_support::TestRepo::new();
    let checkout = repo.path().canonicalize().unwrap();
    let task = WorkId::new();
    store
        .create_task(&NewTask {
            parent_task_id: None,
            repository_id: crate::repository::location::ensure_repository(
                &store,
                checkout.to_str().unwrap(),
            )
            .unwrap(),
            id: task.clone(),
            project_id: None,
            title: "Wake".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap();
    crate::store::ownership::claim_task(&store, &task).unwrap();
    store.set_work_attended(&task, true, None).unwrap();
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,?2,(SELECT repository_id FROM tasks WHERE id=?1))",
            rusqlite::params![task.as_str(), checkout.to_str().unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_primary_sessions(task_id,session_id) VALUES(?1,?2)",
            rusqlite::params![task.as_str(), session.id],
        )
        .unwrap();
    }
    let first_tty = ledger.home().join("first-tty");
    let second_tty = ledger.home().join("second-tty");
    let mut start = shell(
        Some(&session.id),
        "wake",
        r#"trap 'exit 0' TERM; stty raw -echo; tty > "$TTY_OUT"; printf 'first-ready\r\n'; read line"#,
    );
    start
        .launch
        .command
        .env
        .insert("TTY_OUT".into(), first_tty.display().to_string());
    let place = holder();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let terminal = registry.start(start).unwrap();
    let listing = || Client::connect(&place).unwrap().list().unwrap().remove(0);
    let pid = listing().child.pid;
    let record_identity = |pid, attachment: &SessionAttachment| {
        let started = crate::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();
        store
            .record_agent_process_identity(&session.id, attachment, pid, started)
            .unwrap();
        store
            .record_attachment_holder(&session.id, attachment, pid, started, false)
            .unwrap();
    };
    let first =
        attachment::claim_session_attachment(&store, &session.id, None, &store.test_lf_process())
            .unwrap();
    record_identity(pid, &first);
    bind_provider(
        &place,
        &terminal,
        &session.id,
        &first,
        "wake",
        Some(capture.artifact_key()),
    );
    let mut view = View::attach_sized(&terminal, None, 96);
    view.wait_for("first-ready");
    wait_until("viewer size to reach the PTY", || listing().cols == 96);
    let report = Incoming {
        id: 2,
        request: Request::Placement {
            placement: Some("desktop-shell".into()),
        },
    };
    view.socket
        .write_all(&frame(Tag::Request, &serde_json::to_vec(&report).unwrap()))
        .unwrap();
    // A later remote viewer never reports placement.
    let mut remote = View::attach_sized(&terminal, None, 96);
    remote.wait_for("first-ready");
    let old_terminal = listing();

    let mut child = shell(
        None,
        "successor",
        r#"tty > "$TTY_OUT"; printf 'size: %s\n' "$(stty size)"; read line; printf 'got: %s\n' "$line"; kill -KILL "$$""#,
    );
    child
        .launch
        .command
        .env
        .insert("TTY_OUT".into(), second_tty.display().to_string());
    let kept = registry.end_for_wake(&terminal, pid).unwrap().unwrap();
    assert!(provider_ended(&first));
    assert!(capture.artifact_dir().join("terminal.json").is_file());
    let second =
        crate::process::resume_session_agent_process(&store, &session.id, &store.test_lf_process())
            .unwrap();
    bind_provider(&place, &terminal, &session.id, &second, "successor", None);
    // Publish the replacement's receipt before it can exit.
    let mut client = Client::connect(&place).unwrap();
    let next = client
        .start(crate::terminal_holder::wire::Start {
            terminal: terminal.to_string(),
            request: child.request,
            launch: child.launch,
            rows: 24,
            cols: 96,
        })
        .unwrap()
        .pid;
    record_identity(next, &second);
    drop(kept);
    assert_ne!(next, pid);
    assert_eq!(
        registry.session_terminal(&session.id),
        Some(terminal.clone())
    );
    assert!(
        crate::terminal_holder::recorded_exit(&place, terminal.as_str())
            .unwrap()
            .is_none()
    );
    {
        let mut output = Client::connect(&place)
            .unwrap()
            .read(terminal.as_str(), old_terminal.written)
            .unwrap();
        output
            .socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let Frame::Cycle(cycle) = output.frame().unwrap() else {
            panic!("a new holder reader missed the replacement");
        };
        assert_eq!((cycle.pid, cycle.previous.code), (next, Some(0)));
    }
    view.wait_for("size: 24 96");
    remote.wait_for("size: 24 96");
    wait_until("local placement on the replacement attachment", || {
        store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT attached_terminal_id FROM agent_sessions WHERE id=?1",
                [&session.id],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap()
            .as_deref()
            == Some("desktop-shell")
    });
    assert!(view.position.unwrap() > old_terminal.written);
    assert_eq!(
        view.tags
            .iter()
            .filter(|&&tag| tag == Tag::Snapshot)
            .count(),
        1
    );
    let tty = std::fs::read_to_string(first_tty).unwrap();
    assert!(tty.starts_with("/dev/"), "{tty}");
    assert_eq!(std::fs::read_to_string(second_tty).unwrap(), tty);
    view.type_in(b"still here\n");
    view.wait_for("got: still here");
    wait_until("replacement's actual exit to settle", || {
        provider_ended(&second) && store.running_terminals().unwrap().is_empty()
    });
    let summary = session_projection::session_summary(
        &store,
        &session.id,
        time::OffsetDateTime::now_utc().unix_timestamp(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(summary.starts_since_turn, 0);
    assert_eq!(summary.agent_end.unwrap().exit_code, Some(137));
    assert!(capture.artifact_dir().join("terminal.json").is_file());
    let due =
        crate::ops::recovery::due_task_conversations(&store, loopflow_storage::rows::now_unix())
            .unwrap();
    assert_eq!(due.now.len(), 1);
    assert_eq!(due.now[0].session, session.id);
    assert_eq!(due.now[0].agent, second.agent_process_id);
    registry.close();
}

#[test]
fn held_children_get_ghostty_identity_and_default_terminal_colors() {
    let _ledger = TestLedgerGuard::new();
    let place = holder();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let host_names = crate::terminal_host::HOST_CONTEXT
        .iter()
        .copied()
        .filter(|name| *name != "TERM_PROGRAM")
        .collect::<Vec<_>>();
    let probe = format!(
        r#"for name in {}; do printenv "$name" >/dev/null && printf 'leaked=%s\n' "$name"; done
printf 'program=%s colors=%s:%s\n' "$TERM_PROGRAM" "$TERM" "$COLORTERM"; read line"#,
        host_names.join(" ")
    );
    for (request, caller, expected) in [
        ("missing", vec![], "xterm-256color:truecolor"),
        (
            "apple-terminal",
            vec![
                ("TERM_PROGRAM", "Apple_Terminal"),
                ("TERM", ""),
                ("COLORTERM", ""),
            ],
            "xterm-256color:truecolor",
        ),
        (
            "rex",
            vec![
                ("TERM_PROGRAM", "rex"),
                ("TERM", "screen-256color"),
                ("COLORTERM", "24bit"),
            ],
            "screen-256color:24bit",
        ),
        ("partial", vec![("TERM", "dumb")], "dumb:truecolor"),
    ] {
        let mut start = shell(None, request, &probe);
        start.launch.command.env.extend(
            host_names
                .iter()
                .map(|name| ((*name).into(), "caller".into())),
        );
        start
            .launch
            .command
            .env
            .extend(caller.into_iter().map(|(k, v)| (k.into(), v.into())));
        let terminal = registry.start(start).unwrap();
        let mut view = View::attach(&terminal);
        view.wait_for(&format!("program=ghostty colors={expected}"));
        assert!(!String::from_utf8_lossy(&view.seen).contains("leaked="));
        view.type_in(b"\n");
        drop(view);
        wait_until("terminal environment probe settled", || {
            !place.terminal(terminal.as_str()).exists()
        });
    }
    registry.close();
}

#[test]
fn held_start_defaults_pi_clipboard_without_faking_ssh() {
    for (setting, expected) in [(None, "1"), (Some("0"), "0"), (Some(""), "")] {
        let mut launch = shell(None, "clipboard", "true").launch;
        if let Some(value) = setting {
            launch
                .command
                .env
                .insert("PI_CLIPBOARD_OSC52".into(), value.into());
        }
        let start = super::held_start(&TerminalId::new(), "clipboard", launch, 24, 80);
        let env = &start.launch.command.env;
        assert_eq!(env["PI_CLIPBOARD_OSC52"], expected);
        for name in ["SSH_TTY", "SSH_CONNECTION", "SSH_CLIENT"] {
            assert!(!env.contains_key(name), "unexpected {name}");
        }
    }
}

#[test]
fn an_interrupted_paste_ends_before_the_next_view_types() {
    let ledger = TestLedgerGuard::new();
    let store = crate::journal::process_ledger().unwrap();
    let place = holder();
    let mut registry = Registry::open(BUILD, Default::default()).unwrap();
    for interruption in ["disconnect", "another view", "restart"] {
        let end = ledger.home().join(interruption.replace(' ', "-"));
        let script = r#"stty raw -echo
printf 'ready\r\n'
dd bs=1 count=9 of=/dev/null 2>/dev/null
printf 'prefix\r\n'
dd bs=1 count=6 of="$PASTE_END" 2>/dev/null
read line
printf 'reply:%s\r\n' "$line""#;
        let mut start = shell(None, &interruption.replace(' ', "-"), script);
        start
            .launch
            .command
            .env
            .insert("PASTE_END".into(), end.display().to_string());
        let terminal = registry.start(start).unwrap();
        let mut first = Some(View::attach(&terminal));
        let pasting = first.as_mut().unwrap();
        pasting.wait_for("ready");
        pasting.type_in(b"\x1b[200~abc");
        pasting.wait_for("prefix");
        let wait_for_end = || {
            wait_until("child to receive the paste end", || {
                end.metadata().is_ok_and(|metadata| metadata.len() == 6)
            });
            assert_eq!(std::fs::read(&end).unwrap(), b"\x1b[201~", "{interruption}");
        };
        let mut next = if interruption == "another view" {
            // The first view stays; the second one's keys end its paste.
            let mut next = View::attach(&terminal);
            next.wait_for("prefix");
            next.type_in(b"next\n");
            wait_for_end();
            next
        } else {
            if interruption == "restart" {
                registry.close();
            }
            first = None;
            wait_for_end();
            if interruption == "restart" {
                registry = Registry::open(BUILD, Default::default()).unwrap();
            }
            let mut next = View::attach(&terminal);
            next.type_in(b"next\n");
            next
        };
        next.wait_for("reply:next");
        drop(first);
        drop(next);
        wait_until("paste child exit to settle", || {
            !place.terminal(terminal.as_str()).exists()
        });
        assert!(
            store.running_terminals().unwrap().is_empty(),
            "{interruption}"
        );
        assert_eq!(
            store.terminal_exit(&terminal).unwrap(),
            Some((0, None)),
            "{interruption}"
        );
    }
    registry.close();
}

#[test]
fn a_prepared_launch_outlives_the_server_that_started_it() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;

    let ledger = TestLedgerGuard::new();
    let place = holder();
    let session = LfSessionId::from("session_held");
    let first = Registry::open(BUILD, Default::default()).unwrap();
    let fifo = ledger.home().join("lifeline");
    let path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: path is a live, NUL-terminated C string in the test directory.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let mut reader = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&fifo)
        .unwrap();
    let mut launch = shell(
        Some(&session),
        "request-1",
        r#"printf 'one\n'; read line; printf 'two:%s\n' "$line"; read rest; printf 'finished\n'"#,
    );
    launch.launch.command.lifeline = Some(fifo);
    let terminal = first.start(launch).unwrap();
    assert_eq!(first.session_terminal(&session), Some(terminal.clone()));
    assert_eq!(
        first
            .start(shell(Some(&session), "request-1", "exit 9"))
            .unwrap(),
        terminal,
        "a repeated request starts nothing"
    );
    let mut view = View::attach(&terminal);
    view.wait_for("one");
    let listed_child = || {
        crate::terminal_holder::client::Client::connect(&place)
            .unwrap()
            .list()
            .unwrap()
            .into_iter()
            .find(|held| held.terminal == terminal.as_str() && held.exit.is_none())
            .expect("the holder still has the running child")
            .child
    };
    let child = listed_child();

    // The server goes; the child and its PTY stay with the holder.
    first.close();
    drop(view);
    assert_eq!(listed_child(), child);
    let mut byte = [0];
    assert_eq!(
        reader.read(&mut byte).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "the child still owns the writer with no server"
    );

    let second = Registry::open(BUILD, Default::default()).unwrap();
    assert_eq!(second.session_terminal(&session), Some(terminal.clone()));
    let mut view = View::attach(&terminal);
    // The screen was rebuilt from the holder's ring, and the same child answers.
    view.wait_for("one");
    view.type_in(b"again\n");
    view.wait_for("two:again");
    assert_eq!(
        second
            .start(shell(Some(&session), "request-1", "exit 9"))
            .unwrap(),
        terminal,
        "the request still names its terminal after a restart"
    );
    view.type_in(b"quit\n");
    view.wait_for("finished");
    wait_until("the provider's lifeline to close", || {
        match reader.read(&mut byte) {
            Ok(0) => true,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
            result => panic!("unexpected lifeline read: {result:?}"),
        }
    });
    second.close();
}

#[test]
fn an_ended_terminal_is_settled_and_never_answers_again() {
    let _ledger = TestLedgerGuard::new();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let place = holder();
    let terminal = registry
        .start(shell(None, "request-1", "printf done; exit 3"))
        .unwrap();
    let store = crate::journal::process_ledger().unwrap();
    wait_until("the exit to be recorded", || {
        store.running_terminals().unwrap().is_empty()
    });
    wait_until("the receipt to be removed", || {
        !place.terminal(terminal.as_str()).exists()
    });
    // Attaching never starts anything, and an ID is never reused.
    let refused = connect(&terminal).unwrap_err();
    let refused = refused.downcast_ref::<crate::engine::Error>().unwrap();
    assert_eq!(refused.code, crate::engine::ErrorCode::NotFound);
    let never = connect(&TerminalId::new()).unwrap_err();
    assert!(never.is::<crate::engine::Error>(), "{never:#}");
    registry.close();
}

#[test]
fn a_resumed_session_gets_a_new_terminal_and_the_old_position_is_refused() {
    let _ledger = TestLedgerGuard::new();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let place = holder();
    let session = LfSessionId::from("session_resumed");
    let ended = registry
        .start(shell(Some(&session), "request-1", "printf first; exit 0"))
        .unwrap();
    let mut view = View::attach(&ended);
    view.wait_for("first");
    let left = view.position.expect("a held view is told its position");
    drop(view);
    wait_until("the receipt to be removed", || {
        !place.terminal(ended.as_str()).exists()
    });

    let resumed = registry
        .start(shell(
            Some(&session),
            "request-2",
            "printf second; read line",
        ))
        .unwrap();
    assert_ne!(resumed, ended, "a terminal ID is never reused");
    assert_eq!(registry.session_terminal(&session), Some(resumed.clone()));
    // A view continuing the ended terminal from its position finds nothing
    // to attach to; the holder answers neither from byte 0.
    let refused = connect(&ended).unwrap_err();
    let refused = refused.downcast_ref::<crate::engine::Error>().unwrap();
    assert_eq!(refused.code, crate::engine::ErrorCode::NotFound);
    let unheld = crate::terminal_holder::client::Client::connect(&place)
        .unwrap()
        .read(ended.as_str(), left)
        .unwrap_err();
    assert!(
        unheld.to_string().contains("does not hold terminal"),
        "{unheld:#}"
    );
    registry.close();
    kill(&place, &resumed);
}

#[test]
fn an_exit_with_no_server_running_is_settled_by_the_next_one() {
    let _ledger = TestLedgerGuard::new();
    let first = Registry::open(BUILD, Default::default()).unwrap();
    let place = holder();
    let terminal = first
        .start(shell(None, "request-1", "read line; exit 4"))
        .unwrap();
    first.close();
    let mut input = crate::terminal_holder::client::Client::connect(&place)
        .unwrap()
        .write(terminal.as_str())
        .unwrap();
    input.write_all(b"go\n").unwrap();
    wait_until("the holder to see the exit", || {
        crate::terminal_holder::recorded_exit(&place, terminal.as_str())
            .unwrap()
            .is_some()
    });
    let store = crate::journal::process_ledger().unwrap();
    assert_eq!(store.running_terminals().unwrap().len(), 1);

    let second = Registry::open(BUILD, Default::default()).unwrap();
    wait_until("the exit to be recorded", || {
        store.running_terminals().unwrap().is_empty()
    });
    assert!(connect(&terminal).is_err());
    second.close();
}

fn bind_provider(
    place: &Place,
    terminal: &TerminalId,
    session: &LfSessionId,
    attachment: &SessionAttachment,
    request: &str,
    capture_key: Option<String>,
) {
    crate::journal::process_ledger()
        .unwrap()
        .bind_session_terminal(session, attachment, terminal)
        .unwrap();
    let receipt = ProviderReceipt {
        request: request.into(),
        exit: crate::harness::exit::ExitSettlement {
            session: session.to_string(),
            attachment: attachment.clone(),
            provider: "agy".into(),
            client: false,
            cwd: "/".into(),
            capture_key,
        },
    };
    write_kept(&exit_record_file(place, terminal), &receipt).unwrap();
}

fn start_with_receipt(
    ledger: &TestLedgerGuard,
    registry: &Registry,
    script: &str,
) -> (TerminalId, SessionAttachment, SessionRecorder) {
    let store = crate::journal::process_ledger().unwrap();
    let capture = held_capture(ledger);
    let session = store
        .session_for_artifact(&capture.artifact_key())
        .unwrap()
        .unwrap();
    let attachment =
        attachment::claim_session_attachment(&store, &session.id, None, &store.test_lf_process())
            .unwrap();
    let terminal = TerminalId::new();
    let meta = super::Meta {
        session: Some(session.id.clone()),
        request: "request-1".into(),
    };
    meta.write(&registry.place, &terminal).unwrap();
    store.create_terminal(&terminal, BUILD).unwrap();
    bind_provider(
        &registry.place,
        &terminal,
        &session.id,
        &attachment,
        &meta.request,
        Some(capture.artifact_key()),
    );
    let start = shell(None, &meta.request, script);
    let request = super::held_start(
        &terminal,
        &meta.request,
        start.launch,
        start.rows,
        start.cols,
    );
    registry
        .launch_terminal(&terminal, &meta, request, None)
        .unwrap();
    (terminal, attachment, capture)
}

fn assert_settled(
    place: &Place,
    terminal: &TerminalId,
    attachment: &SessionAttachment,
    capture: &SessionRecorder,
    code: i32,
) {
    let store = crate::journal::process_ledger().unwrap();
    wait_until("terminal cleanup", || {
        !place.terminal(terminal.as_str()).exists()
    });
    assert!(store.running_terminals().unwrap().is_empty());
    let process = store
        .agent_process(&attachment.agent_process_id)
        .unwrap()
        .unwrap();
    assert!(process.completed_at.is_some());
    assert_eq!(process.exit_code, Some(code));
    let result: serde_json::Value = serde_json::from_slice(
        &std::fs::read(capture.artifact_dir().join("terminal.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        result["outcome"],
        if code == 0 { "completed" } else { "failed" }
    );
}

fn provider_ended(attachment: &SessionAttachment) -> bool {
    crate::journal::process_ledger()
        .unwrap()
        .agent_process(&attachment.agent_process_id)
        .unwrap()
        .is_some_and(|process| process.completed_at.is_some())
}

#[test]
fn a_normal_quit_settles_the_hosted_provider() {
    let ledger = TestLedgerGuard::new();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let place = holder();
    let (terminal, attachment, capture) = start_with_receipt(&ledger, &registry, "exit 0");
    assert_settled(&place, &terminal, &attachment, &capture, 0);
    registry.close();
}

#[test]
fn an_exit_record_kept_while_no_server_ran_is_settled_by_the_next_one() {
    settle_after_gap(false);
}

#[test]
fn a_clean_exit_from_the_old_child_does_not_complete_a_prepared_wake() {
    settle_after_gap(true);
}

fn settle_after_gap(replacing: bool) {
    let ledger = TestLedgerGuard::new();
    let first = Registry::open(BUILD, Default::default()).unwrap();
    let place = holder();
    let (terminal, attachment, capture) = start_with_receipt(&ledger, &first, "read line; exit 0");
    first.close();
    let mut input = crate::terminal_holder::client::Client::connect(&place)
        .unwrap()
        .write(terminal.as_str())
        .unwrap();
    input.write_all(b"go\n").unwrap();
    wait_until("the holder to see the exit", || {
        crate::terminal_holder::recorded_exit(&place, terminal.as_str())
            .unwrap()
            .is_some()
    });
    assert!(!provider_ended(&attachment));
    if replacing {
        let file = exit_record_file(&place, &terminal);
        let mut prepared = read_kept::<ProviderReceipt>(&file).unwrap();
        prepared.request = "request-2".into();
        write_kept(&file, &prepared).unwrap();
    }
    let second = Registry::open(BUILD, Default::default()).unwrap();
    assert_settled(
        &place,
        &terminal,
        &attachment,
        &capture,
        if replacing { 137 } else { 0 },
    );
    second.close();
}

#[test]
fn a_server_taking_up_a_terminal_settles_the_exit_record_kept_beside_it() {
    let ledger = TestLedgerGuard::new();
    let first = Registry::open(BUILD, Default::default()).unwrap();
    let place = holder();
    let (terminal, attachment, capture) = start_with_receipt(&ledger, &first, "read line; exit 0");
    first.close();

    let second = Registry::open(BUILD, Default::default()).unwrap();
    let child = crate::terminal_holder::client::Client::connect(&place)
        .unwrap()
        .list()
        .unwrap()[0]
        .child;
    let process = crate::journal::process_ledger()
        .unwrap()
        .agent_process(&attachment.agent_process_id)
        .unwrap()
        .unwrap();
    assert_eq!(process.pid, Some(child.pid));
    assert_eq!(process.os_started_at, child.started_at);
    View::attach(&terminal).type_in(b"go\n");
    assert_settled(&place, &terminal, &attachment, &capture, 0);
    second.close();
}

#[test]
fn adoption_closes_a_shell_recorded_before_the_holder_received_its_start() {
    let _ledger = TestLedgerGuard::new();
    let place = holder();
    let terminal = TerminalId::new();
    super::Meta {
        session: None,
        request: "shell".into(),
    }
    .write(&place, &terminal)
    .unwrap();
    let store = crate::journal::process_ledger().unwrap();
    store.create_terminal(&terminal, BUILD).unwrap();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    wait_until("orphaned shell cleanup", || {
        !place.terminal(terminal.as_str()).exists()
    });
    assert!(store.running_terminals().unwrap().is_empty());
    registry.close();
}

/// A shell printing a counter line every 50 ms until it is killed.
const COUNTER: &str = "i=0; while :; do i=$((i+1)); printf 'tick:%d\\n' $i; sleep 0.05; done";

/// The PTY bytes the holder keeps for `terminal` from `from` up to `until`.
fn ring(place: &Place, terminal: &TerminalId, from: u64, until: u64) -> Vec<u8> {
    let mut output = crate::terminal_holder::client::Client::connect(place)
        .unwrap()
        .read(terminal.as_str(), from)
        .unwrap();
    let mut bytes = Vec::new();
    while from + (bytes.len() as u64) < until {
        match output.frame().unwrap() {
            crate::terminal_holder::wire::Frame::Out(out) => bytes.extend(out),
            crate::terminal_holder::wire::Frame::Mode(_) => {}
            other => panic!("unexpected holder frame {other:?}"),
        }
    }
    bytes.truncate((until - from) as usize);
    bytes
}

fn kill(place: &Place, terminal: &TerminalId) {
    let held = crate::terminal_holder::client::Client::connect(place)
        .unwrap()
        .list()
        .unwrap();
    crate::os_process::kill_process_group(
        held.iter()
            .find(|held| held.terminal == terminal.as_str())
            .unwrap()
            .child
            .pid,
    );
}

const LIVE: &str = "\"type\":\"live\"";

#[test]
fn a_view_continues_from_its_position_after_the_server_restarts() {
    let _ledger = TestLedgerGuard::new();
    let place = holder();
    let first = Registry::open(BUILD, Default::default()).unwrap();
    let terminal = first.start(shell(None, "request-1", COUNTER)).unwrap();
    let mut view = View::attach(&terminal);
    view.wait_for("tick:3");
    assert_eq!(
        view.tags
            .iter()
            .filter(|tag| **tag == Tag::Snapshot)
            .count(),
        1
    );
    let left = view.position.expect("a held view is told its position");

    let store = crate::journal::process_ledger().unwrap();
    wait_until("a durable viewer observation", || {
        matches!(
            store.terminal_viewer_hold(&terminal).unwrap(),
            Some(super::ViewerHold::Viewed(_))
        )
    });
    // The server goes; the agent keeps printing into the holder's ring.
    first.close();
    drop(view);
    // Wait for output, not time: at least five full counter lines.
    ring(&place, &terminal, left, left + 60);

    let second = Registry::open(BUILD, Default::default()).unwrap();
    wait_until("the adopted screen to finish replay", || {
        crate::transport::viewed(&terminal).is_ok()
    });
    assert!(crate::transport::viewed(&terminal).unwrap());
    assert_eq!(
        crate::transport::close_notice(
            &terminal,
            crate::transport::wire::CloseCause::TaskCompleted
        )
        .unwrap(),
        crate::transport::CloseNoticeOutcome::Viewed
    );
    let mut view = View::attach_from(&terminal, Some(left));
    view.wait_for(LIVE);
    assert!(
        !view.tags.contains(&Tag::Snapshot) && !view.tags.contains(&Tag::Position),
        "a continued view is neither repainted nor moved: {:?}",
        view.tags
    );
    // Its stream is exactly the PTY output since it left, including what
    // was printed while no server ran.
    let reached = view.position.unwrap();
    assert_eq!(view.out, ring(&place, &terminal, left, reached));
    let printed = String::from_utf8_lossy(&view.out).matches("tick:").count();
    assert!(printed >= 5, "{:?}", String::from_utf8_lossy(&view.out));
    // Then it follows the live stream.
    let ticks = String::from_utf8_lossy(&ring(&place, &terminal, 0, reached))
        .matches("tick:")
        .count();
    view.wait_for(&format!("tick:{}", ticks + 2));
    assert_eq!(
        view.out,
        ring(&place, &terminal, left, view.position.unwrap())
    );
    second.close();
    kill(&place, &terminal);
}

#[test]
fn a_view_the_ring_no_longer_reaches_is_painted_afresh() {
    let _ledger = TestLedgerGuard::new();
    let place = holder();
    let first = Registry::open(BUILD, Default::default()).unwrap();
    let terminal = first
        .start(shell(
            None,
            "request-1",
            "head -c 3000000 /dev/zero | tr '\\0' x; printf 'end\\n'; read line",
        ))
        .unwrap();
    first.close();
    wait_until("the ring to pass its start", || {
        crate::terminal_holder::client::Client::connect(&place)
            .unwrap()
            .list()
            .unwrap()
            .iter()
            .any(|held| held.ring_start > 0 && held.written > 3_000_000)
    });
    // A registry taking up this terminal waits for replay before admitting viewers.
    let second = Registry::open(BUILD, Default::default()).unwrap();
    let mut view = View::attach_from(&terminal, Some(1));
    view.wait_for(LIVE);
    assert!(view.tags.contains(&Tag::Snapshot), "{:?}", view.tags);
    let at = view.position.unwrap();
    let ring_start = crate::terminal_holder::client::Client::connect(&place)
        .unwrap()
        .list()
        .unwrap()[0]
        .ring_start;
    assert!(
        at >= ring_start,
        "the snapshot's position {at} is inside the ring"
    );
    // A position past anything the PTY printed is painted afresh too.
    let mut view = View::attach_from(&terminal, Some(u64::MAX / 2));
    view.wait_for(LIVE);
    assert!(view.tags.contains(&Tag::Snapshot), "{:?}", view.tags);
    second.close();
    kill(&place, &terminal);
}

#[test]
fn adoption_filters_history_across_a_holder_gap_before_admitting_a_viewer() {
    use crate::terminal_holder::wire::{self as held, Answer, Request};
    use std::io::{BufRead, BufReader};

    let _ledger = TestLedgerGuard::new();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let place = Place::of(BUILD).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&place.socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let terminal = TerminalId::new();
    let request = "adopt".to_owned();
    super::Meta {
        session: None,
        request: request.clone(),
    }
    .write(&place, &terminal)
    .unwrap();
    let ring_start = 1024;
    let history = b"retained\x1b[6n\x1b]52;c;aGlzdG9yeQ==\x07";
    let inventory = held::Held {
        terminal: terminal.to_string(),
        request,
        child: held::ChildIdentity {
            pid: 0,
            started_at: None,
        },
        rows: 24,
        cols: 80,
        written: ring_start + history.len() as u64,
        ring_start: 0,
        exit: None,
    };
    let entry = registry
        .readopt(&place, &terminal, &inventory, held::REVISION)
        .unwrap();
    registry
        .send(super::Command::Add(terminal.clone(), Box::new(entry)))
        .unwrap();
    let read_request = |socket: &mut UnixStream| {
        let mut line = String::new();
        BufReader::new(socket).read_line(&mut line).unwrap();
        serde_json::from_str::<Request>(&line).unwrap()
    };
    let accept = || {
        let mut socket = None;
        wait_until("the server to connect to the holder", || {
            match listener.accept() {
                Ok((accepted, _)) => {
                    socket = Some(accepted);
                    true
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
                Err(error) => panic!("holder accept failed: {error}"),
            }
        });
        let mut socket = socket.unwrap();
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request = read_request(&mut socket);
        (socket, request)
    };
    let (mut output, read) = accept();
    assert!(matches!(read, Request::Read { from: 0, .. }));
    output.write_all(&held::line(&Answer::Reading)).unwrap();
    let mut old = Vec::new();
    held::encode(held::Tag::Out, b"discarded\x1b[?1049h\x1b]", &mut old);
    output.write_all(&old).unwrap();
    assert_eq!(
        connect(&terminal).unwrap_err().to_string(),
        super::waiting(&terminal).to_string()
    );

    // The holder skipped a discarded range and sent a new query in the same
    // chunk as historical output. Only the new query gets a server reply.
    let gap = serde_json::to_vec(&held::Gap { ring_start }).unwrap();
    let mut replay = Vec::new();
    held::encode(held::Tag::Gap, &gap, &mut replay);
    held::encode(
        held::Tag::Out,
        &[history.as_slice(), b"\x1b[5n"].concat(),
        &mut replay,
    );
    output.write_all(&replay).unwrap();
    let (mut input, request) = accept();
    assert!(matches!(request, Request::Hello { .. }));
    input
        .write_all(&held::line(&Answer::Welcome {
            revision: held::REVISION,
            build: BUILD.into(),
            pid: 0,
        }))
        .unwrap();
    assert!(matches!(read_request(&mut input), Request::Write { .. }));
    input.write_all(&held::line(&Answer::Writing)).unwrap();
    let mut answer = [0; 4];
    input.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"\x1b[0n");
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );

    // A continuation from before the gap must fall back to the rebuilt screen.
    let mut view = View::attach_from(&terminal, Some(0));
    let (mut continuation, request) = accept();
    assert!(matches!(request, Request::Read { from: 0, .. }));
    let mut missed = held::line(&Answer::Reading);
    held::encode(held::Tag::Gap, &gap, &mut missed);
    continuation.write_all(&missed).unwrap();
    view.wait_for(LIVE);
    let (mut resize, request) = accept();
    assert!(matches!(
        request,
        Request::Resize {
            rows: 24,
            cols: 79,
            ..
        }
    ));
    resize.write_all(&held::line(&Answer::Done)).unwrap();

    view.wait_for("retained");
    assert!(view.tags.contains(&Tag::Snapshot));
    assert!(!view.seen.windows(9).any(|bytes| bytes == b"discarded"));
    assert!(!view.seen.windows(8).any(|bytes| bytes == b"\x1b[?1049h"));
    assert!(!view.seen.windows(4).any(|bytes| bytes == b"\x1b]52"));
    assert!(!view
        .seen
        .windows(4)
        .any(|bytes| matches!(bytes, b"\x1b[6n" | b"\x1b[5n")));
    assert_eq!(view.position, Some(inventory.written + 4));
    assert!(view.out.is_empty());

    let mut live = Vec::new();
    let payload = b"\x1b[6n\x1b]52;c;aGlzdG9yeQ==\x07live-query";
    held::encode(held::Tag::Out, payload, &mut live);
    output.write_all(&live).unwrap();
    view.wait_for("live-query");
    assert_eq!(view.out, payload);
    drop(view);
    assert!(matches!(
        read_request(&mut resize),
        Request::Resize {
            rows: 24,
            cols: 80,
            ..
        }
    ));

    // Discover the missed position only after the new width has reached the
    // holder. That resize already asked for a repaint.
    let mut wider = View::attach_sized(&terminal, Some(0), 120);
    let (mut continuation, request) = accept();
    assert!(matches!(request, Request::Read { from: 0, .. }));
    continuation
        .write_all(&held::line(&Answer::Reading))
        .unwrap();
    assert!(matches!(
        read_request(&mut resize),
        Request::Resize { cols: 120, .. }
    ));
    let mut missed = Vec::new();
    held::encode(held::Tag::Gap, &gap, &mut missed);
    continuation.write_all(&missed).unwrap();
    wider.wait_for(LIVE);
    assert!(wider.tags.contains(&Tag::Snapshot));
    let _next = View::attach_sized(&terminal, None, 100);
    assert!(matches!(
        read_request(&mut resize),
        Request::Resize { cols: 100, .. }
    ));
    registry.close();
}

#[test]
fn a_holder_that_refuses_connections_and_keeps_its_lock_is_waited_for() {
    let _ledger = TestLedgerGuard::new();
    let place = Place::of(BUILD).unwrap();
    // A stopped holder whose queue is full refuses like this dead socket.
    drop(std::os::unix::net::UnixListener::bind(&place.socket).unwrap());
    let lock = std::fs::File::create(&place.lock).unwrap();
    fs2::FileExt::try_lock_exclusive(&lock).unwrap();
    let terminal = TerminalId::new();
    std::fs::create_dir_all(place.terminal(terminal.as_str())).unwrap();

    let registry = Registry::open(BUILD, Default::default()).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    let waiting = connect(&terminal).unwrap_err();
    assert!(!waiting.is::<crate::engine::Error>(), "{waiting:#}");

    // Its lock free, it is gone: the terminal ends with an unknown outcome.
    drop(lock);
    wait_until("the terminal to end", || {
        connect(&terminal).is_err_and(|refused| refused.is::<crate::engine::Error>())
    });
    registry.close();
}

/// The server reads every held terminal's Program Status, viewed or not: an
/// agent asking a question with no view open is waiting on its person.
#[test]
fn a_held_terminal_with_no_view_reports_that_it_waits() {
    let ledger = TestLedgerGuard::new();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let place = holder();
    let store = crate::journal::process_ledger().unwrap();
    let session = store.test_session("asking", &crate::session_record::new_artifact_key());
    let launcher = store.test_lf_process();
    let attachment =
        attachment::claim_session_attachment(&store, session.id.as_str(), None, &launcher).unwrap();
    let ask = ledger.home().join("ask");
    let script = format!(
        r"printf '\033]7501;state=working:app=claude-code\033\\'
while [ ! -e '{ask}' ]; do sleep 0.02; done
printf 'May I?\r\n\033]7501;state=blocked:app=claude-code\033\\'
read answer
printf '\033]7501;state=done:app=claude-code\033\\\033]7501;id=child:state=error\033\\'
read next",
        ask = ask.display()
    );
    let terminal = registry
        .start(shell(Some(&session.id), "request-1", &script))
        .unwrap();
    store
        .bind_session_terminal(session.id.as_str(), &attachment, &terminal)
        .unwrap();
    let pid = crate::terminal_holder::client::Client::connect(&place)
        .unwrap()
        .list()
        .unwrap()
        .into_iter()
        .find(|held| held.terminal == terminal.as_str())
        .unwrap()
        .child
        .pid;
    let started = crate::process::os_process::process_started_at(pid)
        .unwrap()
        .unwrap();
    store
        .record_agent_process_identity(session.id.as_str(), &attachment, pid, started)
        .unwrap();
    let summary = || {
        session_projection::session_summary(
            &store,
            session.id.as_str(),
            time::OffsetDateTime::now_utc().unix_timestamp(),
        )
        .unwrap()
        .unwrap()
    };
    assert!(!summary().available, "a working agent waits on nobody");
    std::fs::write(&ask, "").unwrap();
    wait_until("the unviewed question to read as waiting", || {
        summary().available
    });
    let mut view = View::attach(&terminal);
    view.wait_for("May I?");
    view.type_in(b"yes\n");
    wait_until("the finished turn to read as available", || {
        let row = summary();
        row.available
            && row.program_status.is_some_and(|status| {
                status
                    .records
                    .iter()
                    .any(|r| r.state == loopflow_model::program_status::State::Done)
            })
    });
    view.type_in(b"x");
    wait_until(
        "typing to dismiss the stored done and error reports",
        || {
            let row = summary();
            !row.available
                && row
                    .program_status
                    .is_some_and(|status| status.seen && status.records.is_empty())
        },
    );
    registry.close();
    kill(&place, &terminal);
}

#[test]
fn editing_after_a_turn_blocks_a_cycle_until_the_next_boundary() {
    let _ledger = TestLedgerGuard::new();
    let place = holder();
    let store = crate::journal::process_ledger().unwrap();
    let session = store.test_session("editing", &crate::session_record::new_artifact_key());
    let launcher = store.test_lf_process();
    let claim = attachment::claim_session_attachment(&store, &session.id, None, &launcher).unwrap();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let terminal = registry
        .start(shell(
            Some(&session.id),
            "draft",
            "stty raw -echo; printf ready; exec cat",
        ))
        .unwrap();
    let pid = crate::terminal_holder::client::Client::connect(&place)
        .unwrap()
        .list()
        .unwrap()
        .remove(0)
        .child
        .pid;
    store
        .bind_session_terminal(&session.id, &claim, &terminal)
        .unwrap();
    let started = crate::process::os_process::process_started_at(pid)
        .unwrap()
        .unwrap();
    store
        .record_agent_process_identity(&session.id, &claim, pid, started)
        .unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET provider='agy' WHERE id=?1",
            [&session.id],
        )
        .unwrap();
    let adapter = store.reserve_steer_adapter(&session.id, &claim).unwrap();
    store.record_first_boundary(&adapter).unwrap();

    let mut view = View::attach(&terminal);
    view.wait_for("ready");
    use super::CycleReadiness::{Draft, Ready};
    let readiness = || registry.cycle_readiness(&terminal, pid).unwrap();

    view.type_in(b"2");
    view.wait_for("2");
    assert_eq!(readiness(), Draft);
    let refusal = registry
        .end_for_switch(&terminal, || {
            panic!("a draft must prevent staging the restart")
        })
        .unwrap_err();
    assert!(refusal.to_string().contains("terminal has a draft"));
    registry
        .reset_draft(&terminal, Some(pid), DraftBoundary::Turn(Instant::now()))
        .unwrap();
    assert_eq!(readiness(), Ready, "mid-turn input precedes Stop");

    view.type_in(b"\x1b[I\x1b[<64;10;20M\x1b[A\x1b[Z\x1b");
    view.wait_for("\x1b[A");
    assert_eq!(
        readiness(),
        Ready,
        "navigation and terminal reports are not drafts"
    );

    let stop = Instant::now();
    view.type_in(b"my draft");
    view.wait_for("my draft");
    registry
        .reset_draft(&terminal, Some(pid), DraftBoundary::Turn(stop))
        .unwrap();
    assert_eq!(
        readiness(),
        Draft,
        "a draft typed during Stop handling is protected"
    );
    let steer = store
        .save_session_steer(
            &session.id,
            "Fixture",
            "Read after submit",
            loopflow_storage::steer::SteerDeliveryMode::Immediate,
        )
        .unwrap();
    let receipts = crate::engine::steer::SteerDeliveryContext::Server(Some(&registry));
    let reading = receipts.read(&store, &steer.id).unwrap();
    assert!(reading.sessions[0]
        .sentence
        .contains("will read it when you submit your draft"));
    assert_eq!(
        receipts
            .page(&store, &session.id, steer.sequence, 1)
            .unwrap()
            .waiting
            .as_deref(),
        Some("will read it when you submit your draft")
    );
    // A server launch needs the same protection until a native
    // conversation exists. After that the second client bypasses the draft.
    let select = |thread: Option<&str>, command: &str| {
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET provider_thread=?2,agent_command=?3 WHERE id=?1",
                rusqlite::params![session.id, thread, command],
            )
            .unwrap();
        receipts
            .page(&store, &session.id, 0, 1)
            .unwrap()
            .waiting
            .unwrap()
    };
    let server = r#"["agy","--server"]"#;
    let draft = "will read it when you submit your draft";
    assert_eq!(select(None, server), draft);
    assert_eq!(select(Some("native"), server), "is set to wake");
    registry
        .reset_draft(
            &terminal,
            Some(pid),
            DraftBoundary::SharedPrompt(Instant::now()),
        )
        .unwrap();
    assert_eq!(readiness(), Draft, "a timer can start a turn without Enter");
    assert_eq!(select(Some("native"), r#"["agy","-i","--server"]"#), draft);
    registry
        .reset_draft(&terminal, Some(pid), DraftBoundary::Turn(Instant::now()))
        .unwrap();
    assert_eq!(readiness(), Ready);
    assert_eq!(
        receipts
            .page(&store, &session.id, 0, 1)
            .unwrap()
            .waiting
            .as_deref(),
        Some("is set to wake")
    );
    let failure = "child did not exit after SIGTERM";
    store
        .record_start_failure(&session.id, Some(failure))
        .unwrap();
    assert_eq!(
        receipts
            .page(&store, &session.id, 0, 1)
            .unwrap()
            .waiting
            .as_deref(),
        Some("could not start for the steer (child did not exit after SIGTERM)")
    );
    store.record_start_failure(&session.id, None).unwrap();
    let old_terminal = loopflow_model::id::TerminalId::new();
    store
        .create_terminal(&old_terminal, "without-cycle")
        .unwrap();
    store
        .bind_session_terminal(&session.id, &claim, &old_terminal)
        .unwrap();
    assert_eq!(
        registry.cycle_readiness(&old_terminal, pid).unwrap(),
        super::CycleReadiness::Unavailable
    );
    assert_eq!(
        receipts
            .page(&store, &session.id, 0, 1)
            .unwrap()
            .waiting
            .as_deref(),
        Some("is idle and needs to be reopened to wake on its own")
    );
    view.type_in(b"a detached draft");
    view.wait_for("a detached draft");
    drop(view);
    wait_until("the old viewer to leave", || {
        registry.viewers(&session.id).unwrap().unwrap().viewer_count == 0
    });
    let candidate = loopflow_storage::sqlite::session_idle::ResidentSession {
        session: session.id.clone(),
        terminal: terminal.clone(),
        agent: claim.agent_process_id,
        attached_pid: Some(pid),
        observed_at: Some(1),
        viewer_absent_at: 0,
    };
    assert!(!registry.end_for_idle(&candidate, None).unwrap());
    registry
        .reset_draft(&terminal, Some(pid), DraftBoundary::Turn(Instant::now()))
        .unwrap();
    assert_eq!(readiness(), Ready);
    let arriving = connect(&terminal).unwrap();
    assert!(!registry.end_for_idle(&candidate, None).unwrap());
    drop(arriving);
    registry.close();
    kill(&place, &terminal);
}

#[test]
fn typing_echoes_within_200ms_while_store_write_lock_is_held() {
    let ledger = TestLedgerGuard::new();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let place = holder();

    let live_term = registry
        .start(shell(None, "echo-live", "printf ready; exec cat"))
        .unwrap();
    let mut live_view = View::attach(&live_term);
    live_view.wait_for("ready");

    // A second terminal whose exit hits the store worker while the write lock is held.
    let stop_file = ledger.home().join("stop-exit");
    let exit_term = registry
        .start(shell(
            None,
            "exit-under-lock",
            &format!(
                "printf armed; while [ ! -e '{}' ]; do sleep 0.01; done; exit 0",
                stop_file.display()
            ),
        ))
        .unwrap();
    let mut exit_view = View::attach(&exit_term);
    exit_view.wait_for("armed");

    // Hold SQLite's write lock from an independent connection.
    let blocker = rusqlite::Connection::open(ledger.home().join("loopflow.db")).unwrap();
    blocker.execute_batch("BEGIN EXCLUSIVE").unwrap();

    // Trigger exit settlement so the store worker blocks on SQLite.
    std::fs::write(&stop_file, "").unwrap();
    drop(exit_view);
    std::thread::sleep(Duration::from_millis(150));

    // Typing into the live terminal must still echo immediately.
    let started = Instant::now();
    live_view.type_in(b"ping-under-lock\n");
    live_view.wait_for("ping-under-lock");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(200),
        "held terminal echo took {elapsed:?} while SQLite write lock was held"
    );

    blocker.execute_batch("ROLLBACK").unwrap();
    drop(blocker);
    registry.close();
    // `exit_term` exited when the stop file appeared; only the live one is held.
    kill(&place, &live_term);
}

#[test]
fn attaching_during_in_flight_exit_settlement_waits_then_sees_exit_code() {
    let ledger = TestLedgerGuard::new();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let _place = holder();

    let go = ledger.home().join("go-exit-42");
    let terminal = registry
        .start(shell(
            None,
            "exit-42",
            &format!(
                "printf ready; while [ ! -e '{}' ]; do sleep 0.01; done; exit 42",
                go.display()
            ),
        ))
        .unwrap();
    let mut view = View::attach(&terminal);
    view.wait_for("ready");

    // Hold SQLite's write lock so exit settlement stays in flight on the worker.
    let blocker = rusqlite::Connection::open(ledger.home().join("loopflow.db")).unwrap();
    blocker.execute_batch("BEGIN EXCLUSIVE").unwrap();

    std::fs::write(&go, "").unwrap();
    drop(view);

    // Once the relay hands the exit to the worker, attaching must answer Waiting
    // (non-engine error), never Ended with a missing exit code.
    wait_until("terminal to enter settling (Waiting)", || {
        match connect(&terminal) {
            Err(err) => !err.is::<crate::engine::Error>(),
            Ok(_) => false,
        }
    });

    // Release the lock: settlement commits and the next attach sees exit_code 42.
    blocker.execute_batch("ROLLBACK").unwrap();
    drop(blocker);

    let mut exit_code = None;
    wait_until(
        "terminal to report Ended with exit_code 42",
        || match connect(&terminal) {
            Err(err) => {
                if let Some(engine) = err.downcast_ref::<crate::engine::Error>() {
                    exit_code = engine
                        .data
                        .as_ref()
                        .and_then(|d| d.get("exit_code"))
                        .and_then(serde_json::Value::as_u64);
                    true
                } else {
                    false
                }
            }
            Ok(_) => false,
        },
    );
    assert_eq!(exit_code, Some(42));
    registry.close();
}

#[test]
fn session_terminal_for_prefers_the_requested_live_terminal() {
    let _ledger = TestLedgerGuard::new();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    let place = holder();
    let session = LfSessionId::from("session_overlap");
    let first = registry
        .start(shell(Some(&session), "request-1", "read line"))
        .unwrap();
    let second = registry
        .start(shell(Some(&session), "request-2", "read line"))
        .unwrap();
    assert_eq!(
        registry.session_terminal_for(&session, Some(&first)),
        Some(first.clone())
    );
    assert_eq!(
        registry.session_terminal_for(&session, Some(&second)),
        Some(second.clone())
    );
    kill(&place, &first);
    wait_until("the first terminal to end", || {
        registry.session_terminal_for(&session, Some(&first)) == Some(second.clone())
    });
    registry.close();
    kill(&place, &second);
}

#[tokio::test]
async fn passive_live_tail_observes_held_output_without_becoming_a_viewer() {
    use super::{ObservedScreen, ScreenWatch};
    use loopflow_harness::HarnessKind;
    use std::sync::Arc;

    async fn screen_matching(
        watch: &mut ScreenWatch,
        mut matches: impl FnMut(Option<&ObservedScreen>) -> bool,
    ) -> Option<Arc<ObservedScreen>> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let screen = watch.snapshot();
                if matches(screen.as_deref()) {
                    return screen;
                }
                watch.changed().await.unwrap();
            }
        })
        .await
        .expect("the relay did not publish the expected screen")
    }

    let _ledger = TestLedgerGuard::new();
    let registry = Registry::open(BUILD, Default::default()).unwrap();
    holder();
    let session = LfSessionId::from("session_observed");
    let mut watch = registry.observe_session(&session).await.unwrap();
    let mut viewer_watch = registry.observe_viewers(&session).await.unwrap();
    assert!(watch.snapshot().is_none());
    assert!(viewer_watch.borrow().is_none());

    for harness in HarnessKind::ALL {
        let name = harness.as_str();
        let probe = tempfile::tempdir().unwrap();
        let dir = probe.path();
        let enter = match harness {
            HarnessKind::Claude | HarnessKind::Codex | HarnessKind::Pi => "",
            _ => "\\033[?1049h",
        };
        let script = format!(
            r#"cd '{dir}'
stty raw -echo
trap 'printf winch >> signals' WINCH
cat </dev/tty > input &
capture=$!
trap 'kill "$capture"; wait "$capture"' EXIT
stty size > before
printf '{enter}\033[?1004h\033[6n{name} ready\r\nfooter'
while [ ! -f update ]; do sleep 0.02; done
stty size > after
printf '\033[2;1H\033[K{name} tail'
while [ ! -f finish ]; do sleep 0.02; done"#,
            dir = dir.display(),
        );
        let terminal = registry
            .start(shell(Some(&session), name, &script))
            .unwrap();
        let read = |file| std::fs::read(dir.join(file)).unwrap_or_default();
        let screen = screen_matching(&mut watch, |screen| {
            screen.is_some_and(|screen| screen.rows.iter().any(|row| row.contains("ready")))
        })
        .await
        .unwrap();
        assert_eq!(screen.terminal, terminal);
        assert_eq!(screen.size, (24, 80));
        assert_eq!(screen.grid_revision, 0);
        let mut other = registry.observe_session(&session).await.unwrap();
        assert!(Arc::ptr_eq(&screen, &other.snapshot().unwrap()));
        let viewers = registry.viewers(&session).unwrap().unwrap();
        assert_eq!(viewers.viewer_count, 0);
        assert_eq!(viewers.size_owner, None);
        tokio::time::timeout(
            Duration::from_secs(5),
            viewer_watch.wait_for(|current| current.as_ref() == Some(&viewers)),
        )
        .await
        .unwrap()
        .unwrap();
        wait_until("the detached screen's normal query reply", || {
            read("input").ends_with(b"R")
        });
        assert_eq!(read("input"), b"\x1b[1;1R");

        drop(other);
        std::fs::write(dir.join("update"), []).unwrap();
        screen_matching(&mut watch, |screen| {
            screen.is_some_and(|screen| screen.rows.iter().any(|row| row.contains("tail")))
        })
        .await;
        assert_eq!(read("before"), b"24 80\n");
        assert_eq!(read("after"), read("before"));
        assert_eq!(read("input"), b"\x1b[1;1R");
        assert!(read("signals").is_empty());
        assert_eq!(registry.viewers(&session).unwrap(), Some(viewers));

        let mut viewer = View::attach_sized(&terminal, None, 96);
        viewer.wait_for("tail");
        let resized = screen_matching(&mut watch, |screen| {
            screen.is_some_and(|screen| screen.size == (24, 96))
        })
        .await
        .unwrap();
        assert_eq!(resized.grid_revision, 1);
        let owned = registry.viewers(&session).unwrap().unwrap();
        assert_eq!(owned.viewer_count, 1);
        assert!(owned.size_owner.is_some());
        tokio::time::timeout(
            Duration::from_secs(5),
            viewer_watch.wait_for(|current| current.as_ref() == Some(&owned)),
        )
        .await
        .unwrap()
        .unwrap();
        drop(registry.observe_session(&session).await.unwrap());
        assert_eq!(registry.viewers(&session).unwrap(), Some(owned));

        let mut second = View::attach_sized(&terminal, None, 96);
        second.wait_for("tail");
        tokio::time::timeout(
            Duration::from_secs(5),
            viewer_watch
                .wait_for(|current| current.as_ref().is_some_and(|view| view.viewer_count == 2)),
        )
        .await
        .unwrap()
        .unwrap();
        drop(second);
        tokio::time::timeout(
            Duration::from_secs(5),
            viewer_watch
                .wait_for(|current| current.as_ref().is_some_and(|view| view.viewer_count == 1)),
        )
        .await
        .unwrap()
        .unwrap();

        std::fs::write(dir.join("finish"), []).unwrap();
        screen_matching(&mut watch, |screen| screen.is_none()).await;
        drop(viewer);
        wait_until("the hosted terminal to end", || {
            registry.session_terminal(&session).is_none()
        });
        tokio::time::timeout(
            Duration::from_secs(5),
            viewer_watch.wait_for(Option::is_none),
        )
        .await
        .unwrap()
        .unwrap();
    }
    drop(watch);
    registry.close();
}

#[test]
fn initial_attach_waits_for_settlement_even_with_closed_stdin() {
    use super::super::relay::{attach_with_terminal, RelayInput};
    use super::{Answer, Answered, REVISION};

    let _ledger = TestLedgerGuard::new();
    let store = crate::journal::process_ledger().unwrap();
    let terminal = TerminalId::new();
    store.create_terminal(&terminal, BUILD).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(super::entrance().unwrap()).unwrap();
    listener.set_nonblocking(true).unwrap();
    let request = super::named(&terminal);
    let ended = terminal.clone();
    let server = std::thread::spawn(move || {
        // The first Waiting starts reconnect. The second makes it poll stdin.
        for answer in [Answered::Waiting, Answered::Waiting, Answered::Ended] {
            let mut accepted = None;
            wait_until("viewer connection", || {
                accepted = listener.accept().ok();
                accepted.is_some()
            });
            let (mut socket, _) = accepted.unwrap();
            let mut line = vec![0; request.len()];
            socket.read_exact(&mut line).unwrap();
            assert_eq!(line, request);
            if matches!(answer, Answered::Ended) {
                store.end_terminal(&ended, Some(24)).unwrap();
            }
            socket
                .write_all(&super::wire::line(&Answer {
                    answer,
                    revision: REVISION,
                }))
                .unwrap();
        }
    });
    let error =
        attach_with_terminal(&terminal, None, None, &mut RelayInput::new(true)).unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<crate::process::CommandExit>()
            .unwrap()
            .0,
        24
    );
    server.join().unwrap();
}
