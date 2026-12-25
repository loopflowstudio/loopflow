//! Finite pull-request delivery reconciliation over durable landing intents.

use std::fs::{File, OpenOptions};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fs2::FileExt;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::config::load_config_or_default;
use crate::store::{open_store, storage_config_from_env, ProcessIdentityEvidence, SharedStore};
use loopflow_model::id::LfSessionId;
use loopflow_storage::pr_landing::{
    LandingPlacement, LandingSupervisor, NewPrLanding, PrLanding, PrLandingId, PrLandingState,
    RepairWait, SUPERVISOR_STALE_AFTER,
};
use loopflow_storage::sqlite::ci_incidents::{RepairAttempt, RepairLifetime};
use loopflow_storage::sqlite::OpenWork;
use loopflow_storage::work::task::{CiCheck, CiIncident};

use super::error::{OpsError, OpsResult};
use super::pr::{
    merge_gate_state, merge_request_removal, observe_pr_merge, pr_requires_resync, ManualRemoval,
    MergeGateReading, MergeRequest, MergeRequestRemoval, PrInfo, PrMergeObservation, RepairWindow,
};
use super::task_execution::TASK_RUN_ATTEMPTS;

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "status", content = "summary", rename_all = "snake_case")]
enum RepairConclusion {
    /// The summary stays in the run's Session.
    Published(serde::de::IgnoredAny),
    Blocked(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LandingObservation {
    /// A person removed the PR's merge request.
    Withdrawn {
        head_sha: String,
        removal: ManualRemoval,
    },
    Pending {
        head_sha: String,
    },
    Passing {
        head_sha: String,
    },
    Failing {
        head_sha: String,
        failing_checks: Vec<CiCheck>,
    },
    Merged {
        head_sha: String,
        merge_commit: String,
    },
    Closed {
        head_sha: String,
    },
}

impl LandingObservation {
    fn head_sha(&self) -> &str {
        match self {
            Self::Withdrawn { head_sha, .. }
            | Self::Pending { head_sha }
            | Self::Passing { head_sha }
            | Self::Failing { head_sha, .. }
            | Self::Merged { head_sha, .. }
            | Self::Closed { head_sha } => head_sha,
        }
    }
}

/// How one check reads its PR.
pub(crate) type ObservePr = Arc<dyn Fn(&PrLanding) -> OpsResult<LandingObservation> + Send + Sync>;
/// How one check starts a ci-fix.
pub(crate) type RepairCi =
    Arc<dyn Fn(&SharedStore, &PrLanding, &CiIncident, &[CiCheck]) -> OpsResult<()> + Send + Sync>;

/// Before attempt `n` (n ≥ 2) of the same incident starts: 1, 2, 4… minutes, at most 30.
pub(crate) fn repair_backoff(attempt: u32) -> i64 {
    (60_i64 << attempt.saturating_sub(2).min(5)).min(30 * 60)
}

fn observe_github(landing: &PrLanding) -> OpsResult<LandingObservation> {
    let number = u64::from(landing.pr_number);
    let observation = observe_pr_merge(&landing.worktree, number)?;
    decide_merge(
        &observation,
        &landing.observed_head_sha,
        || read_merge_request_removal(&landing.worktree, &landing.repo, landing.pr_number),
        |head| merge_gate_state(&landing.worktree, number, head),
    )
}

/// Why this PR has no merge request, judged against its recorded CI repairs.
fn read_merge_request_removal(
    worktree: &Path,
    repo: &str,
    pr_number: u32,
) -> OpsResult<MergeRequestRemoval> {
    let store = crate::runtime::block_on(landing_store())?;
    merge_request_removal(
        worktree,
        u64::from(pr_number),
        &repair_windows(&store, repo, pr_number)?,
    )
}

/// The lifetimes of this PR's CI repairs. A repair with no recorded end is
/// still repairing only while its run lives.
fn repair_windows(store: &SharedStore, repo: &str, pr_number: u32) -> OpsResult<Vec<RepairWindow>> {
    let at = |seconds: i64| chrono::DateTime::from_timestamp(seconds, 0);
    Ok(store
        .sqlite
        .pr_repair_lifetimes(repo, pr_number)
        .map_err(repair_error)?
        .into_iter()
        .filter_map(|repair| {
            let (start, end) = match repair {
                RepairLifetime::Process(run) => {
                    if run.ended_at.is_none()
                        && crate::process::RecordedProcess::from(&run).evidence()
                            == crate::store::ProcessIdentityEvidence::Dead
                    {
                        return None;
                    }
                    (run.started_at, run.ended_at)
                }
                RepairLifetime::Session {
                    started_at,
                    ended_at,
                } => (started_at, ended_at),
            };
            Some(RepairWindow {
                start: at(start)?,
                end: match end {
                    Some(seconds) => Some(at(seconds)?),
                    None => None,
                },
            })
        })
        .collect())
}

/// The one decision over a PR read, its merge-request removal and its head
/// checks. Each reader runs only when the decision needs it.
fn decide_merge(
    observation: &PrMergeObservation,
    fallback_head: &str,
    removal: impl FnOnce() -> OpsResult<MergeRequestRemoval>,
    checks: impl FnOnce(&str) -> OpsResult<Option<MergeGateReading>>,
) -> OpsResult<LandingObservation> {
    let pr = &observation.pr;
    let head_sha = pr
        .head_sha
        .clone()
        .unwrap_or_else(|| fallback_head.to_string());
    match pr.state.as_str() {
        "merged" => {
            let merge_commit = pr.merge_commit.clone().ok_or_else(|| {
                OpsError::Message(format!(
                    "GitHub reports pull request #{} merged without a merge commit",
                    pr.number
                ))
            })?;
            return Ok(LandingObservation::Merged {
                head_sha,
                merge_commit,
            });
        }
        "closed" => return Ok(LandingObservation::Closed { head_sha }),
        _ => {}
    }
    // An open PR without a merge request is waiting on whatever removed it. A
    // removal no person made leaves the head checks to decide; with nothing
    // failing, the missing request itself is the failure a repair re-arms.
    let unarmed = match observation.request {
        // The queue checks an integrated commit. Its membership takes precedence
        // over the original PR head's mergeability and check results.
        Some(MergeRequest::Queued(_)) => return Ok(LandingObservation::Pending { head_sha }),
        Some(_) => None,
        None => match removal()? {
            MergeRequestRemoval::Manual(removal) => {
                return Ok(LandingObservation::Withdrawn { head_sha, removal })
            }
            MergeRequestRemoval::Merged => return Ok(LandingObservation::Pending { head_sha }),
            MergeRequestRemoval::Evicted { reason, run_url } => {
                return Ok(LandingObservation::Failing {
                    head_sha,
                    failing_checks: vec![CiCheck {
                        name: format!("merge-queue ({reason})"),
                        url: run_url,
                    }],
                })
            }
            MergeRequestRemoval::ByLoopflow => Some("repair-disarmed"),
            MergeRequestRemoval::Unknown => Some("unexplained"),
        },
    };
    // Every eviction returned above.
    if pr_requires_resync(observation, || Ok(MergeRequestRemoval::Unknown))? {
        return Ok(LandingObservation::Failing {
            head_sha,
            failing_checks: vec![CiCheck {
                name: "required-integration".into(),
                url: None,
            }],
        });
    }
    match checks(&head_sha)? {
        Some(reading) if reading.failing => Ok(LandingObservation::Failing {
            head_sha,
            failing_checks: reading
                .failing_leaves
                .into_iter()
                .map(|check| CiCheck {
                    name: check.name,
                    url: check.url,
                })
                .collect(),
        }),
        Some(reading) if reading.pending => Ok(LandingObservation::Pending { head_sha }),
        Some(_) => Ok(match unarmed {
            Some(cause) => LandingObservation::Failing {
                head_sha,
                failing_checks: vec![CiCheck {
                    name: format!("merge-request ({cause})"),
                    url: None,
                }],
            },
            None => LandingObservation::Passing { head_sha },
        }),
        None => Ok(LandingObservation::Pending { head_sha }),
    }
}

enum RepairAdmission {
    Spawned,
    DeliveredToSession(LfSessionId),
    Deferred { waiting_on: String },
}

fn admit_ci_fix(
    store: &SharedStore,
    landing: &mut PrLanding,
    incident: &CiIncident,
    checks: &[CiCheck],
    spawn: &RepairCi,
) -> OpsResult<RepairAdmission> {
    let _lock = crate::store::admission::lock_task_checkouts(
        &store.sqlite,
        &[&landing.worktree],
        landing.task_id.as_ref(),
    )
    .map_err(repair_error)?;
    super::workspace::require_landing_workspace(&store.sqlite, landing)?;
    let work = store
        .sqlite
        .task_and_checkout_open_work(landing.task_id.as_ref(), Some(&landing.worktree))
        .map_err(repair_error)?;
    // Sessions arrive oldest first. Any other writer takes precedence.
    let mut conversations = Vec::new();
    let own = super::task_execution::OwnWork::of_caller(&store.sqlite)?;
    let holders = work.iter().filter(|item| own.holds_checkout(item));
    for (item, evidence) in super::task_execution::unresolved(&store.sqlite, holders) {
        match (item, evidence) {
            (
                OpenWork::Session {
                    id,
                    interactive: true,
                    ..
                },
                ProcessIdentityEvidence::Live,
            ) => conversations.push(id),
            _ => {
                let mut waiting_on = item.label();
                if evidence == ProcessIdentityEvidence::Unknown {
                    waiting_on.push_str(" (unresolved)");
                }
                return Ok(RepairAdmission::Deferred { waiting_on });
            }
        }
    }
    if let Some(&latest) = conversations.last() {
        if landing.state == PrLandingState::Blocked {
            crate::runtime::block_on(resume_watching(
                store,
                landing,
                incident.failed_head_sha.clone(),
            ))?;
        }
        let primary = landing
            .task_id
            .as_ref()
            .map(|task| {
                store
                    .sqlite
                    .primary_session(&crate::session::PrimaryScope::Task(task.clone()))
            })
            .transpose()
            .map_err(repair_error)?
            .flatten();
        let session = primary
            .as_ref()
            .map(|s| &s.id)
            .filter(|id| conversations.contains(id))
            .unwrap_or(latest);
        let mut message = repair_context(
            landing,
            incident,
            checks,
            &earlier_attempts(store, &incident.identity)?,
        );
        message.push_str("\n\nVerify this failure still applies to the current PR head. Fix it in this checkout, run the relevant checks, then run `lf commit` and ");
        message.push_str(
            if crate::journal::agent_caller().is_some_and(|caller| &caller.session_id == session) {
                "`lf land` again to resume watching."
            } else {
                "`lf land --no-wait`."
            },
        );
        if !store
            .sqlite
            .record_session_repair(
                &incident.identity,
                landing,
                session,
                &message,
                OffsetDateTime::now_utc(),
            )
            .map_err(repair_error)?
        {
            return Err(repair_error("landing changed before Session repair"));
        }
        return Ok(RepairAdmission::DeliveredToSession(session.clone()));
    }
    crate::runtime::block_on(persist_landing_state(
        store,
        landing,
        PrLandingState::Repairing,
        incident.failed_head_sha.clone(),
        None,
        None,
    ))?;
    spawn(store, landing, incident, checks)?;
    Ok(RepairAdmission::Spawned)
}

fn spawn_ci_fix(
    store: &SharedStore,
    landing: &PrLanding,
    incident: &CiIncident,
    checks: &[CiCheck],
) -> OpsResult<()> {
    let reservation = store
        .sqlite
        .repair_reservation(&incident.identity)
        .map_err(repair_error)?;
    if let Some((finished, error)) = reservation
        .run
        .as_ref()
        .and_then(|run| Some((run.ended_at?, run.error.clone())))
        .filter(|_| reservation.conclusion.is_some())
    {
        return Err(OpsError::Message(error.unwrap_or_else(|| {
            format!("repair attempt finished at {finished}; the next check starts another")
        })));
    }
    if repair_live(reservation.run.as_ref()) {
        return Ok(());
    }
    if let Some(task_id) = &landing.task_id {
        if !store.sqlite.task_owned(task_id).map_err(repair_error)? {
            return Err(repair_error(
                "Task is unassigned; CI repair waits for `lf task claim`",
            ));
        }
        if store
            .sqlite
            .task_checkout(task_id)
            .map_err(repair_error)?
            .is_none()
        {
            return Err(repair_error("Task is not checked out on this Machine"));
        }
    }
    let config = load_config_or_default(Some(&landing.worktree));
    let retry = reservation.run.is_some();
    if retry && reservation.retries >= config.automation.retries {
        return Err(repair_error("repair startup exhausted automatic retries"));
    }
    let (launcher, start) = crate::journal::current_lf_process_id()
        .zip(crate::journal::current_execution_start())
        .ok_or_else(|| repair_error("repair admission requires a recorded Process"))?;
    if !store
        .sqlite
        .reserve_repair(&incident.identity, landing, &launcher, &start, retry)
        .map_err(repair_error)?
    {
        return Err(repair_error("landing changed before repair reservation"));
    }
    let context = crate::os_process::execution_context().map_err(repair_error)?;
    let mut command = vec!["--batch".into()];
    if let Some(task) = &landing.task_id {
        command.extend(["--work".into(), task.to_string()]);
    }
    let mut message = repair_context(
        landing,
        incident,
        checks,
        &earlier_attempts(store, &incident.identity)?,
    );
    message.push_str("\n\nReturn your final answer as one JSON object: {\"status\":\"published\",\"summary\":\"Published head, PR URL, auto-merge state, and checks run\"}. If this attempt cannot repair it, return {\"status\":\"blocked\",\"summary\":\"What you tried and what stopped you\"}; the landing tries again after a backoff with your summary.");
    command.extend(
        crate::engine::graph::run_argv(
            crate::definition::DefinitionKind::Skill,
            "ci-fix",
            Some(&message),
        )
        .into_iter()
        .map(str::to_owned),
    );
    let mut argv = vec![context.lf_bin.to_string_lossy().into_owned()];
    argv.extend(crate::graph::step_command(
        None,
        Some(&super::conclusion_schema(["published", "blocked"])),
        command,
    ));
    let worker_step = format!("repair:{}", incident.identity);
    let environment = [
        (crate::ops::WORK_DECLARATION_ENV, ""),
        ("LF_USER_NAME", ""),
        (crate::journal::GRAPH_STEP_ENV, worker_step.as_str()),
    ];
    let worker = crate::os_process::detached::start_lf(&landing.worktree, &argv, &environment)
        .map_err(repair_error)?;
    if !store
        .sqlite
        .handoff_repair(
            &incident.identity,
            &launcher,
            &worker.id,
            &loopflow_storage::graph_process::ExecutionStart {
                started_at: loopflow_storage::rows::now_unix(),
                pid: Some(worker.pid),
                os_started_at: worker.os_started_at,
                caller_session: None,
            },
        )
        .map_err(repair_error)?
    {
        return Err(repair_error("repair reservation changed during startup"));
    }
    Ok(())
}

fn repair_context(
    landing: &PrLanding,
    incident: &CiIncident,
    checks: &[CiCheck],
    earlier: &[String],
) -> String {
    // The checks that matched this incident carry its URLs, including the
    // merge-group run of a queue eviction.
    let checks = checks
        .iter()
        .map(|check| match &check.url {
            Some(url) => format!("- {} ({url})", check.name),
            None => format!("- {}", check.name),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let task_context = landing
        .task_id
        .as_ref()
        .map(|task_id| format!("\nTask context: {task_id}"))
        .unwrap_or_default();
    let mut message = format!(
        "Repository: {}\nPull request: #{}\nBranch: {}\nFailed head: {}\nFailing checks:\n{}{}",
        incident.repo,
        incident.pr_number,
        landing.branch,
        incident.failed_head_sha,
        checks,
        task_context,
    );
    for (name, meaning) in [
        ("merge-queue", "GitHub removed the PR from its merge queue because checks failed on the integrated commit. Inspect that run with `gh run list --event merge_group`; rerun a flake by re-arming, or fix a real failure."),
        ("auto-merge", "The PR head is published but not armed. Verify it, then `lf land --no-wait`."),
    ] {
        if incident.failure_set.iter().any(|check| check == name) {
            message.push_str(&format!("\n{name}: {meaning}"));
        }
    }
    if !earlier.is_empty() {
        message.push_str(&format!(
            "\n\nEarlier repair attempts left this same failure in place:\n{}",
            earlier.join("\n")
        ));
    }

    message
}

/// A reservation still held by the caller was never handed to a ci-fix run;
/// a long-lived watcher must be able to retry its own unacknowledged launch.
fn repair_live(run: Option<&loopflow_storage::graph_process::Execution>) -> bool {
    run.is_some_and(|run| {
        Some(&run.id) != crate::journal::current_lf_process_id().as_ref()
            && crate::process::RecordedProcess::from(run).evidence()
                != crate::store::ProcessIdentityEvidence::Dead
    })
}

fn repair_error(error: impl std::fmt::Display) -> OpsError {
    OpsError::Message(error.to_string())
}

#[derive(Default)]
struct RepeatedFailure {
    cause: String,
    count: u32,
}

impl RepeatedFailure {
    fn record(&mut self, cause: String) {
        if self.cause != cause {
            self.cause = cause;
            self.count = 0;
        }
        self.count += 1;
    }

    fn at_limit(&self) -> bool {
        self.count >= TASK_RUN_ATTEMPTS
    }

    async fn block(&self, store: &SharedStore, landing: &mut PrLanding) -> OpsResult<()> {
        let reason = if self.at_limit() {
            format!("landing watch stopped after {TASK_RUN_ATTEMPTS} identical failures: {}; run `lf land` to resume", self.cause)
        } else {
            self.cause.clone()
        };
        block_landing(store, landing, reason).await
    }
}

/// Release closed conversations and record the conclusions of exited ci-fix runs.
fn settle_repairs(
    store: &SharedStore,
    repo: &str,
    pr_number: u32,
    repeated: &mut RepeatedFailure,
) -> OpsResult<()> {
    for repair in store
        .sqlite
        .pr_session_repairs(repo, pr_number)
        .map_err(repair_error)?
    {
        if repair.agent.is_none_or(|agent| {
            crate::process::os_process::agent_evidence(&store.sqlite, &agent)
                == ProcessIdentityEvidence::Dead
        }) {
            store
                .sqlite
                .close_session_repair(&repair.identity, &repair.session, OffsetDateTime::now_utc())
                .map_err(repair_error)?;
        }
    }
    let current = crate::journal::current_lf_process_id();
    for (identity, run) in store
        .sqlite
        .pr_repair_processes(repo, pr_number)
        .map_err(repair_error)?
    {
        if Some(&run.id) == current.as_ref()
            || crate::process::RecordedProcess::from(&run).evidence()
                != crate::store::ProcessIdentityEvidence::Dead
        {
            continue;
        }
        let owner = run.id;
        // The Session the run's agent ran in.
        let session = match store.sqlite.process_session(&owner).map_err(repair_error)? {
            Some(id) => store.sqlite.session(&id).map_err(repair_error)?,
            None => None,
        };
        let answer = match session
            .as_ref()
            .and_then(|session| session.input_key().ok())
        {
            Some(input) => crate::transcript::answer::input_final_answer(&store.sqlite, input)
                .map_err(|error| repair_error(format!("{error:#}")))?,
            None => None,
        };
        let (conclusion, error) = match (&session, answer) {
            (None, _) => {
                let detail = run
                    .error
                    .unwrap_or_else(|| "inspect logs/detached.log".into());
                (
                    None,
                    Some(format!("ci-fix exited before opening a Session: {detail}")),
                )
            }
            (Some(session), None) => (
                None,
                Some(format!(
                    "ci-fix Session {} recorded no final answer",
                    session.id
                )),
            ),
            (Some(_), Some(answer)) => match super::parse_conclusion("ci-fix", &answer) {
                Ok(RepairConclusion::Published(_)) => (Some("published"), None),
                Ok(RepairConclusion::Blocked(reason)) => (Some("blocked"), Some(reason)),
                Err(error) => (None, Some(error.to_string())),
            },
        };
        if let Some(error) = &error {
            // The next attempt backs off; say why this one ended.
            eprintln!("PR #{pr_number}: ci-fix run {owner} ended without a repair: {error}");
        }
        store
            .sqlite
            .finish_repair(
                &identity,
                &owner,
                session.as_ref().map(|session| session.id.as_str()),
                error.as_deref(),
                conclusion,
            )
            .map_err(repair_error)?;
        if session.is_some() {
            *repeated = RepeatedFailure::default();
        } else if let Some(cause) = error {
            repeated.record(cause);
        }
    }
    Ok(())
}

/// One line per earlier attempt of this incident, oldest first.
fn earlier_attempts(store: &SharedStore, identity: &str) -> OpsResult<Vec<String>> {
    let base = attempt_base(identity);
    let current = attempt_number(identity);
    (1..current)
        .map(|attempt| {
            let reservation = store
                .sqlite
                .repair_reservation(&attempt_identity(base, attempt))
                .map_err(repair_error)?;
            Ok(format!(
                "- attempt {attempt}: {}{}",
                reservation.conclusion.as_deref().unwrap_or("failed"),
                reservation
                    .run
                    .and_then(|run| run.error)
                    .map(|error| format!(": {error}"))
                    .unwrap_or_default()
            ))
        })
        .collect()
}

/// Attempt `n` of an incident is a row of its own: `<identity>#n` for n ≥ 2.
fn attempt_identity(base: &str, attempt: u32) -> String {
    if attempt <= 1 {
        base.to_string()
    } else {
        format!("{base}#{attempt}")
    }
}

fn attempt_base(identity: &str) -> &str {
    identity.rsplit_once('#').map_or(identity, |(base, _)| base)
}

fn attempt_number(identity: &str) -> u32 {
    identity
        .rsplit_once('#')
        .and_then(|(_, attempt)| attempt.parse().ok())
        .unwrap_or(1)
}

#[derive(Debug)]
enum NextAttempt {
    Due(Box<CiIncident>),
    BackingOff { attempt: u32, at: i64 },
}

/// The first attempt of this incident that has not finished, once its backoff
/// has elapsed. A finished attempt never hands the landing back to a person.
fn next_attempt(
    store: &SharedStore,
    landing: &PrLanding,
    base: CiIncident,
    now: OffsetDateTime,
) -> OpsResult<NextAttempt> {
    let retries = load_config_or_default(Some(&landing.worktree))
        .automation
        .retries;
    let mut ended = None;
    for attempt in 1.. {
        let mut incident = base.clone();
        incident.identity = attempt_identity(&base.identity, attempt);
        match store
            .sqlite
            .repair_attempt(&incident.identity, retries)
            .map_err(repair_error)?
        {
            Some(RepairAttempt::Released) => ended = None,
            Some(RepairAttempt::Finished { ended_at }) => ended = Some(ended_at),
            Some(RepairAttempt::Open) => return Ok(NextAttempt::Due(Box::new(incident))),
            None => {
                let at = ended.map_or(0, |ended| ended + repair_backoff(attempt));
                return Ok(if at <= now.unix_timestamp() {
                    NextAttempt::Due(Box::new(incident))
                } else {
                    NextAttempt::BackingOff { attempt, at }
                });
            }
        }
    }
    unreachable!("attempt numbers are unbounded")
}

fn ci_incident(landing: &PrLanding, checks: &[CiCheck], now: OffsetDateTime) -> CiIncident {
    let mut attempts = checks
        .iter()
        .map(|check| (&check.name, &check.url))
        .collect::<Vec<_>>();
    attempts.sort();
    attempts.dedup();
    let mut failure_set = attempts
        .iter()
        .map(|(name, _)| (*name).clone())
        .collect::<Vec<_>>();
    failure_set.dedup();
    let mut digest = Sha256::new();
    for (name, url) in attempts {
        digest.update(name.as_bytes());
        digest.update([0]);
        if let Some(url) = url {
            digest.update(url.as_bytes());
        }
        digest.update([0]);
    }
    CiIncident {
        identity: format!(
            "landing:{}:github:ci:{}:{}:{}:{}",
            landing.id,
            landing.repo,
            landing.pr_number,
            landing.observed_head_sha,
            hex::encode(digest.finalize())
        ),
        landing_id: Some(landing.id.clone()),
        task_id: landing.task_id.clone(),
        pr_id: None,
        repo: landing.repo.clone(),
        pr_number: landing.pr_number,
        failed_head_sha: landing.observed_head_sha.clone(),
        repaired_head_sha: None,
        failure_set,
        provider_completed_at: None,
        poll_observed_at: Some(now),
        webhook_received_at: None,
        claimed_landing_generation: None,
        responded_at: None,
        green_at: None,
        merged_at: None,
        blocked_at: None,
        blocked_reason: None,
        created_at: now,
        updated_at: now,
    }
}

async fn persist_landing_state(
    store: &SharedStore,
    landing: &mut PrLanding,
    state: PrLandingState,
    head_sha: String,
    merge_commit: Option<String>,
    blocked_reason: Option<String>,
) -> OpsResult<()> {
    let now = OffsetDateTime::now_utc();
    let mut candidate = landing.clone();
    if state != PrLandingState::Watching
        || head_sha != landing.observed_head_sha
        || merge_commit.is_some()
    {
        candidate.repair_wait = None;
    }
    candidate.state = state;
    candidate.observed_head_sha = head_sha;
    candidate.merge_commit = merge_commit;
    candidate.blocked_reason = blocked_reason;
    candidate.updated_at = now;
    let persisted = store
        .update_pr_landing(&candidate)
        .await
        .map_err(|error| OpsError::Message(error.to_string()))?;
    if !persisted {
        return Err(OpsError::Message(format!(
            "landing {} generation {} lost supervision authority",
            landing.id, landing.generation
        )));
    }
    *landing = candidate;
    Ok(())
}

async fn block_landing(
    store: &SharedStore,
    landing: &mut PrLanding,
    reason: String,
) -> OpsResult<()> {
    let now = OffsetDateTime::now_utc();
    store
        .mark_ci_incidents_blocked(&landing.id, landing.generation, now, &reason)
        .await
        .map_err(|error| OpsError::Message(error.to_string()))?;
    persist_landing_state(
        store,
        landing,
        PrLandingState::Blocked,
        landing.observed_head_sha.clone(),
        landing.merge_commit.clone(),
        Some(reason.clone()),
    )
    .await?;
    Err(OpsError::DeliveryHeld(reason))
}

async fn run_landing_operation<T, F>(
    ownership: &Arc<File>,
    label: &'static str,
    operation: F,
) -> OpsResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> OpsResult<T> + Send + 'static,
{
    let ownership = Arc::clone(ownership);
    tokio::task::spawn_blocking(move || {
        let _ownership = ownership;
        operation()
    })
    .await
    .map_err(|error| OpsError::Message(format!("landing {label} panicked: {error}")))?
}

/// One observer reconciles a landing at a time; others return and leave it to
/// that observer. It never excludes writers in the checkout.
pub(super) fn lock_landing(worktree: &Path) -> OpsResult<Option<Arc<File>>> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(crate::git::absolute_git_dir(worktree)?.join("lf-pr-landing.lock"))?;
    match FileExt::try_lock_exclusive(&lock) {
        Ok(()) => Ok(Some(Arc::new(lock))),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
pub(crate) async fn reconcile_pr_landing(
    store: SharedStore,
    landing: PrLanding,
    io: LandingIo,
) -> OpsResult<PrLanding> {
    check_landing(&store, &landing, &io, &mut RepeatedFailure::default()).await?;
    read_landing(&store, &landing.id).await
}

/// Observe the PR and admit any repair while holding its landing claim.
async fn check_landing(
    store: &SharedStore,
    landing: &PrLanding,
    io: &LandingIo,
    repeated: &mut RepeatedFailure,
) -> OpsResult<()> {
    if landing.superseded_at.is_some() {
        return Ok(());
    }
    // External cleanup can remove the checkout. Retain the request until its
    // local evidence is available again, without claiming an outcome.
    if !landing.worktree.try_exists()? {
        return Ok(());
    }
    super::workspace::require_landing_workspace(&store.sqlite, landing)?;
    // Acquire the OS lock before changing the lease. A canceled async repair
    // retains this lock in its blocking worker until that worker really exits.
    let Some(ownership) = lock_landing(&landing.worktree)? else {
        return Ok(());
    };
    let now = OffsetDateTime::now_utc();
    let claim = LandingSupervisor {
        placement: LandingPlacement::Local,
        process_id: std::process::id(),
        heartbeat_at: now,
    };
    let Some(mut landing) = store
        .claim_pr_landing(
            &landing.id,
            landing.generation,
            &claim,
            now - SUPERVISOR_STALE_AFTER,
        )
        .await
        .map_err(|error| OpsError::Message(error.to_string()))?
    else {
        return Ok(());
    };
    let result = reconcile_claimed(store, &mut landing, io, &ownership, repeated).await;
    store
        .release_pr_landing(&landing)
        .await
        .map_err(repair_error)?;
    result
}

/// How a landing check reads GitHub and starts repairs.
pub(crate) struct LandingIo {
    pub observe: ObservePr,
    pub repair: RepairCi,
}

impl std::fmt::Debug for LandingIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LandingIo").finish_non_exhaustive()
    }
}

impl LandingIo {
    fn github() -> Self {
        Self {
            observe: Arc::new(observe_github),
            repair: Arc::new(spawn_ci_fix),
        }
    }
}

#[cfg(test)]
impl LandingIo {
    /// Scripted reads.
    pub fn scripted(observe: ObservePr, repair: RepairCi) -> Self {
        Self { observe, repair }
    }
}

async fn reconcile_claimed(
    store: &SharedStore,
    landing: &mut PrLanding,
    io: &LandingIo,
    ownership: &Arc<File>,
    repeated: &mut RepeatedFailure,
) -> OpsResult<()> {
    refresh_joined_request(store, landing).await?;
    settle_repairs(store, &landing.repo, landing.pr_number, repeated)?;
    let mut observed = if let Some(merge_commit) = &landing.merge_commit {
        LandingObservation::Merged {
            head_sha: landing.observed_head_sha.clone(),
            merge_commit: merge_commit.clone(),
        }
    } else {
        run_landing_operation(ownership, "observation", {
            let observe = Arc::clone(&io.observe);
            let landing = landing.clone();
            move || observe(&landing)
        })
        .await?
    };
    record_observed_head(store, landing, &observed, repeated).await?;
    if let LandingObservation::Failing { failing_checks, .. } = &observed {
        let now = OffsetDateTime::now_utc();
        let incident = ci_incident(landing, failing_checks, now);
        store
            .observe_ci_incident(&incident)
            .await
            .map_err(|error| OpsError::Message(error.to_string()))?;
        observed = run_landing_operation(ownership, "CI confirmation", {
            let observe = Arc::clone(&io.observe);
            let landing = landing.clone();
            move || observe(&landing)
        })
        .await?;
        record_observed_head(store, landing, &observed, repeated).await?;
        // Changed failures wait for another check; non-failure evidence can
        // settle immediately without a repair.
        if let LandingObservation::Failing {
            head_sha,
            failing_checks,
        } = &observed
        {
            if head_sha != &incident.failed_head_sha
                || ci_incident(landing, failing_checks, now).identity != incident.identity
            {
                return Ok(());
            }
        }
    }
    let now = OffsetDateTime::now_utc();
    match observed {
        LandingObservation::Merged {
            head_sha,
            merge_commit,
        } => {
            refresh_joined_request(store, landing).await?;
            persist_landing_state(
                store,
                landing,
                PrLandingState::Watching,
                head_sha.clone(),
                Some(merge_commit.clone()),
                None,
            )
            .await?;
            store
                .mark_ci_incidents_merged(&landing.id, landing.generation, now)
                .await
                .map_err(|error| OpsError::Message(error.to_string()))?;
            if landing.task_id.is_some() {
                if let Err(error) = super::task::settle_task_landing(store, landing).await {
                    return block_landing(
                        store,
                        landing,
                        format!("pull request merged but Task settlement is pending: {error}"),
                    )
                    .await;
                }
            }
            persist_landing_state(
                store,
                landing,
                PrLandingState::Merged,
                head_sha,
                Some(merge_commit),
                None,
            )
            .await
        }
        LandingObservation::Closed { head_sha } => {
            persist_landing_state(store, landing, PrLandingState::Closed, head_sha, None, None)
                .await?;
            Err(OpsError::Message(
                "pull request closed without merging".into(),
            ))
        }
        LandingObservation::Passing { head_sha } => {
            store
                .mark_ci_incidents_green(&landing.id, landing.generation, now)
                .await
                .map_err(|error| OpsError::Message(error.to_string()))?;
            resume_watching(store, landing, head_sha).await
        }
        LandingObservation::Withdrawn { removal, .. } => {
            let actor = removal.actor.as_deref().unwrap_or("someone");
            let number = landing.pr_number;
            let removed = if removal.queued {
                format!("{actor} removed #{number} from the merge queue")
            } else {
                format!("{actor} disabled auto-merge on #{number}")
            };
            repeated.record(format!("{removed} at {}", removal.at.to_rfc3339()));
            if repeated.at_limit() {
                return repeated.block(store, landing).await;
            }
            block_landing(
                store,
                landing,
                format!("{}; run lf land to resume landing", repeated.cause),
            )
            .await
        }
        LandingObservation::Pending { head_sha } => resume_watching(store, landing, head_sha).await,
        LandingObservation::Failing {
            head_sha,
            failing_checks,
        } => {
            // Confirm the failure still applies before stopping, and never
            // launch another repair after the third pre-Session exit.
            if repeated.at_limit() {
                return repeated.block(store, landing).await;
            }
            let incident = match next_attempt(
                store,
                landing,
                ci_incident(landing, &failing_checks, now),
                now,
            )? {
                NextAttempt::Due(incident) => *incident,
                NextAttempt::BackingOff { attempt, at } => {
                    eprintln!(
                        "PR #{}: repair attempt {attempt} starts in {}s",
                        landing.pr_number,
                        at - now.unix_timestamp()
                    );
                    return persist_landing_state(
                        store,
                        landing,
                        PrLandingState::Repairing,
                        head_sha,
                        None,
                        None,
                    )
                    .await;
                }
            };
            if repair_running(store, &incident)? {
                return resume_watching(store, landing, head_sha).await;
            }
            store
                .observe_ci_incident(&incident)
                .await
                .map_err(|error| OpsError::Message(error.to_string()))?;
            let identity = incident.identity.clone();
            let admission = run_landing_operation(ownership, "ci-fix", {
                let spawn = Arc::clone(&io.repair);
                let mut landing = landing.clone();
                let store = store.clone();
                move || admit_ci_fix(&store, &mut landing, &incident, &failing_checks, &spawn)
            })
            .await;
            landing.repair_wait = match admission {
                Err(error) => {
                    repeated.record(format!("ci-fix blocked: {error}"));
                    return repeated.block(store, landing).await;
                }
                Ok(RepairAdmission::Deferred { waiting_on }) => {
                    let since = landing.repair_wait.as_ref().map_or(now, |wait| wait.since);
                    Some(RepairWait {
                        on: waiting_on,
                        since,
                    })
                }
                Ok(RepairAdmission::DeliveredToSession(session)) => {
                    eprintln!(
                        "PR #{}: handed repair to Session {session}",
                        landing.pr_number
                    );
                    None
                }
                Ok(RepairAdmission::Spawned) => {
                    store
                        .record_ci_response(&identity, &landing.id, landing.generation, now)
                        .await
                        .map_err(repair_error)?;
                    None
                }
            };
            persist_landing_state(
                store,
                landing,
                PrLandingState::Watching,
                head_sha,
                None,
                None,
            )
            .await
        }
    }
}

/// An armed head whose checks no longer fail has outlived its recorded block.
async fn resume_watching(
    store: &SharedStore,
    landing: &mut PrLanding,
    head_sha: String,
) -> OpsResult<()> {
    if landing.repair_wait.take().is_none() && landing.state == PrLandingState::Watching {
        return Ok(());
    }
    persist_landing_state(
        store,
        landing,
        PrLandingState::Watching,
        head_sha,
        None,
        None,
    )
    .await
}

async fn record_observed_head(
    store: &SharedStore,
    landing: &mut PrLanding,
    observed: &LandingObservation,
    repeated: &mut RepeatedFailure,
) -> OpsResult<()> {
    let head = observed.head_sha();
    let changed = head != landing.observed_head_sha;
    if changed
        || !matches!(
            observed,
            LandingObservation::Failing { .. } | LandingObservation::Withdrawn { .. }
        )
    {
        *repeated = RepeatedFailure::default();
    }
    if changed {
        store
            .sqlite
            .settle_session_repairs_for_new_head(landing, head, OffsetDateTime::now_utc())
            .map_err(repair_error)?;
        persist_landing_state(
            store,
            landing,
            PrLandingState::Watching,
            head.to_string(),
            None,
            None,
        )
        .await?;
    }
    Ok(())
}

async fn refresh_joined_request(store: &SharedStore, landing: &mut PrLanding) -> OpsResult<()> {
    let current = store
        .get_pr_landing(&landing.id)
        .await
        .map_err(|error| OpsError::Message(error.to_string()))?
        .ok_or_else(|| OpsError::Message(format!("landing {} disappeared", landing.id)))?;
    if current.generation != landing.generation
        || current.state.is_terminal()
        || current.superseded_at.is_some()
    {
        return Err(OpsError::Message(format!(
            "landing {} generation {} is no longer active",
            landing.id, landing.generation
        )));
    }
    landing.requested_head_sha = current.requested_head_sha;
    landing.workspace_id = current.workspace_id;
    Ok(())
}

pub(crate) async fn landing_store() -> OpsResult<SharedStore> {
    let config = storage_config_from_env()
        .map_err(|error| OpsError::Message(format!("resolve landing store: {error}")))?;
    open_store(&config)
        .await
        .map(Arc::new)
        .map_err(|error| OpsError::Message(format!("open landing store: {error}")))
}

async fn create_landing(
    store: &SharedStore,
    repo: &Path,
    workspace: Option<&loopflow_storage::sqlite::workspaces::WorkspaceRecord>,
    pr: &PrInfo,
) -> OpsResult<PrLanding> {
    let worktree = match workspace {
        Some(row) => row.path.clone(),
        None => repo.canonicalize()?,
    };
    // A primary checkout isn't adopted, but a Task may already own it.
    let primary = if workspace.is_none() {
        store.sqlite.workspace_at(&worktree).map_err(repair_error)?
    } else {
        None
    };
    let workspace = workspace.or(primary.as_ref());
    let branch = pr.branch.clone();
    if let Some(row) = workspace {
        if row.branch != branch {
            return Err(repair_error(format!(
                "Workspace {} names branch {}, not the armed branch {branch}",
                row.id, row.branch
            )));
        }
    }
    let pr_number = u32::try_from(pr.number).map_err(|_| {
        OpsError::Message(format!(
            "pull request #{} exceeds supported range",
            pr.number
        ))
    })?;
    let requested_head_sha = pr.head_sha.clone().ok_or_else(|| {
        OpsError::Message(format!(
            "GitHub omitted the armed head for pull request #{}",
            pr.number
        ))
    })?;
    let repo_id = crate::repository::RepoId::discover(&worktree)
        .map_err(|error| OpsError::Message(error.to_string()))?;
    let task_id = workspace.and_then(|row| row.work_id.clone());
    if let Some(task_id) = &task_id {
        let task_pr = store
            .active_task_pr(task_id)
            .await
            .map_err(|error| OpsError::Message(error.to_string()))?
            .ok_or_else(|| OpsError::Message("Task has no active PR after arm".to_string()))?;
        let request = task_pr.merge_request().ok_or_else(|| {
            OpsError::Message("Task PR has no exact-head merge request after arm".to_string())
        })?;
        if task_pr.github().map(|github| github.number) != Some(pr_number)
            || request.head_sha != requested_head_sha
        {
            return Err(OpsError::Message(
                "Task merge request does not match the armed GitHub PR head".to_string(),
            ));
        }
    }
    PrLanding::new(
        NewPrLanding {
            repo: repo_id.as_str().to_string(),
            pr_number,
            worktree,
            branch,
            task_id,
            workspace_id: workspace.map(|row| row.id.clone()),
            requested_head_sha,
        },
        OffsetDateTime::now_utc(),
    )
    .map_err(|error| OpsError::Message(error.to_string()))
}

pub(super) fn record_armed_pr(
    repo: &Path,
    workspace: Option<&loopflow_storage::sqlite::workspaces::WorkspaceRecord>,
    pr: &PrInfo,
    repair_of: Option<&PrLandingId>,
) -> OpsResult<PrLanding> {
    crate::runtime::block_on(async {
        let store = landing_store().await?;
        let landing = create_landing(&store, repo, workspace, pr).await?;
        store
            .start_or_join_pr_landing(&landing, repair_of)
            .await
            .map_err(|error| OpsError::Message(error.to_string()))
    })
}

/// A CI repair follows the incident reserved for its provider command.
/// Neither a changed head nor a concurrent repair elsewhere grants this right.
pub(super) fn calling_repair() -> OpsResult<Option<PrLandingId>> {
    let Some(caller) = crate::journal::agent_caller() else {
        return Ok(None);
    };
    crate::runtime::block_on(async {
        landing_store()
            .await?
            .sqlite
            .repair_landing_for_caller(&caller.origin_lf_process_id, &caller.session_id)
            .map_err(repair_error)
    })
}

pub(super) fn require_current_repair(
    landing: Option<&PrLandingId>,
    checkout: &Path,
    pr: Option<&PrInfo>,
) -> OpsResult<()> {
    let Some(id) = landing else {
        return Ok(());
    };
    let checkout = checkout.canonicalize()?;
    crate::runtime::block_on(async {
        let store = landing_store().await?;
        let saved = store.get_pr_landing(id).await.map_err(repair_error)?;
        if let Some(saved) = saved.filter(|saved| {
            saved.superseded_at.is_none()
                && !saved.state.is_terminal()
                && saved.worktree == checkout
                && pr.is_some_and(|pr| {
                    pr.number == u64::from(saved.pr_number) && pr.branch == saved.branch
                })
        }) {
            return super::workspace::require_landing_workspace(&store.sqlite, &saved);
        }
        Err(OpsError::DeliveryHeld(format!(
            "CI repair no longer owns landing {id}"
        )))
    })
}

/// A detached run can still be publishing a different head. A conversation
/// can take a new failure, but should only hear about each incident once.
fn repair_running(store: &SharedStore, incident: &CiIncident) -> OpsResult<bool> {
    let (repo, pr_number) = (incident.repo.as_str(), incident.pr_number);
    if store
        .sqlite
        .pr_session_repairs(repo, pr_number)
        .map_err(repair_error)?
        .iter()
        .any(|repair| repair.identity == incident.identity)
    {
        return Ok(true);
    }
    Ok(store
        .sqlite
        .pr_repair_processes(repo, pr_number)
        .map_err(repair_error)?
        .iter()
        .any(|(_, run)| repair_live(Some(run))))
}

/// Observe and repair this PR until it merges; each check releases its claim.
pub(crate) fn wait_for_merge(id: &PrLandingId) -> OpsResult<()> {
    crate::runtime::block_on(async {
        let store = landing_store().await?;
        wait_for_landing(&store, id, LandingIo::github()).await
    })
}

async fn read_landing(store: &SharedStore, id: &PrLandingId) -> OpsResult<PrLanding> {
    store
        .get_pr_landing(id)
        .await
        .map_err(repair_error)?
        .ok_or_else(|| repair_error("landing disappeared while waiting"))
}

pub(super) fn repair_wait_message(wait: &RepairWait, now: OffsetDateTime) -> String {
    let elapsed = (now - wait.since).whole_seconds().max(0) as u64;
    format!(
        "repair waiting {} on {}",
        super::git_operation::held_for(elapsed),
        wait.on
    )
}

/// Check every 15 s until merge, closure or repeated repair refusal.
/// Request errors and elapsed time never exhaust the watch.
pub(crate) async fn wait_for_landing(
    store: &SharedStore,
    id: &PrLandingId,
    io: LandingIo,
) -> OpsResult<()> {
    let unsupported = |state: PrLandingState| {
        OpsError::DeliveryHeld(format!(
            "Landing {id} has unsupported state {state:?}; inspect its saved receipt"
        ))
    };
    let mut repeated = RepeatedFailure::default();
    let mut reported = None;
    loop {
        let landing = read_landing(store, id).await?;
        match landing.state {
            PrLandingState::Watching
            | PrLandingState::Repairing
            | PrLandingState::Blocked
            | PrLandingState::Merged
            | PrLandingState::Closed => {}
            state => return Err(unsupported(state)),
        }
        let checked = check_landing(store, &landing, &io, &mut repeated).await;
        let saved = read_landing(store, id).await?;
        if saved.superseded_at.is_some() {
            return Err(OpsError::DeliveryHeld(format!(
                "Landing {id} was superseded by a new head"
            )));
        }
        match saved.state {
            PrLandingState::Merged => return Ok(()),
            PrLandingState::Closed => {
                return Err(OpsError::DeliveryHeld(
                    "Pull request closed without merging; Task completion is pending".into(),
                ))
            }
            PrLandingState::Watching | PrLandingState::Repairing | PrLandingState::Blocked => {}
            state => return Err(unsupported(state)),
        }
        // Another watcher may already have handed this head to our Session.
        // Waiting here would keep the turn that can repair it from returning.
        if let Some(caller) = crate::journal::agent_caller() {
            if let Some(checks) = store
                .sqlite
                .session_repair_checks(&saved, &caller.session_id)
                .map_err(repair_error)?
            {
                return Err(OpsError::DeliveryHeld(format!(
                    "PR #{} failed at {} ({}). Fix the failure, run `lf commit`, then run `lf land` again to resume watching.",
                    saved.pr_number, saved.observed_head_sha, checks.join(", ")
                )));
            }
        }
        let report = match checked {
            Err(error @ OpsError::DeliveryHeld(_))
                if repeated.at_limit() && saved.merge_commit.is_none() =>
            {
                return Err(error)
            }
            Err(error) => Some(error.to_string()),
            Ok(()) => saved
                .repair_wait
                .as_ref()
                .map(|wait| repair_wait_message(wait, OffsetDateTime::now_utc())),
        };
        if let Some(error) = report.as_ref().filter(|_| report != reported) {
            eprintln!("PR #{}: {error}; checking again", saved.pr_number);
        }
        reported = report;
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use time::OffsetDateTime;

    use super::{
        ci_incident, decide_merge, next_attempt, reconcile_pr_landing, wait_for_landing, LandingIo,
        LandingObservation, NextAttempt, ObservePr, RepairCi,
    };
    use crate::ops::error::{OpsError, OpsResult};
    use crate::ops::pr::{
        ManualRemoval, MergeGateReading, MergeRequest, MergeRequestRemoval, PrInfo,
        PrMergeObservation,
    };
    use crate::store::{SharedStore, StorageConfig};
    use loopflow_model::durable::TaskId;
    use loopflow_storage::pr_landing::{NewPrLanding, PrLanding, PrLandingState};
    use loopflow_storage::work::task::{
        CiCheck, GithubPr, LinearWritebackState, Observation, PrPublication, Task, TaskPr, TaskPrId,
    };
    use std::path::{Path, PathBuf};

    fn github_landing_fixture() -> (PrLanding, PrInfo) {
        let landing = PrLanding::new(
            NewPrLanding {
                repo: "loopflowstudio/loopflow".to_string(),
                pr_number: 1323,
                worktree: PathBuf::from("/unused"),
                branch: "jack/landing".to_string(),
                task_id: None,
                workspace_id: None,
                requested_head_sha: "pr-head".to_string(),
            },
            OffsetDateTime::now_utc(),
        )
        .unwrap();
        let pr = PrInfo {
            url: "https://github.com/loopflowstudio/loopflow/pull/1323".to_string(),
            number: u64::from(landing.pr_number),
            state: "open".to_string(),
            branch: landing.branch.clone(),
            merge_commit: None,
            merged_at: None,
            head_sha: Some("pr-head".to_string()),
            merge_state: Some("behind".to_string()),
        };
        (landing, pr)
    }

    fn unexplained() -> OpsResult<MergeRequestRemoval> {
        Ok(MergeRequestRemoval::Unknown)
    }

    fn green(_: &str) -> OpsResult<Option<MergeGateReading>> {
        Ok(Some(MergeGateReading {
            failing: false,
            pending: false,
            failing_leaves: Vec::new(),
        }))
    }

    #[test]
    fn queued_landing_waits_for_integration_instead_of_requiring_sync() {
        let (landing, mut pr) = github_landing_fixture();
        for merge_state in ["behind", "dirty", "clean"] {
            pr.merge_state = Some(merge_state.to_string());
            let observed = decide_merge(
                &PrMergeObservation::fixture(
                    pr.clone(),
                    Some(MergeRequest::Queued("queue-entry".to_string())),
                    true,
                ),
                &landing.observed_head_sha,
                unexplained,
                green,
            )
            .unwrap();
            assert_eq!(
                observed,
                LandingObservation::Pending {
                    head_sha: "pr-head".to_string()
                }
            );
        }
    }

    #[test]
    fn dequeued_landing_resumes_ordinary_integration_and_authorization_checks() {
        let (landing, pr) = github_landing_fixture();
        let observed = decide_merge(
            &PrMergeObservation::fixture(pr, Some(MergeRequest::Auto), false),
            &landing.observed_head_sha,
            unexplained,
            green,
        )
        .unwrap();
        assert!(
            matches!(observed, LandingObservation::Failing { failing_checks, .. }
            if failing_checks[0].name == "required-integration")
        );
    }

    #[test]
    fn queue_membership_never_overrides_a_confirmed_merge_or_closure() {
        let (landing, mut pr) = github_landing_fixture();
        pr.state = "merged".to_string();
        pr.merge_commit = Some("integrated-head".to_string());
        assert_eq!(
            decide_merge(
                &PrMergeObservation::fixture(
                    pr.clone(),
                    Some(MergeRequest::Queued("queue-entry".to_string())),
                    true,
                ),
                &landing.observed_head_sha,
                unexplained,
                green,
            )
            .unwrap(),
            LandingObservation::Merged {
                head_sha: "pr-head".to_string(),
                merge_commit: "integrated-head".to_string()
            }
        );
        pr.state = "closed".to_string();
        assert_eq!(
            decide_merge(
                &PrMergeObservation::fixture(pr, None, true),
                &landing.observed_head_sha,
                unexplained,
                green
            )
            .unwrap(),
            LandingObservation::Closed {
                head_sha: "pr-head".to_string()
            }
        );
    }

    /// Scripted observations and a counted ci-fix in place of GitHub and a ci-fix run.
    struct Script {
        observations: Mutex<VecDeque<Result<LandingObservation, &'static str>>>,
        repairs: Mutex<u32>,
        repair_error: Option<&'static str>,
    }

    impl Script {
        fn new(
            observations: Vec<LandingObservation>,
            repair_error: Option<&'static str>,
        ) -> Arc<Self> {
            Arc::new(Self {
                observations: Mutex::new(observations.into_iter().map(Ok).collect()),
                repairs: Mutex::new(0),
                repair_error,
            })
        }

        fn io(self: &Arc<Self>) -> LandingIo {
            LandingIo::scripted(self.observe(), self.repair())
        }

        fn observe(self: &Arc<Self>) -> ObservePr {
            let script = Arc::clone(self);
            Arc::new(move |_| {
                script
                    .observations
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("observation exhausted")
                    .map_err(super::repair_error)
            })
        }

        fn repair(self: &Arc<Self>) -> RepairCi {
            let script = Arc::clone(self);
            Arc::new(move |_, _, _, _| {
                *script.repairs.lock().unwrap() += 1;
                match script.repair_error {
                    Some(error) => Err(super::repair_error(error)),
                    None => Ok(()),
                }
            })
        }
    }

    fn script(observations: Vec<LandingObservation>) -> Arc<Script> {
        Script::new(observations, None)
    }

    /// One check that may start a ci-fix.
    async fn check(
        store: SharedStore,
        landing: PrLanding,
        script: &Arc<Script>,
    ) -> OpsResult<PrLanding> {
        reconcile_pr_landing(store, landing, script.io()).await
    }

    async fn fixture() -> (tempfile::TempDir, SharedStore, PrLanding) {
        fixture_for(false).await
    }

    /// A landing that belongs to a Task, so its history and Defer apply.
    async fn fixture_for(with_task: bool) -> (tempfile::TempDir, SharedStore, PrLanding) {
        let directory = tempfile::tempdir().unwrap();
        let worktree = directory.path().join("checkout");
        std::fs::create_dir(&worktree).unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&worktree)
            .status()
            .unwrap()
            .success());
        let store = Arc::new(
            crate::store::open_ephemeral_store(&StorageConfig::sqlite(
                directory.path().join("registry.db"),
            ))
            .await
            .unwrap(),
        );
        let task_id = if with_task {
            Some(seed_task(&store, &worktree).await)
        } else {
            None
        };
        let landing = PrLanding::new(
            NewPrLanding {
                repo: "loopflowstudio/loopflow".into(),
                pr_number: 248,
                worktree,
                branch: "feature".into(),
                task_id,
                workspace_id: None,
                requested_head_sha: "head".into(),
            },
            OffsetDateTime::now_utc(),
        )
        .unwrap();
        let landing = store
            .start_or_join_pr_landing(&landing, None)
            .await
            .unwrap();
        (directory, store, landing)
    }

    async fn seed_task(store: &SharedStore, worktree: &Path) -> TaskId {
        let now = OffsetDateTime::now_utc();
        let task = Task {
            parent_task_id: None,
            repository_id: crate::repository::location::ensure_repository(
                &store.sqlite,
                &worktree.display().to_string(),
            )
            .unwrap(),
            id: TaskId::new(),
            revision: 0,
            tracker_id: None,
            identifier: "LAND-1".into(),
            title: "Land it".into(),
            description: String::new(),
            tracker_synced_at: None,
            tracker_writeback: LinearWritebackState::Current,
            wave_id: None,
            project_id: None,
            worktree: Some(worktree.to_path_buf()),
            workspace_slug: "land-it".into(),
            branch: "feature".into(),
            base_commit: "deadbeef".into(),
            parent_pr_id: None,
            created_at: now,
            updated_at: now,
            rank: 0,
            assignee: None,
            due_date: None,
            state: None,
            completed_at: None,
            observation: Observation::NotRequired,
        };
        let pr = TaskPr {
            id: TaskPrId::new(),
            task_id: task.id.clone(),
            sequence: 1,
            slug: task.workspace_slug.clone(),
            branch: task.branch.clone(),
            base_commit: task.base_commit.clone(),
            parent_pr_id: None,
            publication: Some(PrPublication {
                requested_at: now,
                presentation: None,
                github: Some(GithubPr {
                    number: 248,
                    url: "https://github.com/loopflowstudio/loopflow/pull/248".into(),
                    head_sha: Some("head".into()),
                }),
                merge: None,
            }),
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
        store.seed_task(&task, &pr).await.unwrap().id
    }

    fn attach_conversation(
        store: &SharedStore,
        conn: &rusqlite::Connection,
        landing: &PrLanding,
        id: &str,
        mid_turn: bool,
    ) {
        let db = &store.sqlite;
        db.test_session(id, &crate::session_record::new_artifact_key());
        conn.execute(
            "UPDATE agent_sessions SET cwd=?2, task_id=?3 WHERE id=?1",
            rusqlite::params![
                id,
                landing.worktree.to_string_lossy(),
                landing.task_id.as_ref().map(TaskId::as_str)
            ],
        )
        .unwrap();
        let attachment = db
            .attach_session(
                id,
                None,
                &db.test_lf_process(),
                None,
                &loopflow_storage::sqlite::SessionCaller {
                    agent: None,
                    capture_key: None,
                },
            )
            .unwrap();
        let me = crate::process::OsProcess::read(std::process::id())
            .unwrap()
            .unwrap();
        db.record_agent_process_identity(id, &attachment, me.pid, me.started_at)
            .unwrap();
        db.record_session_activity(
            id,
            &attachment,
            &loopflow_storage::session::SessionActivity {
                preview: None,
                observed_at: 1,
                open_tools: usize::from(mid_turn),
                pending_input: 0,
                yielded: !mid_turn,
            },
        )
        .unwrap();
    }

    #[tokio::test]
    async fn holding_conversation_gets_one_after_turn_repair_per_head() {
        for with_task in [false, true] {
            let (dir, store, mut landing) = fixture_for(with_task).await;
            let conn = rusqlite::Connection::open(dir.path().join("registry.db")).unwrap();
            attach_conversation(&store, &conn, &landing, "a", with_task);
            if let Some(task) = &landing.task_id {
                store.sqlite.choose_task_primary(task, "a").unwrap();
            }
            attach_conversation(&store, &conn, &landing, "b", false);
            let expected = if with_task { "a" } else { "b" };
            let generation = landing.generation;
            let script = script(vec![
                failure("head"),
                failure("head"),
                failure("head"),
                failure("head"),
                failure("next"),
                failure("next"),
            ]);
            for head in ["head", "head", "next"] {
                landing = check(store.clone(), landing, &script).await.unwrap();
                assert_eq!(landing.state, PrLandingState::Watching);
                assert_eq!(landing.generation, generation);
                let owners = store
                    .sqlite
                    .pr_session_repairs(&landing.repo, landing.pr_number)
                    .unwrap();
                assert_eq!(owners.len(), 1);
                assert_eq!(owners[0].session.as_str(), expected);
                let text: String = conn.query_row("SELECT text FROM steers WHERE session_id=?1 AND delivery_mode='after_turn' AND revision=?2",
                    rusqlite::params![expected, owners[0].identity], |r| r.get(0)).unwrap();
                for needle in ["#248", head, "rust", "lf commit", "lf land --no-wait"] {
                    assert!(text.contains(needle), "{text}");
                }
                assert!(!text.contains("JSON"));
            }
            assert_eq!(*script.repairs.lock().unwrap(), 0);
            assert_eq!(
                conn.query_row("SELECT count(*) FROM steers", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                2
            );
            let published: String = conn.query_row("SELECT repaired_head_sha FROM ci_incidents WHERE repair_conclusion='published'", [], |r| r.get(0)).unwrap();
            assert_eq!(published, "next");
        }
    }

    #[tokio::test]
    async fn repair_wait_survives_run_replacement_then_hands_over_and_falls_back_on_exit() {
        let (dir, store, landing) = fixture().await;
        let conn = rusqlite::Connection::open(dir.path().join("registry.db")).unwrap();
        let me = crate::process::OsProcess::read(std::process::id())
            .unwrap()
            .unwrap();
        let start = || {
            let run = store.sqlite.test_graph(
                "code",
                &landing.worktree.to_string_lossy(),
                &[("implement", None)],
                None,
            );
            conn.execute(
                "UPDATE run_attempts SET pid=?2,os_started_at=?3 WHERE lf_process_id=?1",
                rusqlite::params![run, me.pid, me.started_at],
            )
            .unwrap();
            run
        };
        let end = || {
            conn.execute(
                "UPDATE run_attempts SET ended_at=started_at,exit_code=0 WHERE ended_at IS NULL",
                [],
            )
            .unwrap()
        };
        let script = script((0..12).map(|_| failure("head")).collect());
        let first = start();
        let mut repeated = super::RepeatedFailure::default();
        let mut saved = landing.clone();
        for i in 0..4 {
            if i == 1 {
                attach_conversation(&store, &conn, &landing, "holder", false);
                end();
                start();
                conn.execute("UPDATE pr_landings SET repair_waiting_since=1", [])
                    .unwrap();
            }
            super::check_landing(&store, &saved, &script.io(), &mut repeated)
                .await
                .unwrap();
            saved = super::read_landing(&store, &landing.id).await.unwrap();
            assert_eq!(saved.state, PrLandingState::Watching);
            assert_eq!(saved.generation, landing.generation);
            let wait = saved.repair_wait.as_ref().unwrap();
            assert!(wait.on.starts_with("Graph run "));
            assert_eq!(wait.on.contains(first.as_str()), i == 0);
            if i > 0 {
                assert_eq!(wait.since.unix_timestamp(), 1);
            }
            assert_eq!(
                conn.query_row("SELECT count(*) FROM steers", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
        end();
        let handed = check(store.clone(), saved, &script).await.unwrap();
        assert!(handed.repair_wait.is_none());
        assert!(store.sqlite.has_undelivered_steers("holder").unwrap());
        assert_eq!(*script.repairs.lock().unwrap(), 0);
        conn.execute(
            "UPDATE agent_sessions SET agent_ended_at=agent_started_at WHERE id='holder'",
            [],
        )
        .unwrap();
        let resumed = check(store.clone(), handed, &script).await.unwrap();
        assert_eq!(resumed.state, PrLandingState::Watching);
        assert_eq!(*script.repairs.lock().unwrap(), 1);
        assert!(store
            .sqlite
            .pr_session_repairs(&landing.repo, landing.pr_number)
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn batch_and_unresolved_sessions_wait_only_while_checks_fail() {
        let (dir, store, landing) = fixture().await;
        let conn = rusqlite::Connection::open(dir.path().join("registry.db")).unwrap();
        attach_conversation(&store, &conn, &landing, "busy", false);
        conn.execute("UPDATE agent_sessions SET interactive=0", [])
            .unwrap();
        let script = script(vec![
            failure("head"),
            failure("head"),
            failure("head"),
            failure("head"),
            LandingObservation::Passing {
                head_sha: "head".into(),
            },
        ]);
        let batch = check(store.clone(), landing, &script).await.unwrap();
        assert_eq!(batch.repair_wait.as_ref().unwrap().on, "Session busy");
        conn.execute(
            "UPDATE agent_sessions SET interactive=1,agent_os_started_at=NULL",
            [],
        )
        .unwrap();
        let unknown = check(store.clone(), batch, &script).await.unwrap();
        assert_eq!(
            unknown.repair_wait.as_ref().unwrap().on,
            "Session busy (unresolved)"
        );
        let passing = check(store.clone(), unknown, &script).await.unwrap();
        assert!(passing.repair_wait.is_none());
        assert_eq!(*script.repairs.lock().unwrap(), 0);
        assert!(!store.sqlite.has_undelivered_steers("busy").unwrap());
    }

    #[tokio::test]
    async fn a_replacement_conversation_gets_its_own_steer_without_backoff() {
        let (dir, store, landing) = fixture().await;
        let conn = rusqlite::Connection::open(dir.path().join("registry.db")).unwrap();
        attach_conversation(&store, &conn, &landing, "first", false);
        let script = script((0..4).map(|_| failure("head")).collect());
        let handed = check(store.clone(), landing, &script).await.unwrap();
        conn.execute(
            "UPDATE agent_sessions SET agent_ended_at=agent_started_at WHERE id='first'",
            [],
        )
        .unwrap();
        attach_conversation(&store, &conn, &handed, "second", false);
        let saved = check(store.clone(), handed, &script).await.unwrap();
        let open = store
            .sqlite
            .pr_session_repairs(&saved.repo, saved.pr_number)
            .unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].session.as_str(), "second");
        assert!(store.sqlite.has_undelivered_steers("second").unwrap());
        assert_eq!(*script.repairs.lock().unwrap(), 0);
    }

    fn failure(head: &str) -> LandingObservation {
        LandingObservation::Failing {
            head_sha: head.into(),
            failing_checks: vec![CiCheck {
                name: "rust".into(),
                url: None,
            }],
        }
    }
    fn merged() -> LandingObservation {
        LandingObservation::Merged {
            head_sha: "head".into(),
            merge_commit: "merge".into(),
        }
    }

    #[tokio::test]
    async fn deleted_checkout_preserves_landing_until_it_can_be_observed() {
        let (_directory, store, landing) = fixture().await;
        let landing = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
        std::fs::remove_dir_all(&landing.worktree).unwrap();
        let script = script(vec![merged()]);
        let skipped = check(store.clone(), landing.clone(), &script)
            .await
            .unwrap();
        assert_eq!(skipped, landing);
        assert_eq!(
            store.get_pr_landing(&landing.id).await.unwrap(),
            Some(landing.clone())
        );
        assert!(!landing.worktree.exists());

        std::fs::create_dir(&landing.worktree).unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&landing.worktree)
            .status()
            .unwrap()
            .success());
        let observed = check(store, landing, &script).await.unwrap();
        assert_eq!(observed.state, PrLandingState::Merged);
    }

    #[tokio::test]
    async fn landing_wait_missing_record_is_a_failure_not_a_hold() {
        let (_directory, store, _) = fixture().await;
        let missing = loopflow_storage::pr_landing::PrLandingId::from_raw("missing");
        let result = wait_for_landing(&store, &missing, LandingIo::github()).await;
        assert!(matches!(result, Err(OpsError::Message(reason)) if reason.contains("disappeared")));
    }

    #[tokio::test]
    async fn a_persons_dequeue_blocks_naming_them_without_launching_a_repair() {
        let (_directory, store, landing) = fixture().await;
        let script = script(vec![LandingObservation::Withdrawn {
            head_sha: "head".into(),
            removal: ManualRemoval {
                at: "2026-10-22T20:13:13Z".parse().unwrap(),
                actor: Some("jacklionheart".into()),
                queued: true,
            },
        }]);
        assert!(check(store.clone(), landing.clone(), &script)
            .await
            .is_err());
        let blocked = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
        assert_eq!(blocked.state, PrLandingState::Blocked);
        assert_eq!(
            blocked.blocked_reason.as_deref(),
            Some(
                "jacklionheart removed #248 from the merge queue at 2026-10-22T20:13:13+00:00; \
                 run lf land to resume landing"
            )
        );
        assert_eq!(*script.repairs.lock().unwrap(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_continues_through_blocks_until_merge() {
        let (_directory, store, landing) = fixture().await;
        let script = Script::new(
            vec![
                LandingObservation::Withdrawn {
                    head_sha: "head".into(),
                    removal: ManualRemoval {
                        at: "2026-10-22T20:13:13Z".parse().unwrap(),
                        actor: None,
                        queued: false,
                    },
                },
                failure("head"),
                failure("head"),
                merged(),
            ],
            Some("Task checkout Machine is unknown"),
        );
        wait_for_landing(&store, &landing.id, script.io())
            .await
            .unwrap();
        assert_eq!(*script.repairs.lock().unwrap(), 1);
        assert!(script.observations.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn github_request_failures_keep_retrying_until_merge() {
        let (_directory, store, landing) = fixture().await;
        let script = script(vec![merged()]);
        for error in [
            "timeout",
            "rate limit exceeded",
            "HTTP 503",
            "connect: no route to host",
        ] {
            script.observations.lock().unwrap().push_front(Err(error));
        }
        wait_for_landing(&store, &landing.id, script.io())
            .await
            .unwrap();
        assert!(script.observations.lock().unwrap().is_empty());
        assert_eq!(*script.repairs.lock().unwrap(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn changed_cause_head_and_recovered_checks_each_break_a_streak() {
        let (_directory, store, landing) = fixture().await;
        // Each refusal needs a failing observation and confirmation.
        let mut reads = vec![failure("head"); 6];
        reads.extend(vec![failure("next"); 4]);
        for recovered in [
            LandingObservation::Passing {
                head_sha: "next".into(),
            },
            LandingObservation::Pending {
                head_sha: "next".into(),
            },
        ] {
            reads.push(recovered);
            reads.extend(vec![failure("next"); 4]);
        }
        reads.push(merged());
        let script = script(reads);
        let repairs = script.clone();
        let repair: RepairCi = Arc::new(move |_, _, _, _| {
            let mut count = repairs.repairs.lock().unwrap();
            *count += 1;
            Err(super::repair_error(if *count == 1 {
                "missing skill"
            } else {
                "invalid config"
            }))
        });
        wait_for_landing(
            &store,
            &landing.id,
            LandingIo::scripted(script.observe(), repair),
        )
        .await
        .unwrap();
        assert_eq!(*script.repairs.lock().unwrap(), 9);
    }

    #[tokio::test]
    async fn repeated_settlement_holds_after_merge_do_not_count_as_repair_failures() {
        let (_directory, store, landing) = fixture_for(true).await;
        let _mutation = crate::ops::task::lock_task_pr_mutation(&landing.worktree).unwrap();
        let script = script(vec![merged()]);
        let io = script.io();
        let mut repeated = super::RepeatedFailure::default();
        for _ in 0..=super::TASK_RUN_ATTEMPTS {
            let current = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
            let result = super::check_landing(&store, &current, &io, &mut repeated).await;
            assert!(
                matches!(result, Err(OpsError::DeliveryHeld(ref reason)) if reason.contains("Task settlement is pending")),
                "{result:?}"
            );
            assert!(!repeated.at_limit());
        }
        assert_eq!(
            store
                .get_pr_landing(&landing.id)
                .await
                .unwrap()
                .unwrap()
                .merge_commit
                .as_deref(),
            Some("merge")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn third_pre_session_exit_stops_before_launching_a_fourth_repair() {
        use loopflow_storage::graph_process::ExecutionStart;

        let (_directory, store, landing) = fixture().await;
        // Distinct incidents are due immediately, with no wall-clock backoff.
        let mut observations = Vec::new();
        for name in ["rust", "python", "swift", "swift"] {
            let failed = LandingObservation::Failing {
                head_sha: "head".into(),
                failing_checks: vec![CiCheck {
                    name: name.into(),
                    url: None,
                }],
            };
            observations.extend([failed.clone(), failed]);
        }
        observations.push(merged());
        let script = script(observations);
        let repair: RepairCi = {
            let store = store.clone();
            let script = script.clone();
            Arc::new(move |_, landing, incident, _| {
                *script.repairs.lock().unwrap() += 1;
                assert_eq!(landing.state, PrLandingState::Repairing);
                assert!(landing.blocked_reason.is_none());
                let launcher = loopflow_model::id::LfProcessId::new();
                let worker = loopflow_model::id::LfProcessId::new();
                let start = ExecutionStart {
                    started_at: 1,
                    pid: Some(std::process::id()),
                    os_started_at: Some(1),
                    caller_session: None,
                };
                assert!(store
                    .sqlite
                    .reserve_repair(&incident.identity, landing, &launcher, &start, false)
                    .unwrap());
                // The child can finish before the launcher receives its acknowledgement.
                store
                    .sqlite
                    .record_repair_error(
                        &incident.identity,
                        &worker,
                        Some(&launcher),
                        "unknown setting agents",
                    )
                    .unwrap();
                assert!(store
                    .sqlite
                    .handoff_repair(&incident.identity, &launcher, &worker, &start)
                    .unwrap());
                store
                    .sqlite
                    .record_repair_error(&incident.identity, &launcher, None, "stale launcher")
                    .unwrap();
                Ok(())
            })
        };
        let io = LandingIo::scripted(script.observe(), repair);
        let Err(OpsError::DeliveryHeld(reason)) = wait_for_landing(&store, &landing.id, io).await
        else {
            panic!("three failed startups should stop the watch");
        };
        assert_eq!(*script.repairs.lock().unwrap(), 3);
        assert_eq!(reason, "landing watch stopped after 3 identical failures: ci-fix exited before opening a Session: unknown setting agents; run `lf land` to resume");
        let saved = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
        assert_eq!(saved.state, PrLandingState::Blocked);
        assert_eq!(saved.blocked_reason, Some(reason));
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_refusals_survive_request_errors_and_rearm_starts_a_fresh_watch() {
        let (_directory, store, landing) = fixture_for(true).await;
        let task = landing.task_id.as_ref().unwrap();
        let auto = store.sqlite.task_auto(task).unwrap();
        for watch in 0..2 {
            if watch == 1 {
                let armed = store
                    .start_or_join_pr_landing(&landing, None)
                    .await
                    .unwrap();
                assert_eq!(armed.state, PrLandingState::Watching);
                assert!(armed.blocked_reason.is_none());
            }
            let mut reads = vec![failure("head"); 6];
            reads.push(LandingObservation::Closed {
                head_sha: "head".into(),
            });
            let script = Script::new(reads, Some("invalid config"));
            script
                .observations
                .lock()
                .unwrap()
                .insert(2, Err("connect: no route to host"));
            let io = script.io();
            let Err(OpsError::DeliveryHeld(reason)) =
                wait_for_landing(&store, &landing.id, io).await
            else {
                panic!("the third refusal should stop the watch");
            };
            assert_eq!(*script.repairs.lock().unwrap(), 3);
            assert!(reason.contains("3 identical failures: ci-fix blocked: invalid config"));
            let saved = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
            assert_eq!(saved.state, PrLandingState::Blocked);
            assert_eq!(saved.blocked_reason.as_ref(), Some(&reason));
            let incidents = store
                .sqlite
                .ci_incidents_since(OffsetDateTime::UNIX_EPOCH, None, None)
                .unwrap();
            assert_eq!(incidents[0].incident.blocked_reason.as_ref(), Some(&reason));
            assert_eq!(store.sqlite.task_auto(task).unwrap(), auto);
        }
    }

    #[tokio::test]
    async fn a_finished_repair_starts_the_next_attempt_after_its_backoff() {
        let (_directory, store, landing) = fixture().await;
        let now = OffsetDateTime::now_utc();
        let base = super::ci_incident(
            &landing,
            &[CiCheck {
                name: "rust".into(),
                url: None,
            }],
            now,
        );
        let NextAttempt::Due(first) = next_attempt(&store, &landing, base.clone(), now).unwrap()
        else {
            panic!("the first attempt is due at once");
        };
        assert_eq!(first.identity, base.identity);
        store.observe_ci_incident(&first).await.unwrap();
        store
            .record_ci_response(&first.identity, &landing.id, landing.generation, now)
            .await
            .unwrap();
        assert!(matches!(
            next_attempt(&store, &landing, base.clone(), now).unwrap(),
            NextAttempt::BackingOff { attempt: 2, .. }
        ));
        let later = now + time::Duration::seconds(61);
        let NextAttempt::Due(second) = next_attempt(&store, &landing, base.clone(), later).unwrap()
        else {
            panic!("the second attempt is due after one minute");
        };
        assert_eq!(second.identity, format!("{}#2", base.identity));
        assert_eq!(super::repair_backoff(2), 60);
        assert_eq!(super::repair_backoff(4), 240);
        assert_eq!(super::repair_backoff(40), 30 * 60);
    }

    #[tokio::test]
    async fn repair_disarm_keeps_landing_until_the_repair_rearms_and_merges() {
        let (_directory, store, landing) = fixture().await;
        let incident = ci_incident(
            &landing,
            &[CiCheck {
                name: "rust".into(),
                url: None,
            }],
            OffsetDateTime::now_utc(),
        );
        store.observe_ci_incident(&incident).await.unwrap();
        // A repair whose run is this live test process. The journal's row
        // stands in for the one `ci_incidents` still references.
        {
            let pid = std::process::id();
            let born = crate::process::os_process::process_started_at(pid)
                .unwrap()
                .unwrap();
            let conn = store.sqlite.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO processes(id,trace_id,started_at) VALUES('00000000-0000-4000-8000-000000000577','fixture',1)",
                [],
            )
            .unwrap();
            conn.execute(
                    "UPDATE ci_incidents SET repair_lf_process_id='00000000-0000-4000-8000-000000000577',
                        repair_started_at=?2,repair_pid=?3,repair_os_started_at=?4 WHERE identity=?1",
                    rusqlite::params![
                        &incident.identity,
                        OffsetDateTime::now_utc().unix_timestamp(),
                        pid,
                        born
                    ],
                )
                .unwrap();
        }
        // The repair's own disarm leaves a green head without a merge request;
        // a check confirms a failure with a second read.
        let disarmed = LandingObservation::Failing {
            head_sha: "head".into(),
            failing_checks: vec![CiCheck {
                name: "merge-request (repair-disarmed)".into(),
                url: None,
            }],
        };
        let script = script(vec![disarmed.clone(), disarmed, merged()]);
        let paused = check(store.clone(), landing, &script).await.unwrap();
        assert_eq!(paused.state, PrLandingState::Watching);
        assert!(paused.blocked_reason.is_none());
        let landed = check(store, paused, &script).await.unwrap();
        assert_eq!(landed.state, PrLandingState::Merged);
        assert_eq!(*script.repairs.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn each_merge_group_run_that_evicts_a_head_admits_its_own_repair() {
        let (_directory, store, landing) = fixture().await;
        let evicted = |run: &str| LandingObservation::Failing {
            head_sha: "head".into(),
            failing_checks: vec![CiCheck {
                name: "merge-queue (failed_checks)".into(),
                url: Some(format!("https://github.com/o/r/actions/runs/{run}")),
            }],
        };
        // A check confirms a failure with a second read.
        let script = script(vec![
            evicted("A"),
            evicted("A"),
            evicted("A"),
            evicted("A"),
            evicted("B"),
            evicted("B"),
        ]);
        let repaired = check(store.clone(), landing, &script).await.unwrap();
        assert_eq!(*script.repairs.lock().unwrap(), 1);
        // The same run again is that incident's next attempt, after its backoff.
        let backing_off = check(store.clone(), repaired, &script).await.unwrap();
        assert_eq!(backing_off.state, PrLandingState::Repairing);
        assert_eq!(*script.repairs.lock().unwrap(), 1);
        check(store, backing_off, &script).await.unwrap();
        assert_eq!(*script.repairs.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn finite_checks_return_pending_then_finish_only_after_merge() {
        let (_directory, store, landing) = fixture().await;
        let script = script(vec![
            LandingObservation::Pending {
                head_sha: "new-head".into(),
            },
            LandingObservation::Merged {
                head_sha: "new-head".into(),
                merge_commit: "merge".into(),
            },
        ]);
        let pending = check(store.clone(), landing, &script).await.unwrap();
        assert_eq!(pending.state, PrLandingState::Watching);
        assert!(pending.supervisor.is_none());
        assert!(pending.merge_commit.is_none());
        assert_eq!(pending.observed_head_sha, "new-head");
        assert_eq!(pending.requested_head_sha, "head");
        assert_eq!(*script.repairs.lock().unwrap(), 0);
        let landed = check(store.clone(), pending, &script).await.unwrap();
        assert_eq!(landed.state, PrLandingState::Merged);
        assert_eq!(landed.merge_commit.as_deref(), Some("merge"));
    }

    #[tokio::test]
    async fn unchanged_incident_gets_one_repair_across_ticks_and_still_observes_merge() {
        let (_directory, store, landing) = fixture().await;
        // Order and duplicates cannot change an incident; repository-specific
        // checks receive the same repair admission as any other required check.
        let failures = |names: &[&str]| LandingObservation::Failing {
            head_sha: "head".into(),
            failing_checks: names
                .iter()
                .map(|name| CiCheck {
                    name: (*name).into(),
                    url: None,
                })
                .collect(),
        };
        let script = script(vec![
            failures(&["rust", "scratch-clear", "rust"]),
            failures(&["scratch-clear", "rust"]),
            failures(&["rust", "scratch-clear"]),
            failures(&["scratch-clear", "scratch-clear", "rust"]),
            merged(),
        ]);
        let pending = check(store.clone(), landing, &script).await.unwrap();
        assert_eq!(pending.state, PrLandingState::Watching);
        // The unchanged failure waits out the next attempt's backoff.
        let backing_off = check(store.clone(), pending.clone(), &script)
            .await
            .unwrap();
        assert_eq!(backing_off.state, PrLandingState::Repairing);
        assert_eq!(*script.repairs.lock().unwrap(), 1);
        let merged = check(store.clone(), backing_off, &script).await.unwrap();
        assert_eq!(merged.state, PrLandingState::Merged);
        let incidents = store
            .ci_incidents_since(OffsetDateTime::UNIX_EPOCH, None, None)
            .await
            .unwrap();
        assert_eq!(incidents.len(), 1);
        assert_eq!(incidents[0].incident.failure_set, ["rust", "scratch-clear"]);
        assert!(incidents[0].incident.responded_at.is_some());
    }

    #[tokio::test]
    async fn recovered_checks_clear_a_block_without_another_repair() {
        let (_directory, store, landing) = fixture().await;
        let script = Script::new(
            vec![
                failure("head"),
                failure("head"),
                LandingObservation::Passing {
                    head_sha: "head".into(),
                },
            ],
            Some("needs a secret"),
        );
        assert!(check(store.clone(), landing.clone(), &script)
            .await
            .is_err());
        let blocked = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
        assert_eq!(blocked.state, PrLandingState::Blocked);
        let recovered = check(store, blocked, &script).await.unwrap();
        assert_eq!(recovered.state, PrLandingState::Watching);
        assert!(recovered.blocked_reason.is_none());
        assert_eq!(*script.repairs.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn changed_confirmation_never_repairs_the_stale_head() {
        let (_directory, store, landing) = fixture().await;
        let script = script(vec![failure("head"), failure("other")]);
        let pending = check(store, landing, &script).await.unwrap();
        assert_eq!(pending.state, PrLandingState::Watching);
        assert_eq!(*script.repairs.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn confirmation_can_settle_a_merge_without_repair() {
        let (_directory, store, landing) = fixture().await;
        let script = script(vec![failure("head"), merged()]);
        let landed = check(store.clone(), landing, &script).await.unwrap();
        assert_eq!(landed.state, PrLandingState::Merged);
        assert_eq!(landed.merge_commit.as_deref(), Some("merge"));
        assert_eq!(*script.repairs.lock().unwrap(), 0);
        let incidents = store
            .ci_incidents_since(OffsetDateTime::UNIX_EPOCH, None, None)
            .await
            .unwrap();
        assert!(incidents[0].incident.responded_at.is_none());
        assert!(incidents[0].incident.merged_at.is_some());
    }

    #[tokio::test]
    async fn failed_repair_does_not_hide_a_later_merge() {
        let (_directory, store, landing) = fixture().await;
        let script = Script::new(
            vec![failure("head"), failure("head"), merged()],
            Some("provider exited after publish"),
        );
        assert!(check(store.clone(), landing.clone(), &script)
            .await
            .is_err());
        let blocked = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
        assert!(blocked
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("provider exited"));
        let landed = check(store, blocked, &script).await.unwrap();
        assert_eq!(landed.state, PrLandingState::Merged);
    }

    #[tokio::test]
    async fn unavailable_observation_keeps_delivery_pending_and_releases_claim() {
        let (_directory, store, landing) = fixture().await;
        let error = reconcile_pr_landing(
            store.clone(),
            landing.clone(),
            LandingIo::scripted(
                Arc::new(|_| Err(OpsError::Message("network failure".into()))),
                Arc::new(|_, _, _, _| panic!("failed reads cannot start repair")),
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "network failure");
        let saved = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
        assert_eq!(saved.state, PrLandingState::Watching);
        assert!(saved.supervisor.is_none());
    }

    #[tokio::test]
    async fn superseded_watcher_cannot_finish_or_admit_repair_for_replacement() {
        let (_directory, store, original) = fixture().await;
        let replacement = PrLanding::new(
            NewPrLanding {
                repo: original.repo.clone(),
                pr_number: original.pr_number,
                worktree: original.worktree.clone(),
                branch: original.branch.clone(),
                task_id: None,
                workspace_id: None,
                requested_head_sha: "force-pushed".into(),
            },
            original.created_at,
        )
        .unwrap();
        let observation = {
            let store = store.clone();
            let replacement = replacement.clone();
            Arc::new(move |_: &PrLanding| {
                store
                    .sqlite
                    .start_or_join_pr_landing(&replacement, None)
                    .unwrap();
                Ok(merged())
            })
        };
        let error = wait_for_landing(
            &store,
            &original.id,
            LandingIo::scripted(observation, Arc::new(|_, _, _, _| panic!("stale repair"))),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("superseded by a new head"));
        let old = store.get_pr_landing(&original.id).await.unwrap().unwrap();
        assert!(old.superseded_at.is_some());
        assert!(old.generation > original.generation);
        assert!(old.supervisor.is_none());
        assert_eq!(old.requested_head_sha, original.requested_head_sha);
        assert_eq!(old.state, PrLandingState::Watching);
        assert_eq!(old.merge_commit, None);
        assert!(!store.update_pr_landing(&original).await.unwrap());
        assert!(store
            .start_or_join_pr_landing(&replacement, Some(&old.id))
            .await
            .is_err());

        let failing = script(vec![failure("force-pushed"), failure("force-pushed")]);
        let new = check(store.clone(), replacement.clone(), &failing)
            .await
            .unwrap();
        assert_eq!(new.state, PrLandingState::Watching);
        assert_eq!(*failing.repairs.lock().unwrap(), 1);
        let rows = store
            .ci_incidents_since(OffsetDateTime::UNIX_EPOCH, None, None)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].incident.landing_id.as_ref(), Some(&replacement.id));
        assert_eq!(
            rows[0].incident.claimed_landing_generation,
            Some(replacement.generation)
        );
    }

    #[tokio::test]
    async fn closed_unmerged_never_counts_as_landed() {
        let (_directory, store, landing) = fixture().await;
        let closed = script(vec![LandingObservation::Closed {
            head_sha: "head".into(),
        }]);
        assert!(check(store.clone(), landing.clone(), &closed)
            .await
            .is_err());
        let saved = store.get_pr_landing(&landing.id).await.unwrap().unwrap();
        assert_eq!(saved.state, PrLandingState::Closed);
        assert!(saved.merge_commit.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn overlapping_check_returns_while_canceled_repair_retains_its_lock() {
        let (_directory, store, landing) = fixture().await;
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let entered = Mutex::new(Some(entered));
        let held = Mutex::new(held);
        let first = tokio::spawn(reconcile_pr_landing(
            store.clone(),
            landing.clone(),
            LandingIo::scripted(
                Arc::new(|_| Ok(failure("head"))),
                Arc::new(move |_, _, _, _| {
                    entered.lock().unwrap().take().unwrap().send(()).unwrap();
                    held.lock().unwrap().recv().unwrap();
                    Ok(())
                }),
            ),
        ));
        started.await.unwrap();
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());
        let competitor = script(vec![merged()]);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            check(store.clone(), landing.clone(), &competitor),
        )
        .await;
        release.send(()).unwrap();
        assert!(result.unwrap().is_ok());
        assert_eq!(*competitor.repairs.lock().unwrap(), 0);
        assert_eq!(competitor.observations.lock().unwrap().len(), 1);
        assert_eq!(
            store
                .get_pr_landing(&landing.id)
                .await
                .unwrap()
                .unwrap()
                .state,
            PrLandingState::Repairing
        );
    }
}
