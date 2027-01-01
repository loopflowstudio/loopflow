//! One held terminal's execution as the Machine server hosts it: its viewers,
//! every one of which may type, who sizes it, the retained screen, queued input, the
//! native client's return line and exit settlement. The execution itself is
//! behind [`Source`], the holder's socket.

use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};

use crate::harness::exit::ExitSettlement;
use loopflow_model::id::TerminalId;

use super::held::Source;
use super::input::{self, PendingInput, PromptEdit};
use super::live_tail::{ScreenObserver, ScreenSender};
use super::registry::{CycleReadiness, DraftBoundary, ProviderReceipt, StoreWork};
use super::wire::{CloseReason, Event, Incoming, Reply, Request, Tag};
use super::{
    close_viewers, dimensions, end_viewers, lifetime, native, output, place_events,
    provider_exit_code, publish_reports, snapshot, viewer_hold, Settling, Sizing, Span, Viewer,
    HEARTBEAT_TIMEOUT, LIMIT,
};
use loopflow_storage::sqlite::ViewerHold;

const VIEWER_RECONNECT_GRACE: Duration = Duration::from_secs(10);
const NUDGE: Duration = Duration::from_millis(400);

/// PTY output read from the holder, with the line discipline it was written under.
pub(super) struct Chunk {
    pub bytes: Vec<u8>,
    /// The terminal was raw (no line editing) when this was read.
    pub raw: bool,
    /// The PTY position after these bytes.
    pub end: u64,
}

/// What one pass over a hosted execution came to.
pub enum Pass {
    Continue,
    /// The execution ended with this code and its viewers have its last
    /// output. Records still being written come back to be waited for.
    Ended(u8, Option<Settling>),
}

#[derive(Debug)]
pub(super) struct LocalPlacement {
    order: u64,
    // A plain local terminal explicitly clears placement. Remote views send no report.
    terminal: Option<String>,
}

impl LocalPlacement {
    fn record(&self, worker: &mpsc::Sender<StoreWork>, exit: &ExitSettlement) {
        let _ = worker.send(StoreWork::ViewerPlacement {
            session: exit.session.clone(),
            attachment: exit.attachment.clone(),
            placement: self.terminal.clone(),
        });
    }
}

pub(super) struct Hosted {
    id: TerminalId,
    viewers: Vec<Viewer>,
    placement_order: u64,
    /// The view whose input last reached the provider, which ends its paste if
    /// it leaves mid-way.
    writer: Option<String>,
    sizing: Sizing,
    size: (u16, u16),
    grid_revision: u64,
    pending_input: PendingInput,
    output: Box<output::Output>,
    screen: Option<ScreenObserver>,
    exit: Option<(u8, Instant)>,
    client: Option<native::NativeClient>,
    announced: bool,
    attached: bool,
    viewing: lifetime::Viewing,
    reconnect_until: Option<Instant>,
    close_reason: CloseReason,
    /// Wakes the host's descriptor wait from another thread.
    waker: UnixStream,
    settling: Option<Settling>,
    observed_hold: Option<ViewerHold>,
    exit_record: Option<ExitSettlement>,
    /// The exec'd native client's attachment, checked off the byte path.
    attachment: Arc<lifetime::Client>,
    /// Where that client's conversation moved, once the watcher saw it go.
    departure: Option<String>,
    directory: PathBuf,
    title: crate::terminal_title::OutputTitle,
    /// The Program Status viewers were last sent.
    reported_status: Option<loopflow_model::program_status::Records>,
    /// Rebuild an adopted screen through this PTY position before admitting
    /// viewers. Queries through this position have already had their chance.
    replayed_through: Option<u64>,
    nudge_restore_at: Option<Instant>,
    reported_focus: Option<bool>,
    /// Last viewer edit awaiting a matching turn boundary.
    draft: Option<(Instant, PromptEdit)>,
}

/// The threads the Machine server's held terminals share: viewing records
/// and Session-name reads.
#[derive(Debug)]
pub(super) struct Watchers {
    lifetime: lifetime::Watcher,
    titles: crate::terminal_title::TitleReader,
}

impl Watchers {
    pub fn spawn() -> Self {
        Self {
            lifetime: lifetime::Watcher::spawn(),
            titles: crate::terminal_title::TitleReader::spawn(),
        }
    }
}

impl Hosted {
    /// Host the execution known as `id`. `waker` wakes the host's wait when
    /// a settlement or a moved client has something for it.
    pub fn new(
        id: TerminalId,
        directory: PathBuf,
        waker: UnixStream,
        watchers: &Watchers,
    ) -> Result<Self> {
        let attachment = Arc::new(lifetime::Client::default());
        let viewing =
            watchers
                .lifetime
                .watch(id.clone(), waker.try_clone()?, Arc::clone(&attachment));
        let title = crate::terminal_title::OutputTitle::new(
            id.clone(),
            waker.try_clone()?,
            watchers.titles.clone(),
        );
        let mut hosted = Self {
            viewers: Vec::new(),
            placement_order: 0,
            writer: None,
            sizing: Sizing::default(),
            size: (24, 80),
            grid_revision: 0,
            pending_input: PendingInput::default(),
            output: Box::new(output::Output::new()),
            screen: None,
            exit: None,
            client: None,
            announced: false,
            attached: false,
            viewing,
            reconnect_until: None,
            close_reason: CloseReason::Finished,
            waker,
            settling: None,
            observed_hold: None,
            exit_record: None,
            attachment,
            departure: None,
            directory,
            title,
            reported_status: None,
            replayed_through: None,
            nudge_restore_at: None,
            reported_focus: None,
            draft: None,
            id,
        };
        hosted.read_provider();
        Ok(hosted)
    }

    /// Take up a terminal already running at `rows` by `cols` whose output
    /// through PTY position `through` is replayed from its ring: the screen is
    /// built at the size its program last drew for.
    pub fn take_up(
        &mut self,
        rows: u16,
        cols: u16,
        start: u64,
        through: u64,
        previous: Option<ViewerHold>,
    ) {
        self.observed_hold = previous;
        if matches!(previous, Some(ViewerHold::Viewed(_))) {
            self.reconnect_until = Some(Instant::now() + VIEWER_RECONNECT_GRACE);
        }
        self.size = dimensions(rows, cols);
        self.output.terminal.resize(self.size.0);
        if start != 0 {
            self.output.terminal.restart_at_gap();
        }
        self.replayed_through = (start < through).then_some(through);
    }

    pub fn replaying(&self) -> bool {
        self.replayed_through.is_some()
    }

    /// Reload the receipts when taking up a terminal or replacing its child.
    fn read_provider(&mut self) {
        self.exit_record = read_kept::<ProviderReceipt>(&self.directory.join(EXIT_RECORD))
            .map(|receipt| receipt.exit);
        self.attachment.set(self.exit_record.as_ref());
        if let Some(record) = &self.exit_record {
            self.output.directory(&record.cwd);
        }
        if let Some(started) = read_kept::<NativeStarted>(&self.directory.join(NATIVE_CLIENT)) {
            let mut client = native::NativeClient::new(started.exit, started.detach);
            if let (Some(exit), Some(update)) = (&self.exit_record, self.title.latest()) {
                client.rename(&exit.session, &update.session);
            }
            for viewer in self.viewers.iter_mut().filter(|viewer| viewer.attached) {
                viewer.ready = false;
                viewer.event(Event::Return {
                    detach: client.detach.clone(),
                });
            }
            self.client = Some(client);
        }
    }

    pub fn observe_screen(&mut self, sender: ScreenSender, child: &Source) {
        self.screen = Some(ScreenObserver::new(
            sender,
            self.size,
            &self.output.terminal,
        ));
        self.publish_screen(child);
    }

    pub fn stop_observing_screen(&mut self) {
        if let Some(mut screen) = self.screen.take() {
            screen.clear();
        }
    }

    fn publish_screen(&mut self, child: &Source) {
        if let Some(screen) = &mut self.screen {
            if self.exit.is_some() || child.drained() {
                screen.clear();
            } else if self.replayed_through.is_none() {
                screen.publish(
                    &self.id,
                    self.size,
                    self.grid_revision,
                    self.output.terminal.at_ground(),
                    Instant::now(),
                );
            }
        }
    }

    /// A connection that may become a viewer or carry the execution's requests.
    pub fn admit(&mut self, socket: UnixStream) {
        self.viewers.push(Viewer::new(socket));
    }

    /// The Program Status the execution has reported.
    pub fn program_status(&self) -> &loopflow_model::program_status::Records {
        self.output.terminal.program_status()
    }

    pub fn reset_draft(&mut self, boundary: DraftBoundary) {
        self.draft = self.draft.filter(|&(edited, key)| match boundary {
            DraftBoundary::Turn(at) => edited > at,
            DraftBoundary::SharedPrompt(at) => edited > at || key != PromptEdit::Enter,
        });
    }

    /// Its live views and the one sizing the terminal.
    pub fn viewers(&self) -> loopflow_model::contract::Viewers {
        loopflow_model::contract::Viewers {
            terminal_id: self.id.clone(),
            viewer_count: u32::try_from(self.viewers.iter().filter(|v| v.live()).count())
                .expect("fewer than u32::MAX views"),
            size_owner: self.sizing.id().map(str::to_owned),
        }
    }

    pub fn cycle_readiness(&self) -> CycleReadiness {
        if self.draft.is_some() || self.pending_input.in_paste() {
            CycleReadiness::Draft
        } else if !self.retiring()
            && self.exit.is_none()
            && self.settling.is_none()
            && self.pending_input.is_empty()
        {
            CycleReadiness::Ready
        } else {
            CycleReadiness::Unavailable
        }
    }

    fn viewed(&self) -> bool {
        self.reconnect_until.is_some() || self.viewers.iter().any(Viewer::live)
    }

    pub(super) fn ready_to_park(&self, idle_before: Option<i64>) -> bool {
        !self.replaying()
            && !self.viewed()
            && !self.viewers.iter().any(|viewer| {
                !viewer.attached && viewer.heartbeat_at.elapsed() < super::registry::ARRIVAL
            })
            && self.cycle_readiness() == CycleReadiness::Ready
            && !self.program_status().records.iter().any(|record| {
                record.state == loopflow_model::program_status::State::Working
            })
            // The store worker can lag the relay that just saw a viewer leave.
            && !matches!(
                (idle_before, self.observed_hold),
                (Some(cutoff), Some(ViewerHold::Absent(at))) if at > cutoff
            )
    }

    pub fn retiring(&self) -> bool {
        self.close_reason == CloseReason::Retired
    }

    pub fn pass(&mut self, child: &mut Source, worker: &mpsc::Sender<StoreWork>) -> Result<Pass> {
        let child_pid = child.pid();
        let previous_owner = self.sizing.id().map(str::to_owned);
        let mut theme_change = false;
        let mut attaching = Vec::new();
        let mut controlled = Vec::new();
        let mut close_notice = None;
        // A late pass may already have a heartbeat waiting on the socket.
        self.viewers.retain_mut(|viewer| viewer.read().is_ok());
        self.sizing.settle(&self.viewers);
        self.finish_departed_paste();
        {
            let Self {
                viewers,
                placement_order,
                writer,
                sizing,
                reported_focus,
                pending_input,
                output,
                client,
                exit_record,
                attached,
                draft,
                ..
            } = self;
            for index in 0..viewers.len() {
                let viewer = &mut viewers[index];
                let result = (|| -> Result<()> {
                    while let Some((tag, payload)) = viewer.decoder.next()? {
                        let request = match tag {
                            Tag::Input => {
                                // Every attached view types. Only the view that
                                // sizes the terminal answers the agent's queries:
                                // every view's terminal answers them.
                                if !viewer.attached {
                                    continue;
                                }
                                let typed = if sizing.held_by(viewer) {
                                    payload
                                } else {
                                    input::keys(&payload).collect()
                                };
                                if typed.is_empty() {
                                    continue;
                                }
                                // Another view's paste ends before this one types.
                                if writer.as_ref() != Some(&viewer.id) {
                                    pending_input.finish_paste();
                                }
                                anyhow::ensure!(
                                    pending_input.push(&typed),
                                    "Provider input is busy"
                                );
                                if input::keys(&typed).next().is_some() {
                                    output.terminal.acknowledge_results();
                                }
                                if let Some(edit) = input::prompt_edit(&typed) {
                                    let edit = if pending_input.in_paste() {
                                        PromptEdit::Edit
                                    } else {
                                        edit
                                    };
                                    *draft = Some((Instant::now(), edit));
                                }
                                *writer = Some(viewer.id.clone());
                                sizing.touch(viewer);
                                continue;
                            }
                            Tag::Request => serde_json::from_slice::<Incoming>(&payload)?,
                            _ => bail!("unexpected frame from viewer"),
                        };
                        let Incoming {
                            id: answers,
                            request,
                        } = request;
                        match request {
                            Request::CloseNotice { cause } => {
                                close_notice = Some((viewer.id.clone(), answers, cause));
                            }
                            Request::Focus { focused } if viewer.attached => {
                                if focused {
                                    sizing.touch(viewer);
                                }
                                if sizing.held_by(viewer)
                                    && output.terminal.focus_reporting()
                                    && *reported_focus != Some(focused)
                                {
                                    let report: &[u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
                                    if pending_input.push(report) {
                                        *reported_focus = Some(focused);
                                    }
                                }
                            }
                            Request::Placement { placement } => {
                                if viewer.attached
                                    && placement.as_ref().is_none_or(|value| value.len() <= 1024)
                                {
                                    *placement_order += 1;
                                    let report = viewer.placement.insert(LocalPlacement {
                                        order: *placement_order,
                                        terminal: placement,
                                    });
                                    if let Some(exit) = exit_record.as_ref() {
                                        report.record(worker, exit);
                                    }
                                }
                            }
                            Request::Controlled { ready } => {
                                if ready.is_some() {
                                    viewer.ready = viewer.attached && client.is_some();
                                }
                                controlled.push((index, answers));
                            }
                            Request::Attach {
                                rows,
                                cols,
                                name,
                                from,
                                focused,
                            } => {
                                *attached = true;
                                viewer.size = dimensions(rows, cols);
                                viewer.name = name;
                                viewer.from = from;
                                viewer.attached = true;
                                viewer.heartbeat_at = Instant::now();
                                attaching.push(viewer.id.clone());
                                sizing.attach(viewer, focused.unwrap_or(true));
                                viewer.reply(answers, viewer.attached_reply(sizing.id()));
                                if let Some(cwd) = output.current_directory() {
                                    viewer.event(Event::Directory {
                                        cwd: cwd.to_path_buf(),
                                    });
                                }
                            }
                            Request::Resize { rows, cols } => {
                                viewer.size = dimensions(rows, cols);
                            }
                            Request::Theme { theme } if viewer.attached => {
                                viewer.theme = Some(theme);
                                theme_change |= sizing.held_by(viewer);
                            }
                            Request::Leave => {
                                viewer.leaving = true;
                                break;
                            }
                            _ => {} // a key the execution did not issue, or a passive connection
                        }
                    }
                    viewer.flush()?;
                    Ok(())
                })();
                viewer.leaving |= result.is_err() || viewer.heartbeat_expired(Instant::now());
                if viewer.leaving && sizing.held_by(viewer) {
                    sizing.settle(viewers);
                }
            }
        }
        // Finish the reconnect window on first attachment or expiry. A pass
        // records absence before the registry can consider parking the child.
        self.reconnect_until = self
            .reconnect_until
            .filter(|until| !self.attached && *until > Instant::now());
        if !controlled.is_empty() {
            let viewed = self.viewed();
            let ready = self.client.is_some() && self.viewers.iter().any(|v| v.live() && v.ready);
            for (index, answers) in controlled {
                self.viewers[index].reply(
                    answers,
                    Reply::Controlled {
                        viewed,
                        ready: Some(ready),
                    },
                );
            }
        }
        self.viewers.retain(|viewer| !viewer.leaving);
        self.finish_departed_paste();
        let owner = self
            .viewers
            .iter()
            .find(|viewer| self.sizing.held_by(viewer));
        let owner_name = owner.and_then(|viewer| viewer.name.clone());
        let owner_change = previous_owner.as_deref() != self.sizing.id();
        let theme = owner
            .filter(|_| owner_change || theme_change || !attaching.is_empty())
            .and_then(|viewer| viewer.theme.clone());
        let previous_revision = self.grid_revision;
        let resize = owner
            .map(|viewer| viewer.size)
            .filter(|size| *size != self.size);
        if let Some((rows, cols)) = resize {
            self.grid_revision += 1;
            if let Some(screen) = &mut self.screen {
                screen.resize(rows, cols);
            }
            self.size = (rows, cols);
            self.output.terminal.resize(rows);
        }
        let live = self.viewers.iter().any(Viewer::live);
        self.title.set_viewed(live);
        let update = self.title.tick();
        let mut return_changed = false;
        if let Some(update) = update {
            self.output.title(&update.names.terminal);
            if let (Some(client), Some(exit)) = (&mut self.client, &self.exit_record) {
                return_changed = client.rename(&exit.session, &update.session);
            }
        }
        let title_changed = update.is_some();
        let mut fresh_owner = false;
        for viewer in self.viewers.iter_mut().filter(|viewer| viewer.attached) {
            // Fresh streams and ownership changes share the same appearance.
            let fresh = attaching.contains(&viewer.id);
            if fresh {
                // A held terminal's view that shows its screen up to a
                // position continues from there, without a snapshot.
                let from = viewer.from.take();
                viewer.catch_up = from.and_then(|from| child.catch_up(from));
                if let (Some(from), Some(_)) = (from, &viewer.catch_up) {
                    viewer.position = from;
                    viewer.catch_up_revision = Some(previous_revision);
                } else {
                    fresh_owner |= self.sizing.held_by(viewer);
                    // Select the new owner's dimensions before painting its first
                    // screen, without waiting for a provider redraw.
                    paint(&self.output, child, viewer)?;
                    if from.is_some() {
                        viewer.event(Event::Live);
                    }
                }
            }
            if resize.is_some() || fresh {
                viewer.event(Event::Resize {
                    rows: self.size.0,
                    cols: self.size.1,
                });
            }
            if owner_change || theme_change || fresh {
                if let Some(theme) = &theme {
                    viewer.event(Event::Theme {
                        theme: theme.clone(),
                    });
                }
            }
            if owner_change || fresh {
                viewer.event(Event::Owner {
                    viewer: self.sizing.id().map(str::to_owned),
                    name: owner_name.clone(),
                    held: self.sizing.held_by(viewer),
                });
            }
            if fresh || title_changed {
                if let Some(update) = self.title.latest() {
                    viewer.event(Event::Title(update.names.clone()));
                }
            }
            if fresh {
                viewer.event(Event::ProgramStatus {
                    status: self.output.terminal.program_status().clone(),
                });
            }
            if fresh || return_changed {
                if let Some(client) = &self.client {
                    viewer.event(Event::Return {
                        detach: client.detach.clone(),
                    });
                }
            }
            if fresh && self.announced {
                if let Some((code, _)) = self.exit {
                    viewer.event(Event::ChildExited { code });
                }
            }
        }
        // The view that sizes the terminal answers the agent's queries. While
        // it catches up it throws its answers away; the retained screen
        // answers live queries meanwhile, and when no view is attached.
        let answering = !self
            .viewers
            .iter()
            .any(|v| self.sizing.held_by(v) && v.current());
        child.forward(&mut self.pending_input);
        let mut at = child.position();
        let chunks = child.read(16);
        if child.pid() != child_pid {
            self.reported_focus = None;
            self.read_provider();
            // Viewers report once per connection, but the attachment belongs to the child.
            let latest = self
                .viewers
                .iter()
                .filter(|viewer| viewer.live())
                .filter_map(|viewer| viewer.placement.as_ref())
                .max_by_key(|report| report.order);
            if let (Some(report), Some(exit)) = (latest, &self.exit_record) {
                report.record(worker, exit);
            }
        }
        for chunk in chunks {
            let start = chunk.end - chunk.bytes.len() as u64;
            self.check_gap(at, start);
            at = chunk.end;
            let replayed = self.replayed_through.unwrap_or(0).saturating_sub(start);
            let split = replayed.min(chunk.bytes.len() as u64) as usize;
            let (history, live) = chunk.bytes.split_at(split);
            self.deliver_chunk(start, chunk.raw, history, false);
            self.deliver_chunk(start + split as u64, chunk.raw, live, answering);
        }
        self.check_gap(at, child.position());
        fresh_owner |= self.catch_up(child)?;
        // After the reads: a provider that prints once and waits wakes nothing further.
        publish_reports(&mut self.output, &mut self.viewers);
        place_events(&self.output, &mut self.viewers, self.announced);
        if let Some(held) = self.client.as_mut().map(native::NativeClient::expire) {
            self.deliver(
                &held,
                answering && !self.replaying(),
                Span::Aside { through: None },
            );
        }
        // A detached program can stop printing while it waits for a reply.
        // Open its input connection before polling for more holder output.
        if !self.pending_input.is_empty() {
            child.forward(&mut self.pending_input);
        }
        // The holder reports the provider exit.
        let status = child.exited().map(|ended| ended.status());
        if let Some(moved) = self.attachment.take_departure() {
            if self.close_reason != CloseReason::Retired {
                self.close_reason = CloseReason::Replaced;
            }
            self.departure = Some(moved);
            if status.is_none() {
                // SAFETY: kill reads no memory. The child is the native client
                // this host serves and has not been reaped; its provider lives
                // separately and may already have been replaced.
                unsafe { libc::kill(child_pid as libc::pid_t, libc::SIGTERM) };
            }
        }
        if let Some(status) = status {
            self.attachment.set(None);
            if self.exit_record.is_some() {
                if let Some(ended) = self.client.take() {
                    remove_kept(&self.directory.join(NATIVE_CLIENT));
                    self.finish_client(ended, child, answering);
                }
            }
            let _ = worker.send(StoreWork::EndShellJobs {
                terminal: self.id.clone(),
                pid: child.pid(),
            });
            let record = self
                .exit_record
                .take()
                .filter(|_| self.directory.join(EXIT_RECORD).exists());
            if let Some(record) = record {
                self.settling = Some(Settling::spawn(
                    record,
                    status,
                    self.waker.try_clone()?,
                    self.departure.take(),
                ));
            } else {
                // A launch that died before reporting its client's end.
                if let Some(held) = self.client.take().map(native::NativeClient::release) {
                    remove_kept(&self.directory.join(NATIVE_CLIENT));
                    self.deliver(&held, answering, Span::Aside { through: None });
                }
                self.exit = Some((provider_exit_code(status), Instant::now()));
            }
        }
        // A native client can still release reconstructed output after the
        // holder read reaches the watermark. Include it in the snapshot too.
        if self.replayed_through.is_some_and(|through| {
            child.drained()
                || (child.position() >= through
                    && self
                        .client
                        .as_ref()
                        .and_then(native::NativeClient::expires_at)
                        .is_none())
        }) {
            self.replayed_through = None;
        }
        let repaint = fresh_owner || (live && self.grid_revision != previous_revision);
        if let Some(cols) = self.repaint_width(resize.is_some(), repaint, Instant::now()) {
            child.resize(self.size.0, cols);
        }
        let delivered = self.settling.as_mut().and_then(|settling| {
            let settled = settling.poll()?;
            Some((settled, settling.process.clone()))
        });
        if let Some((settled, process)) = delivered {
            if settled.moved && self.close_reason != CloseReason::Retired {
                self.close_reason = CloseReason::Replaced;
            }
            // Recorded, or past waiting for: a later server settles it no more.
            remove_kept(&self.directory.join(EXIT_RECORD));
            if let Some(line) = &settled.line {
                self.deliver(
                    format!("\r\n{line}\r\n").as_bytes(),
                    answering,
                    Span::Aside { through: None },
                );
            }
            self.output.report(
                format!("{process}/step"),
                loopflow_model::program_status::State::Clear,
                None,
            );
            self.output.report(
                process,
                match settled.code {
                    0 => loopflow_model::program_status::State::Done,
                    130 => loopflow_model::program_status::State::Idle,
                    _ => loopflow_model::program_status::State::Error,
                },
                None,
            );
            self.exit = Some((settled.code, Instant::now()));
        }
        // Include held native output and exit reports before announcing the end.
        let status = self.output.terminal.program_status();
        if self.output.terminal.at_ground() && self.reported_status.as_ref() != Some(status) {
            self.reported_status = Some(status.clone());
            for viewer in self.viewers.iter_mut().filter(|viewer| viewer.attached) {
                viewer.event(Event::ProgramStatus {
                    status: status.clone(),
                });
            }
            place_events(&self.output, &mut self.viewers, self.announced);
        }
        if let Some((code, at)) = self.exit {
            if !self.announced && child.drained() && at.elapsed() > Duration::from_millis(50) {
                end_viewers(&mut self.viewers, Event::ChildExited { code });
                self.announced = true;
            }
            // Once viewers have received the final output, end the held
            // terminal and release its execution locks. Only never-viewed starts need a replay window.
            if self.announced
                && (at.elapsed() > Duration::from_secs(2)
                    || ((self.attached || self.retiring())
                        && self.viewers.iter().all(|viewer| viewer.output.is_empty())))
            {
                if !child.outcome_unknown() {
                    close_viewers(&mut self.viewers, self.close_reason);
                }
                self.leave_on_worker(worker);
                return Ok(Pass::Ended(code, self.settling.take()));
            }
        }
        let viewed = self.viewed();
        let hold = viewer_hold(
            viewed,
            self.observed_hold,
            time::OffsetDateTime::now_utc().unix_timestamp(),
        );
        self.title.set_viewed(self.viewers.iter().any(Viewer::live));
        if hold != self.observed_hold {
            self.observed_hold = hold;
            self.viewing.send(hold);
        }
        if let Some((requester, answers, cause)) = close_notice {
            let busy = cause.yields_to_viewers() && viewed;
            if !busy {
                self.close_reason = CloseReason::Retired;
                self.deliver(
                    format!("\r\n{}\r\n", cause.sentence()).as_bytes(),
                    answering,
                    Span::Aside { through: None },
                );
            }
            if let Some(viewer) = self
                .viewers
                .iter_mut()
                .find(|viewer| viewer.id == requester)
            {
                viewer.reply(answers, if busy { Reply::Busy } else { Reply::Accepted });
                let _ = viewer.flush();
            }
            if !busy {
                self.leave_on_worker(worker);
                child.retire();
            }
        }
        self.publish_screen(child);
        Ok(Pass::Continue)
    }

    pub(super) fn leave_on_worker(&self, worker: &mpsc::Sender<StoreWork>) {
        let _ = worker.send(StoreWork::LeaveSnapshot {
            terminal: self.id.clone(),
            bytes: snapshot::encode(&self.output),
        });
        let _ = worker.send(StoreWork::ReleaseViewerHold {
            terminal: self.id.clone(),
            previous: self.observed_hold,
        });
    }

    /// A paste the departed writer left open ends with it.
    fn finish_departed_paste(&mut self) {
        let Some(writer) = &self.writer else {
            return;
        };
        if !self.viewers.iter().any(|v| v.live() && &v.id == writer) {
            self.writer = None;
            self.pending_input.finish_paste();
        }
    }

    fn deliver(&mut self, bytes: &[u8], answering: bool, span: Span) {
        if bytes.is_empty() {
            return;
        }
        let replies = self.output.terminal.write(bytes, answering);
        if !self.output.terminal.focus_reporting() {
            self.reported_focus = None;
        }
        if let Some(screen) = &mut self.screen {
            screen.write(bytes);
        }
        self.pending_input.push(&replies);
        let reports = self.output.take_reports();
        self.viewers.retain_mut(|viewer| {
            !viewer.current() || viewer.deliver(bytes, span, reports.as_deref()).is_ok()
        });
        place_events(&self.output, &mut self.viewers, false);
    }

    fn deliver_chunk(&mut self, start: u64, raw: bool, bytes: &[u8], answering: bool) {
        if bytes.is_empty() {
            return;
        }
        let end = start + bytes.len() as u64;
        if let Some(client) = &mut self.client {
            let ready = client.accept(raw, bytes);
            if ready != bytes {
                let span = Span::Aside { through: Some(end) };
                // During adoption the client's buffered prefix may predate
                // this chunk. Only answer queries completed in the new bytes.
                if answering && self.replaying() {
                    let (held, new) = ready.split_at(ready.len().saturating_sub(bytes.len()));
                    self.deliver(held, false, Span::Aside { through: None });
                    self.deliver(new, true, span);
                } else {
                    self.deliver(&ready, answering, span);
                }
                return;
            }
        }
        self.deliver(bytes, answering, Span::Pty { start, end });
    }

    /// Bring views that continued from a position to the live stream with
    /// PTY bytes from the holder's ring. One that reaches it receives the
    /// current state again; one the ring no longer reaches is painted afresh.
    fn catch_up(&mut self, child: &Source) -> Result<bool> {
        let mut fresh_owner = false;
        let live = child.position();
        for viewer in self
            .viewers
            .iter_mut()
            .filter(|v| v.catch_up_revision.is_some())
        {
            let at = viewer.position;
            if at > live {
                // Ahead of a screen still being rebuilt from the ring: the
                // stream reaches it in time.
                viewer.catch_up = None;
                continue;
            }
            if at < live {
                if viewer.catch_up.is_none() {
                    viewer.catch_up = child.catch_up(at);
                }
                let caught = match &mut viewer.catch_up {
                    Some(catch_up) => catch_up.read(live),
                    None => Err(io::ErrorKind::NotFound.into()),
                };
                match caught {
                    Ok(bytes) => {
                        viewer.stream(Tag::Out, &bytes)?;
                        viewer.position = at + bytes.len() as u64;
                    }
                    Err(error) => {
                        tracing::debug!(%error, viewer = %viewer.id, "view cannot continue from its position; painting it afresh");
                        viewer.catch_up = None;
                        fresh_owner |= self.sizing.held_by(viewer)
                            && viewer.catch_up_revision == Some(self.grid_revision);
                        paint(&self.output, child, viewer)?;
                        viewer.event(Event::Live);
                        continue;
                    }
                }
            }
            if viewer.position == live {
                viewer.catch_up = None;
                viewer.catch_up_revision = None;
                viewer.stream(Tag::Aside, &self.output.state())?;
                viewer.event(Event::Live);
            }
        }
        Ok(fresh_owner)
    }

    // A real resize repaints on its own and supersedes any pending restore.
    // A truncated snapshot needs a dimension change for caching TUIs.
    fn repaint_width(&mut self, resized: bool, repaint: bool, now: Instant) -> Option<u16> {
        let cols = self.size.1;
        if resized || self.nudge_restore_at.is_some_and(|at| now >= at) {
            self.nudge_restore_at = None;
            return Some(cols);
        }
        if !repaint || self.nudge_restore_at.is_some() {
            return None;
        }
        if self.output.terminal.history_truncated() {
            self.nudge_restore_at = Some(now + NUDGE);
            return Some(cols.saturating_sub(1).max(2));
        }
        Some(cols)
    }

    fn check_gap(&mut self, previous: u64, next: u64) {
        if previous != next {
            self.output.terminal.restart_at_gap();
            self.grid_revision += 1;
            if let Some(screen) = &mut self.screen {
                screen.reset(self.size);
            }
        }
    }

    /// Drain and deliver what a finished native client still held, then its exit line.
    fn finish_client(
        &mut self,
        mut ended: native::NativeClient,
        child: &mut Source,
        answering: bool,
    ) {
        let mut at = child.position();
        for chunk in child.read(LIMIT / 16384) {
            self.check_gap(at, chunk.end - chunk.bytes.len() as u64);
            at = chunk.end;
            let ready = ended.accept(chunk.raw, &chunk.bytes);
            let span = Span::Aside {
                through: Some(chunk.end),
            };
            self.deliver(&ready, answering, span);
        }
        self.check_gap(at, child.position());
        let raw = child.is_raw();
        let exit = ended.finish(raw, || child.restore_modes());
        self.deliver(&exit, answering, Span::Aside { through: None });
    }

    /// When this execution next needs a pass with no descriptor ready: held
    /// output, the exit announcement or a viewer's heartbeat.
    pub fn deadline(&self, child: &Source) -> Option<Instant> {
        let deadline = match self.exit {
            Some((_, at)) if self.announced => Some(at + Duration::from_secs(2)),
            Some((_, at)) if child.drained() => Some(at + Duration::from_millis(50)),
            _ => self
                .client
                .as_ref()
                .and_then(native::NativeClient::expires_at),
        };
        self.viewers
            .iter()
            .filter(|viewer| viewer.live())
            .map(|viewer| viewer.heartbeat_at + HEARTBEAT_TIMEOUT)
            .chain(deadline)
            .chain(self.nudge_restore_at)
            .chain(self.reconnect_until)
            .chain(Some(Instant::now() + Duration::from_secs(10)))
            .chain(child.retry_at())
            .chain(self.settling.as_ref().and_then(Settling::deadline))
            .chain(
                self.screen
                    .as_ref()
                    .and_then(|screen| screen.deadline(self.output.terminal.at_ground())),
            )
            .min()
    }

    /// The descriptors whose readiness means this execution has work.
    pub fn poll(&self, child: &Source, fds: &mut Vec<libc::pollfd>) {
        for viewer in &self.viewers {
            let events = if viewer.draining || viewer.output.is_empty() {
                libc::POLLIN
            } else {
                libc::POLLIN | libc::POLLOUT
            };
            fds.push(libc::pollfd {
                fd: viewer.socket.as_raw_fd(),
                events,
                revents: 0,
            });
            if let Some(catch_up) = &viewer.catch_up {
                fds.push(libc::pollfd {
                    fd: catch_up.fd(),
                    events: libc::POLLIN,
                    revents: 0,
                });
            }
        }
        child.poll(!self.pending_input.is_empty(), fds);
    }
}

/// Provider exit settlement saved beside the terminal.
pub(super) const EXIT_RECORD: &str = "exit-record.json";
/// Return instructions saved beside the terminal.
pub(super) const NATIVE_CLIENT: &str = "native-client.json";

/// The lines viewers use to return after exit or detach.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct NativeStarted {
    pub(super) exit: String,
    pub(super) detach: String,
}

/// What is kept in `file`; none when it is absent or unreadable.
pub(super) fn read_kept<T: serde::de::DeserializeOwned>(file: &std::path::Path) -> Option<T> {
    let bytes = std::fs::read(file).ok()?;
    serde_json::from_slice(&bytes)
        .inspect_err(
            |error| tracing::warn!(%error, file = %file.display(), "kept handoff unreadable"),
        )
        .ok()
}

pub(super) fn write_kept(file: &std::path::Path, value: &impl serde::Serialize) -> io::Result<()> {
    let draft = file.with_extension("json.draft");
    std::fs::write(&draft, serde_json::to_vec(value).map_err(io::Error::from)?)?;
    std::fs::rename(&draft, file)
}

pub(super) fn remove_kept(file: &std::path::Path) {
    if let Err(error) = std::fs::remove_file(file) {
        if error.kind() != io::ErrorKind::NotFound {
            tracing::warn!(%error, file = %file.display(), "kept handoff not removed");
        }
    }
}

/// Paint `viewer` the retained screen; it then stands at the PTY position
/// that screen covers.
fn paint(output: &output::Output, child: &Source, viewer: &mut Viewer) -> Result<()> {
    viewer.stream(Tag::Snapshot, &output.snapshot())?;
    viewer.catch_up_revision = None;
    viewer.place(child.position());
    Ok(())
}

#[test]
fn a_view_sizing_the_terminal_during_the_repaint_nudge_keeps_its_size() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let directory = tempfile::tempdir().unwrap();
    let (waker, _reader) = UnixStream::pair().unwrap();
    let watchers = Watchers::spawn();
    let mut hosted =
        Hosted::new(TerminalId::new(), directory.path().into(), waker, &watchers).unwrap();
    hosted.take_up(24, 80, 1, 1, None);
    let now = Instant::now();
    assert_eq!(hosted.repaint_width(false, false, now), None);
    assert_eq!(hosted.repaint_width(false, true, now), Some(79));
    hosted.size = (24, 120);
    assert_eq!(
        hosted.repaint_width(true, false, now + NUDGE / 2),
        Some(120)
    );
    assert_eq!(hosted.repaint_width(false, false, now + NUDGE), None);

    // Losing the last viewer during the next repaint still restores the grid.
    let later = now + NUDGE;
    assert_eq!(hosted.repaint_width(false, true, later), Some(119));
    assert_eq!(hosted.repaint_width(false, false, later + NUDGE), Some(120));
    assert_eq!(hosted.repaint_width(false, false, later + NUDGE), None);
}

#[test]
fn reconnect_and_queued_heartbeat_protect_against_both_idle_checks() {
    let _ledger = crate::journal::TestLedgerGuard::new();
    let directory = tempfile::tempdir().unwrap();
    let (waker, _reader) = UnixStream::pair().unwrap();
    let watchers = Watchers::spawn();
    let terminal = TerminalId::new();
    let mut hosted =
        Hosted::new(terminal.clone(), directory.path().into(), waker, &watchers).unwrap();
    // A claimed holder without output keeps the child live between passes.
    let place = crate::terminal_holder::Place::of("aaaaaaaaaaaa").unwrap();
    let lock = std::fs::File::create(&place.lock).unwrap();
    fs2::FileExt::try_lock_exclusive(&lock).unwrap();
    let mut child = Source::new(
        place,
        terminal,
        1,
        0,
        crate::terminal_holder::wire::REVISION,
    );
    let (worker, _work) = mpsc::channel();
    hosted.take_up(24, 80, 0, 0, Some(ViewerHold::Viewed(1)));
    hosted.pass(&mut child, &worker).unwrap();
    assert!(!hosted.ready_to_park(None));
    assert!(!hosted.ready_to_park(Some(2)));

    hosted.reconnect_until = Some(Instant::now());
    hosted.pass(&mut child, &worker).unwrap();
    assert!(matches!(hosted.observed_hold, Some(ViewerHold::Absent(_))));
    assert!(hosted.ready_to_park(None));
    assert!(!hosted.ready_to_park(Some(2)));

    let (socket, mut peer) = UnixStream::pair().unwrap();
    socket.set_nonblocking(true).unwrap();
    hosted.admit(socket);
    super::send(
        &mut peer,
        Request::Attach {
            rows: 24,
            cols: 80,
            focused: None,
            name: None,
            from: None,
        },
    )
    .unwrap();
    hosted.pass(&mut child, &worker).unwrap();
    hosted.viewers[0].heartbeat_at -= HEARTBEAT_TIMEOUT;
    super::send(&mut peer, Request::Controlled { ready: None }).unwrap();
    hosted.pass(&mut child, &worker).unwrap();
    assert_eq!(hosted.viewers().viewer_count, 1);
    assert!(!hosted.ready_to_park(None));
    assert!(!hosted.ready_to_park(Some(i64::MAX)));

    hosted.viewers[0].heartbeat_at -= HEARTBEAT_TIMEOUT;
    super::send(&mut peer, Request::Resize { rows: 25, cols: 80 }).unwrap();
    hosted.pass(&mut child, &worker).unwrap();
    assert_eq!(hosted.viewers().viewer_count, 1);

    hosted.viewers[0].heartbeat_at -= HEARTBEAT_TIMEOUT;
    hosted.pass(&mut child, &worker).unwrap();
    assert!(hosted.ready_to_park(None));
}
