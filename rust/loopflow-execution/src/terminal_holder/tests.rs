use std::io::Write;
use std::time::{Duration, Instant};

use super::client::{Client, CycleOutcome};
use super::wire::{Answer, CycleState, Frame, Launch, Request, Start};
use super::{recorded_exit, serve, Place, Served};

const BUILD: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct Fixture {
    place: Place,
    holder: std::thread::JoinHandle<Served>,
    _directory: tempfile::TempDir,
}

/// A holder serving on its own thread from a short private directory.
fn holder() -> Fixture {
    let directory = tempfile::Builder::new()
        .prefix("lfh")
        .tempdir_in("/tmp")
        .unwrap();
    let place = Place {
        socket: directory.path().join("holder.sock"),
        lock: directory.path().join("holder.lock"),
        state: directory.path().join("state"),
    };
    let (ready, listening) = std::sync::mpsc::channel();
    let served = place.clone();
    let holder =
        std::thread::spawn(move || serve(&served, BUILD, move || ready.send(()).unwrap()).unwrap());
    listening.recv_timeout(Duration::from_secs(5)).unwrap();
    Fixture {
        place,
        holder,
        _directory: directory,
    }
}

fn shell(terminal: &str, request: &str, script: &str) -> Start {
    Start {
        terminal: terminal.into(),
        request: request.into(),
        launch: Launch {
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

/// Every frame until the stream's exit, with output joined.
fn read_to_exit(place: &Place, terminal: &str, from: u64) -> (Vec<Frame>, Vec<u8>) {
    let mut output = Client::connect(place)
        .unwrap()
        .read(terminal, from)
        .unwrap();
    let mut frames = Vec::new();
    let mut bytes = Vec::new();
    loop {
        let frame = output.frame().unwrap();
        if let Frame::Out(out) = &frame {
            bytes.extend_from_slice(out);
        }
        let last = matches!(frame, Frame::Exit(_));
        frames.push(frame);
        if last {
            return (frames, bytes);
        }
    }
}

fn read_ready(place: &Place, terminal: &str) -> super::client::Output {
    let mut output = Client::connect(place).unwrap().read(terminal, 0).unwrap();
    output
        .socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut ready = Vec::new();
    while ready != b"ready" {
        match output.frame().unwrap() {
            Frame::Out(bytes) => ready.extend(bytes),
            Frame::Mode(_) => {}
            frame => panic!("unexpected frame before ready: {frame:?}"),
        }
    }
    output
}

#[test]
fn a_second_holder_of_a_build_leaves_the_first_its_socket() {
    let fixture = holder();
    let first = Client::connect(&fixture.place).unwrap().hello().unwrap();

    // The lock decides, even when the first holder is too busy to answer.
    let second = serve(&fixture.place, BUILD, || {
        panic!("second holder bound the socket")
    })
    .unwrap();

    assert_eq!(second, Served::AlreadyHeld);
    let still = Client::connect(&fixture.place).unwrap().hello().unwrap();
    assert_eq!(still, first);
    assert_eq!(still.build, BUILD);
}

#[test]
fn a_child_runs_is_read_from_a_position_and_reports_its_exit() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    let pid = client
        .start(shell("t1", "r1", "printf hello; sleep 0.2; exit 3"))
        .unwrap()
        .pid;
    assert!(pid > 1);

    let (frames, bytes) = read_to_exit(&fixture.place, "t1", 0);
    assert_eq!(bytes, b"hello");
    let Some(Frame::Exit(exit)) = frames.last() else {
        panic!("stream ended without an exit: {frames:?}");
    };
    assert_eq!((exit.code, exit.signal, exit.written), (Some(3), None, 5));
    assert_eq!(exit.status(), 3);
    assert_eq!(
        recorded_exit(&fixture.place, "t1").unwrap().as_ref(),
        Some(exit)
    );

    // A later reader continues from its own position; nothing is replayed.
    let (_, tail) = read_to_exit(&fixture.place, "t1", 3);
    assert_eq!(tail, b"lo");
}

#[test]
fn prepared_launch_reads_initial_input_and_keeps_its_controlling_tty() {
    let fixture = holder();
    let prompt = fixture._directory.path().join("prompt");
    std::fs::write(&prompt, vec![b'x'; 432_000]).unwrap();
    let diagnostics = fixture._directory.path().join("stderr");
    let mut start = shell(
        "prepared",
        "first",
        r#"wc -c; printf ready; printf diagnostic >&2; read line </dev/tty; printf 'reply:%s' "$line""#,
    );
    start.launch.command.stdin = Some(prompt.clone());
    start.launch.command.stderr = Some(diagnostics.clone());

    let mut client = Client::connect(&fixture.place).unwrap();
    let child = client.start(start).unwrap();
    assert_eq!(client.list().unwrap()[0].child, child);
    assert!(child.started_at.is_some());
    std::fs::remove_file(prompt).unwrap();
    Client::connect(&fixture.place)
        .unwrap()
        .write("prepared")
        .unwrap()
        .write_all(b"hello\n")
        .unwrap();

    let (frames, output) = read_to_exit(&fixture.place, "prepared", 0);
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("432000"), "{text}");
    assert!(text.contains("reply:hello"), "{text}");
    assert_eq!(std::fs::read(diagnostics).unwrap(), b"diagnostic");
    assert!(matches!(frames.last(), Some(Frame::Exit(exit)) if exit.status() == 0));
}

#[test]
fn prepared_launch_reads_revision_four_answers() {
    let answer = serde_json::from_str::<Answer>(r#"{"kind":"started","pid":42}"#).unwrap();
    assert_eq!(
        answer,
        Answer::Started(super::wire::ChildIdentity {
            pid: 42,
            started_at: None,
        })
    );
    let launched = shell("t1", "r1", "exit 0").launch;
    let legacy_launch = serde_json::json!({
        "argv": launched.command.argv,
        "cwd": launched.command.cwd,
        "env": launched.command.env.iter().collect::<Vec<_>>(),
        "placement": null,
    });
    let mut rev_five = legacy_launch.clone();
    rev_five["stdin"] = serde_json::Value::Null;
    rev_five["stderr"] = serde_json::Value::Null;
    rev_five["lifeline"] = serde_json::Value::Null;
    assert_eq!(serde_json::to_value(&launched).unwrap(), rev_five);
    assert_eq!(
        serde_json::from_value::<Launch>(legacy_launch).unwrap(),
        launched
    );
}

#[test]
fn prepared_launch_reports_identity_even_for_an_immediate_exit() {
    let fixture = holder();
    let child = Client::connect(&fixture.place)
        .unwrap()
        .start(shell("fast", "first", "exit 0"))
        .unwrap();
    assert!(child.pid > 1);
    assert!(child.started_at.is_some(), "{child:?}");
    let (frames, _) = read_to_exit(&fixture.place, "fast", 0);
    assert!(matches!(frames.last(), Some(Frame::Exit(exit)) if exit.status() == 0));
}

#[test]
fn repeating_a_start_answers_the_same_child() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    let child = client.start(shell("t1", "r1", "sleep 5")).unwrap();

    assert_eq!(client.start(shell("t1", "r1", "sleep 5")).unwrap(), child);
    let other = client.start(shell("t1", "r2", "sleep 5")).unwrap_err();
    assert!(other.to_string().contains("another request"), "{other:#}");
    assert_eq!(client.list().unwrap().len(), 1);
}

#[test]
fn an_unsuccessful_cycle_reports_a_failure_even_when_the_old_child_quit_cleanly() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    let pid = client
        .start(shell(
            "t1",
            "r1",
            "trap 'exit 0' TERM; printf ready; read line",
        ))
        .unwrap()
        .pid;
    let mut output = read_ready(&fixture.place, "t1");
    let mut launch = shell("t1", "r2", "exit 0").launch;
    let stale = Client::connect(&fixture.place)
        .unwrap()
        .cycle("t1", pid + 1, launch.clone())
        .unwrap();
    assert_eq!(stale, CycleOutcome::Skipped);
    launch.command.argv[0] = fixture
        ._directory
        .path()
        .join("missing")
        .display()
        .to_string();
    let error = Client::connect(&fixture.place)
        .unwrap()
        .cycle("t1", pid, launch)
        .unwrap_err();
    assert!(error.to_string().contains("could not replace child"));
    let Frame::Exit(exit) = output.frame().unwrap() else {
        panic!("expected the terminal's final exit");
    };
    assert_eq!(exit.status(), 1);
    assert_eq!(recorded_exit(&fixture.place, "t1").unwrap(), Some(exit));
    fixture.holder.join().unwrap();
}

#[test]
fn a_child_that_exits_after_a_cycle_timeout_is_replaced_in_the_same_terminal() {
    finish_timed_out_cycle(false);
}

#[test]
fn a_child_that_ignores_sigterm_is_killed_and_replaced_in_the_same_terminal() {
    finish_timed_out_cycle(true);
}

fn finish_timed_out_cycle(ignore_sigterm: bool) {
    let fixture = holder();
    let release = fixture._directory.path().join("release");
    let script = if ignore_sigterm {
        "trap '' TERM; printf ready; read line"
    } else {
        "trap 'while [ ! -e release ]; do sleep 0.02; done; exit 0' TERM; printf ready; read line"
    };
    let mut start = shell("late", "first", script);
    start.launch.command.cwd = fixture._directory.path().to_owned();
    let place = &fixture.place;
    let pid = Client::connect(place).unwrap().start(start).unwrap().pid;
    let mut output = read_ready(place, "late");
    let launch = shell(
        "late",
        "replacement",
        "read line; printf 'replacement saw %s' \"$line\"",
    )
    .launch;
    let outcome = Client::connect(place)
        .unwrap()
        .cycle("late", pid, launch)
        .unwrap();
    assert_eq!(outcome, CycleOutcome::Pending);
    assert_eq!(
        Client::connect(place)
            .unwrap()
            .cycle_state("late", pid)
            .unwrap(),
        CycleState::Cycling
    );

    let mut input = Client::connect(place).unwrap().write("late").unwrap();
    input.write_all(b"the same terminal\n").unwrap();
    drop(input);
    if !ignore_sigterm {
        std::fs::write(release, "").unwrap();
    }
    output
        .socket
        .set_read_timeout(Some(super::CYCLE_GRACE + Duration::from_secs(5)))
        .unwrap();
    let mut replacement = None;
    let mut bytes = Vec::new();
    let exit = loop {
        match output.frame().unwrap() {
            Frame::Out(out) => bytes.extend(out),
            Frame::Cycle(cycle) => replacement = Some(cycle),
            Frame::Mode(_) => {}
            Frame::Exit(exit) => break exit,
            frame => panic!("unexpected frame during cycle: {frame:?}"),
        }
    };
    let cycle = replacement.expect("the existing reader stayed attached");
    assert_ne!(cycle.pid, pid);
    assert_eq!(
        cycle.previous.signal,
        ignore_sigterm.then_some(libc::SIGKILL)
    );
    assert_eq!(cycle.previous.code, (!ignore_sigterm).then_some(0));
    assert!(String::from_utf8_lossy(&bytes).contains("replacement saw the same terminal"));
    assert_eq!(exit.status(), 0);
    assert_eq!(recorded_exit(place, "late").unwrap(), Some(exit));
    fixture.holder.join().unwrap();
}

#[test]
fn reading_a_terminal_the_holder_does_not_hold_is_an_error() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    client
        .start(shell("t1", "r1", "printf abc; sleep 5"))
        .unwrap();

    let unknown = Client::connect(&fixture.place)
        .unwrap()
        .read("t2", 0)
        .unwrap_err();
    assert!(unknown.to_string().contains("does not hold terminal t2"));

    // A position from another terminal's life is never answered from byte 0.
    let future = Client::connect(&fixture.place)
        .unwrap()
        .read("t1", 1_000_000)
        .unwrap_err();
    assert!(future.to_string().contains("cannot read from 1000000"));
}

#[test]
fn a_reader_behind_the_ring_is_told_where_it_resumes() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    client
        .start(shell(
            "t1",
            "r1",
            "head -c 3000000 /dev/zero | tr '\\0' a; sleep 0.3",
        ))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while client.list().unwrap()[0].exit.is_none() {
        assert!(Instant::now() < deadline, "child did not exit");
        std::thread::sleep(Duration::from_millis(50));
    }

    let (frames, bytes) = read_to_exit(&fixture.place, "t1", 0);
    let Frame::Gap(gap) = &frames[0] else {
        panic!("no gap before output: {:?}", frames.first());
    };
    assert_eq!(gap.ring_start, 3_000_000 - super::RING as u64);
    assert_eq!(bytes.len(), super::RING);
}

#[test]
fn a_slow_reader_of_an_exited_terminal_keeps_the_holder_until_its_exit() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    client
        .start(shell("t1", "r1", "head -c 1000000 /dev/zero | tr '\\0' a"))
        .unwrap();
    while client.list().unwrap()[0].exit.is_none() {
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(client);

    let mut output = Client::connect(&fixture.place)
        .unwrap()
        .read("t1", 0)
        .unwrap();
    // Longer than the fixture's idle, with the socket left full.
    std::thread::sleep(Duration::from_millis(2500));
    let mut bytes = 0;
    loop {
        match output.frame().unwrap() {
            Frame::Out(out) => bytes += out.len(),
            Frame::Exit(_) => break,
            _ => {}
        }
    }
    assert_eq!(bytes, 1_000_000);
}

#[test]
fn input_and_size_reach_the_child() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    client
        .start(shell(
            "t1",
            "r1",
            "stty -echo; read line; echo \"got $line\"; stty size",
        ))
        .unwrap();
    assert_eq!(
        client
            .request(&Request::Resize {
                terminal: "t1".into(),
                rows: 30,
                cols: 100,
            })
            .unwrap(),
        Answer::Done
    );

    let mut input = Client::connect(&fixture.place)
        .unwrap()
        .write("t1")
        .unwrap();
    input.write_all(b"hi\n").unwrap();

    let (_, bytes) = read_to_exit(&fixture.place, "t1", 0);
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("got hi"), "{text}");
    assert!(text.contains("30 100"), "{text}");
}

#[test]
fn a_lost_writer_finishes_its_paste_without_submitting_it() {
    let fixture = holder();
    Client::connect(&fixture.place)
        .unwrap()
        .start(shell(
            "paste",
            "paste",
            "stty raw -echo; printf '\\r\\nready\\r\\n'; dd bs=1 count=9 2>/dev/null | od -An -tx1; printf '\\r\\nprefix\\r\\n'; dd bs=1 count=6 2>/dev/null | od -An -tx1; printf '\\r\\nclosed\\r\\n'; read line; printf '\\r\\nreply:%s\\r\\n' \"$line\"",
        ))
        .unwrap();
    let mut output = Client::connect(&fixture.place)
        .unwrap()
        .read("paste", 0)
        .unwrap();
    output
        .socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut seen = Vec::new();
    let wait_for = |output: &mut super::client::Output, seen: &mut Vec<u8>, text: &str| {
        while !String::from_utf8_lossy(seen).contains(text) {
            if let Frame::Out(bytes) = output.frame().unwrap() {
                seen.extend(bytes);
            }
        }
    };
    wait_for(&mut output, &mut seen, "ready");
    let mut input = Client::connect(&fixture.place)
        .unwrap()
        .write("paste")
        .unwrap();
    input.write_all(b"\x1b[200~abc").unwrap();
    wait_for(&mut output, &mut seen, "prefix");
    drop(input);
    wait_for(&mut output, &mut seen, "closed");
    assert!(String::from_utf8_lossy(&seen)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .contains("1b 5b 32 30 31 7e"));
    let mut input = Client::connect(&fixture.place)
        .unwrap()
        .write("paste")
        .unwrap();
    input.write_all(b"next\n").unwrap();
    wait_for(&mut output, &mut seen, "reply:next");
    while !matches!(output.frame().unwrap(), Frame::Exit(_)) {}
}

#[test]
fn output_is_marked_with_the_line_discipline_it_was_written_under() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    client
        .start(shell(
            "t1",
            "r1",
            "printf cooked; sleep 0.3; stty raw; printf raw; sleep 0.3; stty sane; sleep 0.3; printf bye",
        ))
        .unwrap();

    let (frames, _) = read_to_exit(&fixture.place, "t1", 0);
    let marked: Vec<(bool, String)> = frames
        .iter()
        .scan(false, |raw, frame| {
            Some(match frame {
                Frame::Mode(mode) => {
                    *raw = mode.raw;
                    None
                }
                Frame::Out(bytes) => Some((*raw, String::from_utf8_lossy(bytes).into_owned())),
                _ => None,
            })
        })
        .flatten()
        .collect();
    assert_eq!(
        marked,
        [
            (false, "cooked".to_owned()),
            (true, "raw".to_owned()),
            (false, "bye".to_owned())
        ]
    );

    // A reader that starts inside the raw stretch is told so first.
    let mut later = Client::connect(&fixture.place)
        .unwrap()
        .read("t1", 7)
        .unwrap();
    assert_eq!(
        later.frame().unwrap(),
        Frame::Mode(super::wire::Mode { raw: true })
    );
    assert_eq!(later.frame().unwrap(), Frame::Out(b"aw".to_vec()));
}

#[test]
fn one_terminal_ending_leaves_the_others_running() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    client.start(shell("ends", "r1", "exit 0")).unwrap();
    client.start(shell("stays", "r2", "sleep 5")).unwrap();
    read_to_exit(&fixture.place, "ends", 0);

    let listed = client.list().unwrap();
    let exited: Vec<_> = listed
        .iter()
        .map(|held| (held.terminal.as_str(), held.exit.is_some()))
        .collect();
    assert_eq!(exited, [("ends", true), ("stays", false)]);

    assert!(client.forget("stays").is_err());
    client.forget("ends").unwrap();
    assert_eq!(client.list().unwrap().len(), 1);
}

#[test]
fn a_holder_exits_after_its_last_child() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    client.start(shell("t1", "r1", "exit 0")).unwrap();
    drop(client);

    assert_eq!(fixture.holder.join().unwrap(), Served::Finished);
    assert!(!fixture.place.socket.exists());
    assert!(Client::connect(&fixture.place).is_err());
}

#[test]
fn an_unreadable_request_is_answered_and_the_connection_stays() {
    let fixture = holder();
    let mut client = Client::connect(&fixture.place).unwrap();
    let answer = client.request(&Request::Resize {
        terminal: "missing".into(),
        rows: 1,
        cols: 1,
    });
    assert!(matches!(answer.unwrap(), Answer::Error { .. }));
    assert!(client.list().unwrap().is_empty());
}

#[test]
fn a_holder_started_from_a_replaced_executable_fails_at_once_naming_both_builds() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::Builder::new()
        .prefix("lfh")
        .tempdir_in("/tmp")
        .unwrap();
    let place = Place {
        socket: directory.path().join("holder.sock"),
        lock: directory.path().join("holder.lock"),
        state: directory.path().join("state"),
    };
    let replaced = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    let executable = directory.path().join("lf");
    std::fs::write(&executable, format!("#!/bin/sh\necho \"$$ {replaced}\"\n")).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    super::client::HOLDER_EXECUTABLE.set(Some(executable.clone()));

    let error = Client::ensure(&place, BUILD).unwrap_err().to_string();

    // The 20s wait for the socket ends in "is not answering" instead.
    assert!(error.contains(&replaced[..12]), "{error}");
    assert!(error.contains(&BUILD[..12]), "{error}");
    assert!(error.contains(&executable.display().to_string()), "{error}");
}

#[test]
fn a_holder_exits_and_hangups_children_when_its_home_is_removed() {
    let runtime = tempfile::Builder::new()
        .prefix("lfh")
        .tempdir_in("/tmp")
        .unwrap();
    let home = tempfile::Builder::new()
        .prefix("lfh-home")
        .tempdir_in("/tmp")
        .unwrap();
    let place = Place {
        socket: runtime.path().join("holder.sock"),
        lock: runtime.path().join("holder.lock"),
        state: home.path().join("state"),
    };
    let (ready, listening) = std::sync::mpsc::channel();
    let served = place.clone();
    let home_path = home.path().to_path_buf();
    let holder = std::thread::spawn(move || {
        super::serve_for_home(&served, BUILD, Some(&home_path), move || {
            ready.send(()).unwrap();
        })
        .unwrap()
    });
    listening.recv_timeout(Duration::from_secs(5)).unwrap();

    let armed = runtime.path().join("armed");
    let hup = runtime.path().join("hup");
    let script = format!(
        "trap 'printf got-hup > \"{}\"; exit 0' HUP; printf armed > \"{}\"; while :; do sleep 1; done",
        hup.display(),
        armed.display()
    );
    let mut client = Client::connect(&place).unwrap();
    client.start(shell("t1", "r1", &script)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !armed.exists() {
        assert!(Instant::now() < deadline, "child did not arm HUP trap");
        std::thread::sleep(Duration::from_millis(20));
    }
    // Live home keeps the holder running past multiple HOME_CHECK intervals.
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(client.list().unwrap().len(), 1);
    drop(client);

    drop(home);
    assert_eq!(holder.join().unwrap(), Served::Finished);
    assert!(!place.socket.exists());

    let deadline = Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(&hup).as_deref().ok() != Some("got-hup") {
        assert!(
            Instant::now() < deadline,
            "child did not receive SIGHUP after home removal"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
