//! Relay terminal output and viewer input across a socket or command pipe.

use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use loopflow_model::id::{LfSessionId, TerminalId};

use super::connection::Connector;
use super::input::{self, Paste};
use super::wire::{
    self, Close, CloseReason, Decoder, Event, Outgoing, Reply, Request, Scanner, Tag,
};
use super::{
    answer_open, connection, focus_reports, initial_focus, pass_open, registry, relay_command,
    send, send_frame, size, stream, tty_name, wait_for_activity, ViewerTerminal, ATTACH_TIMEOUT,
    COMMAND_ATTACH_TIMEOUT, HEARTBEAT_INTERVAL, HEARTBEAT_TIMEOUT, RELAY_FOCUSED_ENV,
    RELAY_PREVIEW_ENV, STREAM_ENV,
};

/// A `--json` relay whose stdout is no terminal keeps stdout for the Session
/// record printed after relaying; the held terminal's bytes go to stderr.
pub(super) static STDOUT_HOLDS_RECORD: AtomicBool = AtomicBool::new(false);

/// Relay this terminal to a held terminal: socket in, terminal out.
pub fn relay(id: &TerminalId, session: Option<&LfSessionId>, json: bool) -> Result<()> {
    if std::env::var_os(STREAM_ENV).is_some() {
        return stream::bridge(id);
    }
    if json && !io::stdout().is_terminal() {
        STDOUT_HOLDS_RECORD.store(true, Ordering::Relaxed);
    }
    let preview = std::env::var(RELAY_PREVIEW_ENV).ok();
    std::env::remove_var(RELAY_PREVIEW_ENV);
    let terminal = if let Some(screen) = preview {
        let terminal = ViewerTerminal::enter()?;
        terminal
            .state
            .lock()
            .expect("viewer terminal lock poisoned")
            .modes
            .alternate_screen = screen == "alternate";
        Some(terminal)
    } else {
        None
    };
    let mut input = RelayInput::new(initial_focus(false));
    std::env::remove_var(RELAY_FOCUSED_ENV);
    if attach_with_terminal(id, session, terminal, &mut input)? != Some(CloseReason::Replaced) {
        return Ok(());
    }
    // A Session can move while this view is attached. Desktop reopens by
    // Session through its own connection UI.
    let Some(session) = session.filter(|_| std::env::var_os("LF_SERVER_STATUS").is_none()) else {
        return Ok(());
    };
    // An unreadable store leaves this view ended, as it was before the read.
    let running = crate::journal::process_ledger()
        .ok()
        .and_then(|store| store.session_terminal(session.as_str()).ok().flatten());
    match running.filter(|running| running != id) {
        Some(running) => attach_with_terminal(
            &running,
            Some(session),
            None,
            &mut RelayInput::new(input.focused),
        )
        .map(drop),
        None => Ok(()),
    }
}

/// The held terminal's PTY position the screen shows and the partial event
/// scanner describe one view. A fresh attachment replaces both together.
#[derive(Default)]
struct RelayOutput {
    /// The PTY position shown on screen, until the relay draws over it.
    position: Option<u64>,
    scanner: Option<Scanner>,
    /// The attachment in flight requested a continuation.
    continuing: bool,
}

impl RelayOutput {
    /// The screen continues from the PTY position it shows, or repaints.
    fn attachment(&mut self, (rows, cols): (u16, u16), focused: bool) -> Request {
        self.continuing = self.position.is_some();
        if !self.continuing {
            self.scanner = None;
        }
        Request::Attach {
            rows,
            cols,
            focused: Some(focused),
            name: tty_name(libc::STDIN_FILENO),
            from: self.position,
        }
    }

    /// Whether this acknowledgement continues the screen from a position.
    fn acknowledged(&mut self, nonce: &str) -> bool {
        let continued = std::mem::take(&mut self.continuing);
        match &mut self.scanner {
            // A continuation is a new viewer with its own nonce.
            Some(scanner) if continued => scanner.renonce(nonce),
            Some(_) => {}
            None => self.scanner = Some(Scanner::new(nonce)),
        }
        continued
    }

    /// The relay drew into the screen itself: it no longer shows a PTY
    /// position, so the next recovery repaints it.
    fn drew(&mut self) {
        self.position = None;
    }
}

/// Terminals answer queries in order, so once a terminal answers this
/// status report every answer it owed replayed output has arrived.
const FENCE: &[u8] = b"\x1b[5n";
const FENCE_ANSWER: &[u8] = b"\x1b[0n";
/// How long a terminal that never answers `FENCE` holds input back.
const FENCE_WAIT: Duration = Duration::from_secs(1);

/// A view catching up from a position replays output whose queries were
/// answered long ago; its terminal answers them again. Nothing it reads
/// reaches the agent until that is over.
#[derive(Debug)]
enum Replay {
    Live,
    /// Replayed output is still arriving.
    Replaying,
    /// The stream is live; the terminal's answers end with `FENCE_ANSWER`.
    Fenced {
        matched: usize,
        until: Instant,
    },
}

impl Replay {
    fn fenced() -> Self {
        Self::Fenced {
            matched: 0,
            until: Instant::now() + FENCE_WAIT,
        }
    }

    /// Only input after the replay fence reaches the agent.
    fn pass<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        let matched = match self {
            Self::Live => return bytes,
            Self::Replaying => return &[],
            Self::Fenced { matched, .. } => matched,
        };
        for (i, byte) in bytes.iter().enumerate() {
            if *byte == FENCE_ANSWER[*matched] {
                *matched += 1;
                if *matched == FENCE_ANSWER.len() {
                    *self = Self::Live;
                    return &bytes[i + 1..];
                }
            } else {
                *matched = usize::from(*byte == FENCE_ANSWER[0]);
            }
        }
        &[]
    }

    fn expired(&self) -> bool {
        matches!(self, Self::Fenced { until, .. } if Instant::now() >= *until)
    }
}

pub(super) struct RelayInput {
    focused: bool,
    paste: Paste,
}

impl RelayInput {
    pub(super) fn new(focused: bool) -> Self {
        Self {
            focused,
            paste: Paste::default(),
        }
    }

    fn observe_keys(&mut self, bytes: &[u8]) {
        if !self.focused && input::keys(bytes).next().is_some() {
            self.focused = true;
        }
    }

    pub(super) fn discard(&mut self, bytes: &[u8]) {
        self.paste.observe(bytes);
        for (input, report) in focus_reports(bytes) {
            self.observe_keys(input);
            if let Some(focused) = report {
                self.focused = focused;
            }
        }
    }

    fn forward(
        &mut self,
        bytes: &[u8],
        socket: &mut impl Write,
        replay: &mut Replay,
        resume_input: &mut bool,
    ) -> Result<()> {
        // Keep observing focus and paste framing after a write fails, for reconnect.
        let mut sent = Ok(());
        for (input, report) in focus_reports(bytes) {
            let typed = replay.pass(input);
            self.paste.observe(&input[..input.len() - typed.len()]);
            if !typed.is_empty() {
                self.observe_keys(typed);
                if std::mem::take(resume_input) {
                    let framing = self.paste.resume();
                    if !framing.is_empty() {
                        sent = sent.and_then(|()| send_frame(socket, Tag::Input, &framing));
                    }
                }
                self.paste.observe(typed);
                sent = sent.and_then(|()| send_frame(socket, Tag::Input, typed));
            }
            if let Some(focused) = report {
                self.focused = focused;
                sent = sent.and_then(|()| send(socket, Request::Focus { focused }));
            }
        }
        sent
    }
}

/// A view of a held terminal always outlives its server connection.
pub(super) fn attach_with_terminal(
    id: &TerminalId,
    session: Option<&LfSessionId>,
    terminal: Option<ViewerTerminal>,
    input: &mut RelayInput,
) -> Result<Option<CloseReason>> {
    let mut route = None;
    let socket = if let Some(mut status) = connection::Status::from_env() {
        let connector = Connector::Local(
            id.clone(),
            session
                .context("A server-bridged terminal relay names its Session (`--session`)")?
                .clone(),
        );
        let Some((socket, recovering)) = status.connect(&connector, true, input)? else {
            return Ok(None);
        };
        route = Some(RelayRoute {
            status,
            connector,
            recovering,
        });
        socket
    } else {
        let first = match registry::connect(id) {
            Err(error) if error.is::<registry::Waiting>() => reconnect_held(id, input),
            result => result.map(Some),
        };
        match first {
            Ok(Some(socket)) => socket,
            Ok(None) => return Ok(None),
            Err(error) => {
                drop(terminal);
                return finish_local_view(id, session, input.focused, error);
            }
        }
    };
    view(
        stream::Stream::socket(socket)?,
        Some((id, session)),
        route,
        terminal,
        ATTACH_TIMEOUT,
        input,
        None,
    )
}

#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum TicketView<'a> {
    Shell,
    Session(&'a ReturnCommand),
}

/// View a terminal ticket redeemed on this Machine's server. A viewer on
/// another Machine (`LF_VIEWER_STREAM`) receives the protocol itself.
/// Desktop asks for a fresh bridge to the same terminal on interruption.
pub fn relay_socket(
    socket: UnixStream,
    target: TicketView<'_>,
    attach: impl Fn() -> Result<Option<UnixStream>> + Send + Sync + 'static,
) -> Result<()> {
    if std::env::var_os(STREAM_ENV).is_some() {
        return stream::bridge_socket(socket);
    }
    // A Desktop pane on a terminal of another Machine reads its readiness
    // here, as it does from a local viewer; only the reconnect route differs.
    view(
        stream::Stream::socket(socket)?,
        None,
        connection::Status::from_env().map(|status| RelayRoute {
            status,
            connector: match target {
                TicketView::Session(_) => Connector::Remote(std::sync::Arc::new(attach)),
                TicketView::Shell => Connector::Shell(std::sync::Arc::new(attach)),
            },
            recovering: false,
        }),
        None,
        COMMAND_ATTACH_TIMEOUT,
        &mut RelayInput::new(initial_focus(false)),
        match target {
            TicketView::Session(returns) => Some(returns),
            TicketView::Shell => None,
        },
    )
    .map(drop)
}

/// A terminal on another Machine says how to return there (`lf resume <id>`);
/// its viewer here shows the command that works from here instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnCommand {
    pub owner: String,
    pub here: String,
}

impl ReturnCommand {
    /// The Session's own return command, as its Machine prints it.
    pub fn for_session(session: &str, here: String) -> Self {
        Self {
            owner: format!("lf resume {session}"),
            here,
        }
    }

    fn rewrite(returns: Option<&Self>, text: &str) -> String {
        returns.map_or_else(
            || text.to_owned(),
            |returns| text.replace(&returns.owner, &returns.here),
        )
    }

    /// The owner's native client prints its leave line ("Continue with: lf
    /// resume <id>") into the terminal as one write, so it arrives in one chunk.
    fn rewrite_bytes<'a>(returns: Option<&Self>, bytes: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        let Some(returns) = returns else {
            return std::borrow::Cow::Borrowed(bytes);
        };
        let from = returns.owner.as_bytes();
        let find = |rest: &[u8]| rest.windows(from.len()).position(|window| window == from);
        if find(bytes).is_none() {
            return std::borrow::Cow::Borrowed(bytes);
        }
        let mut out = Vec::with_capacity(bytes.len());
        let mut rest = bytes;
        while let Some(at) = find(rest) {
            out.extend_from_slice(&rest[..at]);
            out.extend_from_slice(returns.here.as_bytes());
            rest = &rest[at + from.len()..];
        }
        out.extend_from_slice(rest);
        std::borrow::Cow::Owned(out)
    }
}

/// View the existing protocol over a command's stdin/stdout, such as SSH.
/// The destination forwards bytes to its held terminal and creates no
/// terminal here.
pub fn relay_over(argv: &[String], unfocused: bool) -> Result<()> {
    let (program, args) = argv
        .split_first()
        .context("Viewer transport command is missing")?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .process_group(0)
        .spawn()
        .context("start viewer transport")?;
    let group = crate::os_process::ProcessGroupGuard::new(child.id());
    let result = (|| {
        let stream = stream::Stream::new(
            OwnedFd::from(child.stdout.take().expect("piped transport stdout")).into(),
            OwnedFd::from(child.stdin.take().expect("piped transport stdin")).into(),
        )?;
        view(
            stream,
            None,
            None,
            None,
            COMMAND_ATTACH_TIMEOUT,
            &mut RelayInput::new(initial_focus(unfocused)),
            None,
        )
    })();
    // Leave is already written, but SSH must forward it before we stop its
    // process. A failed/unresponsive connection instead uses ordinary absence.
    if result.is_ok() {
        let _ = crate::os_process::wait_for_exit(&mut child, Some(Duration::from_secs(2)), || {});
    }
    group.terminate();
    let _ = child.wait();
    result.map(drop)
}

/// Desktop keeps the same recovery route for the lifetime of the view.
struct RelayRoute {
    status: connection::Status,
    connector: Connector,
    /// The first connection already failed once; attach as a recovery.
    recovering: bool,
}

// Rex resolves its location through subprocesses. Never wait for them on the byte path.
fn viewer_placement() -> std::sync::Arc<std::sync::OnceLock<Option<String>>> {
    use crate::terminal_host::{current_placement, in_rex};
    let placement = std::sync::Arc::new(std::sync::OnceLock::new());
    if in_rex() {
        let result = placement.clone();
        let _ = std::thread::Builder::new()
            .name("rex-location".into())
            .spawn(move || {
                result.get_or_init(current_placement);
            })
            .inspect_err(|error| tracing::debug!(%error, "cannot resolve Rex placement"));
    } else {
        placement.get_or_init(current_placement);
    }
    placement
}

fn view(
    mut socket: stream::Stream,
    local: Option<(&TerminalId, Option<&LfSessionId>)>,
    mut route: Option<RelayRoute>,
    mut terminal: Option<ViewerTerminal>,
    attach_timeout: Duration,
    input: &mut RelayInput,
    returns: Option<&ReturnCommand>,
) -> Result<Option<CloseReason>> {
    let placement = local.map(|_| viewer_placement());
    let mut placement_sent = false;
    let can_reconnect = local.is_some() || route.is_some();
    let mut recovering = route.as_ref().is_some_and(|route| route.recovering);
    let mut resume_input = true;
    let mut acknowledgement_deadline = Some(Instant::now() + attach_timeout);
    let mut previous_size = size();
    let mut output = RelayOutput::default();
    let initial = send(&mut socket, output.attachment(previous_size, input.focused));
    let mut interrupted = match initial {
        Ok(()) => None,
        Err(error) if can_reconnect => Some(error.to_string()),
        Err(error) => return Err(error),
    };
    let mut decoder = Decoder::default();
    let mut attached = false;
    let mut reports_focus = false;
    let mut returning = None;
    let mut stdin_open = true;
    let mut title = crate::terminal_title::HostTitle::default();
    let mut heartbeat = Instant::now() + HEARTBEAT_INTERVAL;
    let mut child_code = 0;
    let mut last_response = Instant::now();
    let mut replay = Replay::Live;
    loop {
        if replay.expired() {
            replay = Replay::Live;
        }
        if route.as_ref().is_some_and(|route| route.status.closed()) {
            return Ok(None);
        }
        if let Some(reason) = interrupted.take() {
            // Close the old bridge before asking the terminal for its free claims.
            socket.shutdown();
            let next = if let Some(route) = &mut route {
                route
                    .status
                    .connect(&route.connector, false, input)?
                    .map(|(socket, _)| socket)
            } else {
                let (held, session) = local.context("only a known terminal reconnects")?;
                tracing::debug!(%reason, terminal = %held, "view reconnecting");
                match reconnect_held(held, input) {
                    Ok(next) => next,
                    Err(error) => {
                        drop(terminal.take());
                        return finish_local_view(held, session, input.focused, error);
                    }
                }
            };
            let Some(next) = next else {
                return Ok(None);
            };
            socket = stream::Stream::socket(next)?;
            last_response = Instant::now();
            heartbeat = last_response + HEARTBEAT_INTERVAL;
            decoder = Decoder::default();
            attached = false;
            returning = None;
            placement_sent = false;
            reports_focus = false;
            recovering = true;
            resume_input = true;
            previous_size = size();
            if let Err(error) = send(&mut socket, output.attachment(previous_size, input.focused)) {
                interrupted = Some(error.to_string());
                continue;
            }
            acknowledgement_deadline = Some(Instant::now() + attach_timeout);
        }
        if Instant::now() >= heartbeat {
            heartbeat = Instant::now() + HEARTBEAT_INTERVAL;
            if let Err(error) = send(&mut socket, Request::Controlled { ready: None }) {
                if !can_reconnect {
                    return Err(error);
                }
                interrupted = Some(error.to_string());
                continue;
            }
        }
        if acknowledgement_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            if can_reconnect {
                interrupted =
                    Some("Attachment was not acknowledged; its outcome is unknown".to_owned());
                continue;
            }
            bail!("Held terminal did not acknowledge attachment; outcome is unknown, no provider was restarted and no input was replayed");
        }
        let mut fds = wait_for_view(
            &socket,
            stdin_open && (attached || (terminal.is_some() && acknowledgement_deadline.is_none())),
        )?;
        if fds[0].revents != 0 {
            let mut bytes = [0; 16384];
            let n = match socket.read(&mut bytes) {
                Ok(n) if n != 0 => n,
                result if can_reconnect => {
                    interrupted = Some(match result {
                        Err(error) => error.to_string(),
                        _ => "The bridge closed".to_owned(),
                    });
                    continue;
                }
                Ok(_) => bail!("Held terminal disconnected; outcome is unknown"),
                Err(error) => return Err(error.into()),
            };
            last_response = Instant::now();
            decoder.extend(&bytes[..n]);
            while let Some((tag, payload)) = decoder.next()? {
                match tag {
                    Tag::Reply | Tag::Aside | Tag::Close | Tag::Position => {}
                    Tag::Snapshot => output.drew(),
                    _ => {
                        if let Some(position) = &mut output.position {
                            *position += payload.len() as u64;
                        }
                    }
                }
                let pieces = match tag {
                    Tag::Close => {
                        let close: Close = serde_json::from_slice(&payload)?;
                        let message = match close.reason {
                            CloseReason::Finished => None,
                            CloseReason::Replaced => {
                                Some("Session terminal replaced; reattach by Session.")
                            }
                            CloseReason::Retired => {
                                Some("Session terminal retired; resume when needed.")
                            }
                        };
                        if let Some(route) = &mut route {
                            route.status.ended(
                                message
                                    .or_else(|| route.connector.shell().then_some("Shell ended")),
                            );
                        }
                        if let Some(message) = message {
                            write_output(
                                &mut terminal,
                                2,
                                format!("\r\n{message}\r\n").as_bytes(),
                            )?;
                        }
                        return if child_code == 0 {
                            Ok(Some(close.reason))
                        } else {
                            Err(crate::process::CommandExit(child_code).into())
                        };
                    }
                    Tag::Reply => {
                        let reply: Outgoing = serde_json::from_slice(&payload)?;
                        match reply.reply {
                            Reply::Attached {
                                nonce,
                                terminal: is_terminal,
                                ..
                            } => {
                                acknowledgement_deadline = None;
                                attached = true;
                                let recovered = std::mem::take(&mut recovering);
                                let continued = output.acknowledged(&nonce);
                                replay = if continued {
                                    Replay::Replaying
                                } else {
                                    Replay::Live
                                };
                                if recovered || route.is_some() {
                                    discard_reconnect_input(input)?;
                                    fds[1].revents = 0;
                                }
                                // A continued screen shows the agent's output and nothing else.
                                if recovered && route.is_none() && !continued {
                                    output.drew();
                                    write_output(
                                        &mut terminal,
                                        2,
                                        b"\r\nReconnected to the same Session.\r\n",
                                    )?;
                                }
                                // A continued screen already shows the agent's modes
                                // and output up to its position; clearing it repaints.
                                if !continued {
                                    if let Some(terminal) = &mut terminal {
                                        terminal.handoff()?;
                                    }
                                }
                                reports_focus = is_terminal;
                                if is_terminal {
                                    if terminal.is_none() {
                                        terminal = Some(ViewerTerminal::enter()?);
                                    }
                                    let terminal = terminal.as_mut().expect("terminal entered");
                                    terminal.make_raw()?;
                                    // Focus retakes the size; the agent hears it only
                                    // when it asked for focus reports itself.
                                    if continued {
                                        terminal.ensure_focus_reporting()?;
                                    }
                                }
                                if let Some(route) = &mut route {
                                    route.status.connected(route.connector.shell());
                                }
                            }
                            Reply::Busy
                            | Reply::Controlled { .. }
                            | Reply::NativeEnded
                            | Reply::Accepted => {}
                        }
                        continue;
                    }
                    Tag::Snapshot if output.scanner.is_none() => {
                        // A destination may show retained history before a terminal
                        // is available. It grants no input or retention claim.
                        if terminal.is_none() {
                            terminal = Some(ViewerTerminal::enter()?);
                        }
                        terminal
                            .as_mut()
                            .expect("preview owns a terminal")
                            .write(1, &payload)?;
                        continue;
                    }
                    Tag::Snapshot | Tag::Out | Tag::Aside => output
                        .scanner
                        .as_mut()
                        .context("Held terminal streamed before acknowledging attachment")?
                        .scan(&payload),
                    Tag::Err => vec![wire::Piece::Bytes(payload)],
                    Tag::Position => {
                        output.position = Some(wire::parse_position(&payload)?);
                        Vec::new()
                    }
                    Tag::Request | Tag::Input => {
                        anyhow::bail!("unexpected transport frame")
                    }
                };
                let stream = if tag == Tag::Err { 2 } else { 1 };
                for piece in pieces {
                    let event = match piece {
                        wire::Piece::Bytes(bytes) => {
                            let bytes = ReturnCommand::rewrite_bytes(returns, &bytes);
                            write_output(&mut terminal, stream, &bytes)?;
                            continue;
                        }
                        wire::Piece::Event(_, event) => event,
                    };
                    match event {
                        Event::Resize { .. }
                        | Event::Theme { .. }
                        | Event::Owner { .. }
                        | Event::ProgramStatus { .. } => {}
                        Event::Title {
                            terminal,
                            workspace,
                        } => title.apply(crate::terminal_title::Names {
                            terminal,
                            workspace,
                        }),
                        Event::Directory { cwd } => {
                            if let Err(error) = std::env::set_current_dir(&cwd) {
                                tracing::debug!(%error, "viewer cannot enter execution directory");
                            }
                            if let Some(terminal) = &terminal {
                                terminal.retire_directory_on_restore();
                            }
                        }
                        Event::ChildExited { code } => {
                            child_code = code;
                        }
                        Event::Detached => {
                            // Detached on purpose: an SSH viewer must not read as lost.
                            let _ = send(&mut socket, Request::Leave);
                            return Ok(None);
                        }
                        Event::Return { mut detach } => {
                            // The agent may have exited with its final output and
                            // status still buffered. A readiness write cannot discard them.
                            let acknowledged = send(
                                &mut socket,
                                Request::Controlled {
                                    ready: Some(detach.clone()),
                                },
                            )
                            .inspect_err(|error| tracing::debug!(%error, "viewer readiness was not delivered"))
                            .is_ok();
                            detach.retain(|c| !c.is_control());
                            if returning
                                .replace(ReturnCommand::rewrite(returns, &detach))
                                .is_some()
                            {
                                continue;
                            }
                            // A tab launch succeeds only when this view is attached
                            // and its Session's native client is ready.
                            if attached && acknowledged {
                                answer_open("attached");
                            }
                            if let Some(route) = &mut route {
                                route.status.native_ready();
                            }
                            // This marker comes from the acknowledged live relay, never
                            // the terminal's saved screen. Desktop consumes it as readiness.
                            if attached && crate::session_record::current_terminal_id().is_some() {
                                write_output(&mut terminal, 1, b"\x1b]2;loopflow:input-ready\x07")?;
                            }
                        }
                        Event::Live => {
                            // The terminal's answer to the fence comes after
                            // every answer it owes the replayed output.
                            if matches!(replay, Replay::Replaying) {
                                replay = if terminal.is_some() {
                                    write_output(&mut terminal, 1, FENCE)?;
                                    Replay::fenced()
                                } else {
                                    Replay::Live
                                };
                            }
                        }
                        Event::Hint { text } => {
                            let text = ReturnCommand::rewrite(returns, &text);
                            if let Some(terminal) = &mut terminal {
                                output.drew();
                                terminal.write(2, format!("\r\n{text}\r\n").as_bytes())?;
                            } else {
                                eprintln!("{text}");
                            }
                        }
                    }
                }
                // Position ends the snapshot. Earlier chunks may reset modes
                // that later chunks restore.
                if reports_focus && tag != Tag::Snapshot {
                    if let Some(terminal) = &mut terminal {
                        terminal.ensure_focus_reporting()?;
                    }
                }
            }
        }
        if attached && returning.is_some() && !placement_sent {
            if let Some(placement) = placement.as_ref().and_then(|value| value.get()) {
                placement_sent = true;
                let _ = send(
                    &mut socket,
                    Request::Placement {
                        placement: placement.clone(),
                    },
                )
                .inspect_err(|error| tracing::debug!(%error, "viewer placement was not delivered"));
            }
        }
        // Drain available replies before judging an unanswered heartbeat.
        if acknowledgement_deadline.is_none() && last_response.elapsed() >= HEARTBEAT_TIMEOUT {
            if can_reconnect {
                interrupted = Some("The bridge stopped answering".to_owned());
                continue;
            }
            bail!("Held terminal stopped answering; outcome is unknown, no provider was restarted and no input was replayed");
        }
        if route.as_ref().is_some_and(|route| route.status.closed()) {
            return Ok(None);
        }
        if fds[1].revents != 0 {
            let mut bytes = [0; 8192];
            let n = io::stdin().read(&mut bytes)?;
            if n == 0 {
                stdin_open = false;
            } else if terminal.is_some() && input.paste.detaches(&bytes[..n]) {
                // Restore the terminal before saying how to return.
                drop(terminal.take());
                let _ = send(&mut socket, Request::Leave);
                if let Some(detach) = &returning {
                    // An inline client can leave the cursor mid-line.
                    eprintln!("\n{detach}");
                }
                return Ok(None);
            } else if attached {
                if let Err(error) =
                    input.forward(&bytes[..n], &mut socket, &mut replay, &mut resume_input)
                {
                    if !can_reconnect {
                        return Err(error);
                    }
                    // The write may have reached the terminal. Never retain or resend it.
                    interrupted = Some(error.to_string());
                    continue;
                }
            } else {
                input.discard(&bytes[..n]);
            }
        }
        let current_size = size();
        if terminal.is_some() && current_size != previous_size {
            previous_size = current_size;
            let resized = send(
                &mut socket,
                Request::Resize {
                    rows: current_size.0,
                    cols: current_size.1,
                },
            );
            if let Err(error) = resized {
                if !can_reconnect {
                    return Err(error);
                }
                interrupted = Some(error.to_string());
            }
        }
    }
}

/// Wait for a server to host the terminal again. Nothing is drawn: the
/// screen stays as the agent left it, and the server that takes the terminal
/// up paints its own. What is typed meanwhile is discarded; Ctrl+] closes.
fn wait_for_view(socket: &stream::Stream, read_keys: bool) -> io::Result<[libc::pollfd; 2]> {
    let mut fds = [
        libc::pollfd {
            fd: socket.input.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: if read_keys { 0 } else { -1 },
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    // SAFETY: poll receives a live array of exactly two descriptors.
    if unsafe { libc::poll(fds.as_mut_ptr(), 2, 250) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(fds)
}

fn reconnect_held(terminal: &TerminalId, input: &mut RelayInput) -> Result<Option<UnixStream>> {
    let mut fd = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut wait = Duration::from_millis(100);
    loop {
        match registry::connect(terminal) {
            Ok(socket) => {
                discard_reconnect_input(input)?;
                return Ok(Some(socket));
            }
            // A server answered: the terminal has ended, or another build hosts it.
            Err(error)
                if error.is::<crate::engine::Error>() || error.is::<registry::OtherRevision>() =>
            {
                return Err(error)
            }
            Err(_) => {}
        }
        let until = Instant::now() + wait;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            fd.revents = 0;
            wait_for_activity(std::slice::from_mut(&mut fd), Some(left));
            if fd.revents == 0 {
                continue;
            }
            let mut bytes = [0; 8192];
            match io::stdin().read(&mut bytes) {
                Ok(0) => fd.fd = -1, // poll ignores closed input while the retry timer runs.
                Ok(n) => {
                    if io::stdin().is_terminal() && input.paste.detaches(&bytes[..n]) {
                        return Ok(None);
                    }
                    input.discard(&bytes[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        wait = (wait * 2).min(Duration::from_secs(2));
    }
}

/// Set on a view that replaced one of another build, so that meeting another
/// revision again ends it instead of starting a third.
const REPLACED_ENV: &str = "LF_VIEW_REPLACED";

/// A server of another build hosts `host`: become the installed lf as a fresh
/// view of the same terminal. A fresh view repaints from that server's screen,
/// so no position crosses builds. The agent keeps running either way; a view
/// that cannot be replaced ends with one line.
fn replace_view(
    terminal: &TerminalId,
    session: Option<&LfSessionId>,
    focused: bool,
    skew: &registry::OtherRevision,
) -> Result<()> {
    let failure = if std::env::var_os(REPLACED_ENV).is_some() {
        "the installed lf is this build".to_owned()
    } else {
        match crate::os_process::resolve_lf_binary() {
            Ok(lf) => {
                let mut command = relay_command(lf, terminal, session, focused);
                command.env(REPLACED_ENV, "1");
                crate::journal::carry_across_exec(&mut command)?;
                pass_open(&mut command);
                command.exec().to_string()
            }
            Err(error) => error.to_string(),
        }
    };
    bail!("{skew} and {failure}; the agent keeps running. Run lf install, then lf session resume --terminal {terminal}")
}

/// An exit can reach the store before the first viewer or between connections.
fn finish_local_view(
    terminal: &TerminalId,
    session: Option<&LfSessionId>,
    focused: bool,
    error: anyhow::Error,
) -> Result<Option<CloseReason>> {
    if let Some(skew) = error.downcast_ref::<registry::OtherRevision>() {
        return replace_view(terminal, session, focused, skew).map(|_| None);
    }
    let Some(data) = error
        .downcast_ref::<crate::engine::Error>()
        .and_then(|error| error.data.as_ref())
    else {
        return Err(error);
    };
    let Some(code) = data["exit_code"]
        .as_u64()
        .and_then(|code| u8::try_from(code).ok())
    else {
        return Err(error);
    };
    if code == 0 {
        return Ok(None);
    }
    if let Some(provider) = data["provider"].as_str() {
        eprintln!("\n{}", crate::harness::exit::exit_line(provider, code));
    }
    Err(crate::process::CommandExit(code).into())
}

pub(super) fn discard_reconnect_input(input: &mut RelayInput) -> io::Result<()> {
    let mut fd = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    // Drain queued keys and terminal reports, including keys typed during the
    // handshake. This is never an input queue to replay on the next connection.
    loop {
        // SAFETY: poll borrows one live descriptor entry for the duration of the call.
        if unsafe { libc::poll(&mut fd, 1, 0) } <= 0 || fd.revents == 0 {
            return Ok(());
        }
        let mut bytes = [0; 8192];
        let n = io::stdin().read(&mut bytes)?;
        input.discard(&bytes[..n]);
        if n == 0 {
            return Ok(());
        }
    }
}

fn write_output(terminal: &mut Option<ViewerTerminal>, stream: u8, bytes: &[u8]) -> io::Result<()> {
    if let Some(terminal) = terminal {
        terminal.write(stream, bytes)
    } else if stream == 2 || STDOUT_HOLDS_RECORD.load(Ordering::Relaxed) {
        io::stderr().write_all(bytes)?;
        io::stderr().flush()
    } else {
        io::stdout().write_all(bytes)?;
        io::stdout().flush()
    }
}

#[cfg(test)]
mod tests {
    use super::{wire, RelayOutput, Replay};

    /// A remote Session's leave line names the command that works on this Machine.
    #[test]
    fn a_remote_leave_line_names_this_machines_command() {
        let returns = super::ReturnCommand::for_session("abc", "lf open --task t1".into());
        let line = "\r\nLeft “t1”. Continue with: lf resume abc\r\n".as_bytes();
        assert_eq!(
            &*super::ReturnCommand::rewrite_bytes(Some(&returns), line),
            "\r\nLeft “t1”. Continue with: lf open --task t1\r\n".as_bytes()
        );
        assert_eq!(&*super::ReturnCommand::rewrite_bytes(None, line), line);
    }

    #[test]
    fn a_catching_up_views_terminal_answers_never_reach_the_agent() {
        // Replayed output is still arriving: whatever the terminal says waits.
        let mut catching = Replay::Replaying;
        assert_eq!(catching.pass(b"\x1b[12;1R"), b"");
        // Late answers to replayed queries, then the fence's answer split
        // across reads, then the first key typed after it.
        let mut catching = Replay::fenced();
        assert_eq!(catching.pass(b"\x1b[3;1R\x1b[?62;22c\x1b"), b"");
        assert_eq!(catching.pass(b"[0"), b"");
        assert_eq!(catching.pass(b"nls\r"), b"ls\r");
        let mut catching = Replay::fenced();
        assert_eq!(catching.pass(b"\x1b\x1b[0n"), b"");
        assert_eq!(catching.pass(b"x"), b"x");
    }

    #[test]
    fn a_held_screen_the_relay_drew_into_is_refreshed_not_continued() {
        let attachment = |request: wire::Request| match request {
            wire::Request::Attach { from, focused, .. } => (from, focused),
            other => panic!("not an attachment: {other:?}"),
        };
        for focused in [false, true] {
            let mut output = RelayOutput {
                position: Some(42),
                ..RelayOutput::default()
            };
            assert_eq!(
                attachment(output.attachment((24, 80), focused)),
                (Some(42), Some(focused))
            );
            output.acknowledged("nonce");
            output.drew();
            assert_eq!(
                attachment(output.attachment((24, 80), focused)),
                (None, Some(focused))
            );
        }
    }
}
