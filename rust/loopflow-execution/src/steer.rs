//! Launch-owned authority for provider context callbacks.
use loopflow_model::id::SteerId;

/// The [`SteerAdapter`] of a launch whose hooks report to the Machine server.
pub const PROVIDER_CONTEXT_ENV: &str = "LF_PROVIDER_CONTEXT";
/// The [`SteerAdapter`] of a bare launch, whose hook claims its steers from
/// the store itself and reports to no server.
pub const BARE_STEER_ENV: &str = "LF_BARE_STEER";
/// The provider process's seen marker; see [`loopflow_storage::steer_markers::latest_marker`].
pub const STEER_SEEN_ENV: &str = "LF_STEER_SEEN";
/// The provider process's step line file; see [`crate::harness::step_lines::file`].
pub const STEP_LINE_ENV: &str = "LF_STEP_LINE";

/// The Session's own marker and, when it belongs to exactly one Task, that
/// Task's; see [`loopflow_storage::steer_markers::latest_marker`].
pub(crate) const STEER_SESSION_ENV: &str = "LF_STEER_SESSION";
pub(crate) const STEER_TASK_ENV: &str = "LF_STEER_TASK";

pub use loopflow_storage::steer::*;

/// The opening hook receives only the IDs of the steers the provider took.
pub const LAUNCH_STEERS_ENV: &str = "LF_LAUNCH_STEERS";

/// Steers claimed for one conversation and rendered for its provider.
#[derive(Debug, Clone)]
pub struct ClaimedSteers {
    pub steers: Vec<(SteerId, String)>,
    pub text: String,
}

impl ClaimedSteers {
    pub fn ids(&self) -> Vec<SteerId> {
        self.steers.iter().map(|(id, _)| id.clone()).collect()
    }
}

/// Claim the Session's unread steers for the conversation `thread` and render
/// them. The caller prints `text`, then calls [`delivered`]; a caller that
/// dies between the two leaves a claim that lapses, so a steer can arrive
/// twice and is never dropped. `boundary` says whether this callback may
/// select the Session's native conversation.
pub fn claim(
    store: &loopflow_storage::sqlite::SqliteStore,
    adapter: &SteerAdapter,
    thread: &str,
    boundary: NativeBoundary<'_>,
) -> crate::store::StoreResult<Option<ClaimedSteers>> {
    if !store.has_undelivered_steers(&adapter.session)? {
        return Ok(None);
    }
    store.with_provider_context(adapter, thread, boundary, || {
        let (steers, remaining) = store.claim_session_steers(adapter, thread)?;
        render_claim(steers, remaining, |steers, remaining| {
            render(&adapter.session, steers, remaining)
        })
    })
}

/// Claim the complete text for a provider starting a turn of its own.
pub fn claim_work_session_wake(
    store: &loopflow_storage::sqlite::SqliteStore,
    adapter: &SteerAdapter,
    thread: &str,
) -> crate::store::StoreResult<Option<ClaimedSteers>> {
    // A wake targets a previously read selection. Only a live hook can move it.
    let (steers, remaining, _) = store.claim_wake_steers(adapter, Some(thread), false)?;
    render_claim(steers, remaining, |steers, remaining| {
        Ok(render_complete(steers, remaining))
    })
}

/// Supply opening input to a provider that takes steers on its command line.
pub fn claim_launch(
    store: &loopflow_storage::sqlite::SqliteStore,
    adapter: &SteerAdapter,
    require_idle: bool,
) -> crate::store::StoreResult<Option<(ClaimedSteers, i64)>> {
    if !store.has_undelivered_steers(&adapter.session)? {
        return Ok(None);
    }
    let claim = store.claim_launch_steers(adapter, require_idle)?;
    render_terminal_claim(store, adapter, claim)
}

/// Claim the named direction for a chat's idle turn.
pub fn claim_chat_wake(
    store: &loopflow_storage::sqlite::SqliteStore,
    adapter: &SteerAdapter,
    thread: Option<&str>,
) -> crate::store::StoreResult<Option<ClaimedSteers>> {
    let claim = store.claim_wake_steers(adapter, thread, true)?;
    Ok(render_terminal_claim(store, adapter, claim)?.map(|(claim, _)| claim))
}

/// Terminal prompts have a per-argument cap. Render bounded excerpts and
/// return the claim time so a failed spawn can release exactly these rows.
pub(crate) fn render_terminal_claim(
    store: &loopflow_storage::sqlite::SqliteStore,
    adapter: &SteerAdapter,
    (steers, remaining, claimed_at): (Vec<Steer>, usize, i64),
) -> crate::store::StoreResult<Option<(ClaimedSteers, i64)>> {
    let claimed = render_claim(steers, remaining, |steers, remaining| {
        render(&adapter.session, steers, remaining).inspect_err(|_| {
            let ids = steers.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
            if let Err(error) = store.release_launch_steers(&adapter.session, &ids, claimed_at) {
                tracing::warn!(%error, "unrendered steer claims will lapse");
            }
        })
    })?;
    Ok(claimed.map(|steers| (steers, claimed_at)))
}

fn render_claim(
    steers: Vec<Steer>,
    remaining: usize,
    render: impl FnOnce(&[Steer], usize) -> anyhow::Result<String>,
) -> crate::store::StoreResult<Option<ClaimedSteers>> {
    if steers.is_empty() {
        return Ok(None);
    }
    let text = render(&steers, remaining)
        .map_err(|error| crate::store::StoreError::InvalidData(error.to_string()))?;
    let steers = steers
        .into_iter()
        .map(|steer| (steer.id, steer.author.to_string()))
        .collect();
    Ok(Some(ClaimedSteers { steers, text }))
}

/// The conversation took the claimed steers.
pub fn delivered(
    store: &loopflow_storage::sqlite::SqliteStore,
    session: &str,
    claimed: &ClaimedSteers,
) {
    if let Err(error) = store.deliver_session_steers(session, &claimed.ids()) {
        tracing::warn!(session, %error, "printed steers not recorded; they will arrive again");
    }
}

fn excerpt(text: &str, bytes: usize) -> &str {
    let mut end = text.len().min(bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[derive(Clone, Copy)]
enum SteerKind {
    Direction,
    Breakpoint,
    Update,
    Notice,
}

impl SteerKind {
    fn of(steer: &Steer) -> Self {
        match steer.source.split_once(':').map(|(kind, _)| kind) {
            Some("breakpoint") => Self::Breakpoint,
            Some("update") => Self::Update,
            Some("notice") => Self::Notice,
            _ => Self::Direction,
        }
    }

    fn header(self, steer: &Steer) -> String {
        match self {
            Self::Breakpoint => format!("Breakpoint review {}. Present the completed work and discuss its proposed continuation.", steer.id),
            Self::Notice => format!("Task notice {}. News about work this conversation conducts; following it up is yours. Read the Task's current status before acting.", steer.id),
            Self::Update => format!("Task update {}. Report this recorded progress briefly. This is observation, not a request or permission to launch work, advance review, publish or merge. Read current Task status before acting.", steer.id),
            Self::Direction => format!("Steer {}; author {}:", steer.id, steer.author),
        }
    }
}

/// Cite the complete steer in the store alongside its bounded excerpt.
fn render(session: &str, steers: &[Steer], remaining: usize) -> anyhow::Result<String> {
    let mut text = String::from("<lf:steers>\n");
    for steer in steers {
        let kind = SteerKind::of(steer);
        let attribution = match kind {
            SteerKind::Direction => format!(
                "Steer {}. Source {} revision {}; author {}.",
                steer.id,
                serde_json::to_string(excerpt(&steer.source, 96))?,
                serde_json::to_string(excerpt(&steer.revision, 64))?,
                serde_json::to_string(excerpt(&steer.author.to_string(), 96))?,
            ),
            _ => kind.header(steer),
        };
        let mut item = format!(
            "{attribution} Complete source: lf session steers {session} --source {}\n",
            steer.id
        );
        let mut body = excerpt(
            &steer.text,
            if matches!(kind, SteerKind::Direction) {
                400
            } else {
                600
            },
        );
        while !body.is_empty()
            && item.len() + crate::prompt::render_reference(body).len() + 32 > 1024
        {
            body = excerpt(body, body.len() - 1);
        }
        item.push_str(&crate::prompt::render_reference(body));
        if body.len() != steer.text.len() {
            item.push_str(" [excerpt; full source above]");
        }
        item.push('\n');
        anyhow::ensure!(
            item.len() <= 1024,
            "Steer attribution and source pointer exceed the item budget"
        );
        text.push_str(&item);
    }
    text.push_str(&format!(
        "{remaining} pending. Inspect: lf session steers {session} --json\n</lf:steers>\n"
    ));
    Ok(text)
}

/// Steers a turn of its own reads as its prompt: each one's attribution and
/// complete text, unlike the excerpts a hook prints between tool calls.
pub fn render_complete(steers: &[Steer], remaining: usize) -> String {
    let mut text = String::from("<lf:steers>\n");
    for steer in steers {
        text.push_str(&format!(
            "{}\n{}\n",
            SteerKind::of(steer).header(steer),
            steer.text.trim_end()
        ));
    }
    if remaining > 0 {
        text.push_str(&format!("{remaining} pending.\n"));
    }
    text.push_str("</lf:steers>\n");
    text
}

/// A conversation whose last boundary was a turn end, and how the
/// Machine server reaches it there.
#[derive(Debug, Clone)]
pub struct IdleConversation {
    pub adapter: SteerAdapter,
    /// The Session's selected native conversation, once reported.
    pub thread: Option<String>,
    /// The Session's working directory for replaying a launch.
    pub cwd: std::path::PathBuf,
    pub reach: Reach,
    pub held_terminal: Option<loopflow_model::id::TerminalId>,
    /// The terminal child if held. A remote provider has its own PID.
    pub pid: u32,
    pub chat: bool,
}

#[derive(Debug, Clone)]
pub enum Reach {
    /// The Session's private app-server.
    Codex(std::path::PathBuf),
    /// What the provider's own code listens on.
    Inbox(Inbox),
    /// Replay the launch in a disposable client of the same conversation.
    AntigravityServer,
    /// The held terminal whose child takes a new turn at launch.
    Terminal(loopflow_model::id::TerminalId),
    /// The parent waiting for Antigravity in the person's terminal.
    AntigravityChat(std::path::PathBuf),
}

fn reach(candidate: &ConversationCandidate) -> Option<Reach> {
    let kind = loopflow_harness::HarnessKind::parse(candidate.provider.as_deref()?)?;
    let reach = crate::harness::launcher(kind).reach(&candidate.endpoints)?;
    if candidate.thread.is_none()
        && !matches!(reach, Reach::Terminal(_) | Reach::AntigravityChat(_))
    {
        return None;
    }
    Some(reach)
}

/// A recorded start leaves waiting input for the server when this launch
/// has published the endpoint its harness uses.
pub fn is_idle_reachable(
    store: &loopflow_storage::sqlite::SqliteStore,
    adapter: &SteerAdapter,
) -> crate::store::StoreResult<bool> {
    Ok(store
        .idle_conversation_candidates(Some(&adapter.session))?
        .iter()
        .any(|candidate| {
            candidate.adapter.agent_process_id == adapter.agent_process_id
                && reach(candidate).is_some()
        }))
}

pub(crate) fn is_live(identity: Option<(u32, i64)>) -> bool {
    identity.is_some_and(|(pid, start)| {
        crate::process::os_process::process_identity_evidence(pid, start)
            == crate::store::ProcessIdentityEvidence::Live
    })
}

/// Only confirmed live conversations can be woken.
pub fn idle_conversations(
    store: &loopflow_storage::sqlite::SqliteStore,
    session: Option<&str>,
) -> crate::store::StoreResult<Vec<IdleConversation>> {
    Ok(store
        .idle_conversation_candidates(session)?
        .into_iter()
        .filter_map(|candidate| {
            // Check the harness endpoint before querying the OS process table
            // so sessions without one cost no syscalls.
            let reach = reach(&candidate)?;
            let (pid, started) = candidate.identity?;
            is_live(Some((pid, started))).then_some(IdleConversation {
                adapter: candidate.adapter,
                thread: candidate.thread,
                cwd: candidate.cwd,
                reach,
                pid: candidate.attached_pid.unwrap_or(pid),
                chat: candidate.endpoints.held_terminal.is_none(),
                held_terminal: candidate.endpoints.held_terminal,
            })
        })
        .collect())
}

/// An open work session that shows its Task's step lines, busy or idle.
#[derive(Debug, Clone)]
pub struct StepConversation {
    pub adapter: SteerAdapter,
    pub thread: String,
    pub task: loopflow_model::id::WorkId,
    /// When its provider process started: a run that ended before then is
    /// not this conversation's to show.
    pub started_at: i64,
    /// `Log` or `Latest`, never `None`.
    pub display: crate::harness::StepDisplay,
}

/// Every live work session whose harness shows step lines, with its Task.
/// Chats get none, as they hear Task updates only at their next prompt.
pub fn step_conversations(
    store: &loopflow_storage::sqlite::SqliteStore,
) -> crate::store::StoreResult<Vec<StepConversation>> {
    let mut conversations = Vec::new();
    for candidate in store.open_conversation_candidates()? {
        let Some(kind) = candidate
            .provider
            .as_deref()
            .and_then(loopflow_harness::HarnessKind::parse)
        else {
            continue;
        };
        let display = crate::harness::launcher(kind).step_display(&candidate.endpoints);
        if display == crate::harness::StepDisplay::None {
            continue;
        }
        let (Some(thread), Some(_)) = (candidate.thread, &candidate.endpoints.held_terminal) else {
            continue;
        };
        let Some(task) = store.session_task(&candidate.adapter.session)? else {
            continue;
        };
        let Some(identity @ (_, started_at)) = candidate.identity else {
            continue;
        };
        if is_live(Some(identity)) {
            conversations.push(StepConversation {
                adapter: candidate.adapter,
                thread,
                task,
                started_at,
                display,
            });
        }
    }
    Ok(conversations)
}

/// Stopped Sessions that can start for a new steer, each once with its first
/// qualifying steer. A running Session hears its steers at its boundaries.
pub fn sessions_to_start(
    store: &loopflow_storage::sqlite::SqliteStore,
) -> crate::store::StoreResult<Vec<SteerWake>> {
    let mut named = std::collections::HashSet::new();
    Ok(store
        .read_steer_wakes()?
        .into_iter()
        .filter(|wake| !is_live(wake.identity) && named.insert(wake.session.clone()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claims_cite_the_complete_steer_without_writing_to_live_or_retired_checkouts() {
        let (home, store, adapter) = loopflow_storage::test_fixture::steer();
        let checkout = home.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET cwd=?1 WHERE id='session'",
                [checkout.to_str().unwrap()],
            )
            .unwrap();
        store
            .record_native_turn(&adapter, "native", true, Some(1))
            .unwrap();
        let body = "direction 🐬".repeat(100);
        for live in [true, false] {
            if !live {
                std::fs::remove_dir(&checkout).unwrap();
            }
            for mode in ["hook", "chat", "launch"] {
                let steer = store
                    .save_session_steer("session", "Fixture", &body, SteerDeliveryMode::Immediate)
                    .unwrap();
                let claimed = match mode {
                    "hook" => claim(&store, &adapter, "native", NativeBoundary::Turn),
                    "chat" => claim_chat_wake(&store, &adapter, Some("native")),
                    _ => claim_launch(&store, &adapter, false).map(|c| c.map(|(claim, _)| claim)),
                }
                .unwrap()
                .expect(mode);
                assert!(claimed
                    .text
                    .contains(&format!("lf session steers session --source {}", steer.id)));
                assert!(claimed.text.contains("[excerpt; full source above]"));
                assert!(!claimed.text.contains(".lf/prompts"));
                delivered(&store, "session", &claimed);
                assert_eq!(
                    store
                        .session_steer_source("session", &steer.id)
                        .unwrap()
                        .text,
                    body
                );
                assert_eq!(checkout.exists(), live);
                assert!(!checkout.join(".lf").exists());
            }
        }
    }
}
