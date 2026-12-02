//! The hub: one reachable Machine that a plan without Linear or Asana is
//! exchanged with live. It carries stamped records and decides nothing; this
//! is which Machine it is, one exchange with it, and its answers.
use std::path::Path;
use std::time::{Instant, SystemTime};

use anyhow::{anyhow, bail, ensure, Context, Result};

use crate::machine::client::Connection;
use crate::machine::wire::{PlanApplied, PlanChanges, Secrets, Selection, Sender, ServerOperation};
use loopflow_model::durable::{Machine, RepositoryId};
use loopflow_storage::sqlite::plan_carriers::{
    Carrier, CarrierDestination, CarrierScope, NotTaken, PlanCarrier,
};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::edit::StampedRecord;

use super::plan_carriers::{
    backoff, carrier_error, lock, unix_millis, IncomingCheck, UNOWNED_POLL_INTERVAL, WAIT,
};

/// About half a control message, so one request or answer never needs a
/// ticketed connection.
const BUDGET: usize = crate::machine::wire::MAX_MESSAGE / 2;

/// The Machine this one exchanges its plan with; `None` on a Machine with no
/// hub or that is its own hub.
pub fn hub(store: &SqliteStore) -> Result<Option<Machine>> {
    let config = crate::config::placement::global_settings_at(&store.home_dir()?)?;
    let Some(id) = config.hub else {
        return Ok(None);
    };
    if crate::store::machines::local_machine(store)?.id == id {
        return Ok(None);
    }
    crate::store::machines::machine_by_id(store, &id)?
        .map(Some)
        .ok_or_else(|| anyhow!("hub {id} is not an added Machine; run `lf machine add` for it, or `lf machine hub --clear`"))
}

#[derive(Debug)]
pub struct HubDestination {
    pub machine: Machine,
    pub state: CarrierDestination,
}

impl HubDestination {
    pub(super) fn new(machine: Machine, scope: CarrierScope) -> Self {
        let state = CarrierDestination {
            carrier: Carrier::Hub,
            peer: machine.id.to_string(),
            scope,
        };
        Self { machine, state }
    }
}

pub(super) fn destination(
    store: &SqliteStore,
    scope: CarrierScope,
) -> Result<Option<HubDestination>> {
    Ok(hub(store)?.map(|machine| HubDestination::new(machine, scope)))
}

/// `lf machine hub <machine>` and `--clear` (`None`). The plan stays on this
/// Machine either way; a new hub is sent all of it once.
pub fn set_hub(
    store: &SqliteStore,
    hub: Option<&loopflow_model::durable::MachineId>,
) -> Result<()> {
    crate::config::placement::write_global(
        &store.home_dir()?,
        &["hub"],
        hub.map(|id| id.as_str().into()),
    )?;
    if hub.is_none() {
        store.forget_carrier(Carrier::Hub)?;
    }
    Ok(())
}

// ---- Another Machine's side ----

/// [`exchange`] for `repo`, when it has no Linear or Asana, for as long as
/// the hub takes: a move waits for its plan to be there.
pub async fn sync(store: &crate::store::Store, repo: &str) -> Result<()> {
    super::plan_carriers::on_thread(store, repo, |store, repo| exchange(store, repo, Why::Asked))
        .await
}

/// Why an exchange runs, which is how long it may take.
#[derive(Debug)]
pub(super) enum Why {
    /// Someone asked for the plan: as long as the hub takes.
    Asked,
    /// A read nobody asked for, over by then.
    Read(Instant),
    /// The owner poll already has a shared attempt window.
    Owned(Instant),
    /// Memory and Session checks share the destination's minute window.
    Poll {
        until: Instant,
        session: Option<IncomingCheck>,
    },
    /// After a save, catch up if needed and publish within the deadline.
    Save(Instant),
    /// The Machine clock retries records the configured hub still owes.
    Pending { until: Instant, now: SystemTime },
}

/// Retry hub publication from the saved cursor, even when no Work or Memory
/// watch is open. Each checkout gets its own deadline.
pub fn exchange_pending(store: &SqliteStore) -> Result<()> {
    exchange_pending_at(store, SystemTime::now(), |repo, destination, why| {
        exchange_to(store, repo, destination, why, false)
    })
}

fn exchange_pending_at(
    store: &SqliteStore,
    now: SystemTime,
    mut run: impl FnMut(&str, &HubDestination, Why) -> Result<()>,
) -> Result<()> {
    let Some(machine) = hub(store)? else {
        return Ok(());
    };
    for path in store.hub_repository_candidates(&machine.id)? {
        if !path.is_dir() {
            continue;
        }
        let repo = path.to_string_lossy();
        let why = Why::Pending {
            until: Instant::now() + WAIT,
            now,
        };
        let result = super::plan_carriers::resolved_scope(&repo)
            .and_then(|scope| run(&repo, &HubDestination::new(machine.clone(), scope), why));
        if let Err(error) = result {
            tracing::debug!(%repo, error = %format!("{error:#}"), "hub plan exchange pending");
        }
    }
    Ok(())
}

/// Read the hub before publication and record the two outcomes separately.
/// A save can publish immediately after a healthy incoming check.
pub(super) fn exchange(store: &SqliteStore, repo: &str, why: Why) -> Result<()> {
    let Some(destination) = destination(store, super::plan_carriers::resolved_scope(repo)?)? else {
        return Ok(());
    };
    exchange_to(store, repo, &destination, why, false)
}

pub(super) fn exchange_to(
    store: &SqliteStore,
    repo: &str,
    destination: &HubDestination,
    why: Why,
    only_new: bool,
) -> Result<()> {
    exchange_with(
        store,
        repo,
        destination,
        why,
        only_new,
        |hub, repository, until| {
            let mut connection = open(store, repo, hub, repository, until)?;
            Ok(move |operation| {
                connection
                    .request_until(operation, until)
                    .map(|answer| answer.result)
            })
        },
    )
}

fn exchange_with<F>(
    store: &SqliteStore,
    repo: &str,
    destination: &HubDestination,
    why: Why,
    only_new: bool,
    connect: impl FnOnce(&Machine, &RepositoryId, Option<Instant>) -> Result<F>,
) -> Result<()>
where
    F: FnMut(ServerOperation) -> Result<serde_json::Value>,
{
    let Some(repository) = store.repository_id(repo)? else {
        return Ok(());
    };
    let (until, session) = match &why {
        Why::Asked => (None, None),
        Why::Read(until) | Why::Owned(until) | Why::Save(until) | Why::Pending { until, .. } => {
            (Some(*until), None)
        }
        Why::Poll { until, session } => (Some(*until), session.as_ref()),
    };
    let poll = matches!(why, Why::Poll { .. });
    let tick = match why {
        Why::Pending { now, .. } => Some(now),
        _ => None,
    };
    let pending = tick.is_some();
    let requested = tick.unwrap_or_else(SystemTime::now);
    let now = unix_millis(requested);
    let explicit = matches!(why, Why::Asked | Why::Save(_));
    let requested_at = session.map_or(now, |check| check.requested_at);
    let window = UNOWNED_POLL_INTERVAL.as_secs() as i64;
    let attempted_recently = |held: &PlanCarrier| {
        held.inbound_attempted_at
            .is_some_and(|at| now / 1_000 - at < window)
    };
    let settled_recently = |held: &PlanCarrier| {
        held.inbound_checked_at
            .is_some_and(|at| requested_at - at < window * 1_000)
    };
    let current = || store.current_carrier(repo, &destination.state);
    let waiting_to_publish =
        |held: &PlanCarrier| !explicit && backoff::publication(held, now / 1_000);
    let publication_due = |held: Option<&PlanCarrier>| {
        if held.is_some_and(waiting_to_publish) {
            return Ok(false);
        }
        store.has_unsent_plan(
            repo,
            held.map_or(0, |held| held.sent_seq),
            destination.state.scope,
        )
    };
    if pending && !publication_due(current()?.as_ref())? {
        return Ok(());
    }
    if (only_new || (poll && session.is_none()))
        && current()?
            .as_ref()
            .is_some_and(|held| only_new || attempted_recently(held))
    {
        return Ok(());
    }
    let Some(_turn) = lock(store, "plan-hub", &repository, until, || {
        let Some(session) = session else {
            return Ok(false);
        };
        session.wait_for_turn(&repository);
        let settled = current()?.as_ref().is_some_and(settled_recently);
        if settled {
            session.settled();
        }
        Ok(settled)
    })?
    else {
        return Ok(());
    };
    let configured = crate::observe::live(|| {
        self::destination(store, super::plan_carriers::resolved_scope(repo)?)
    })?;
    if configured.is_none_or(|configured| configured.state != destination.state) {
        if let Some(session) = session {
            session.settled();
        }
        return Ok(());
    }
    let held = current()?;
    if pending && !publication_due(held.as_ref())? {
        return Ok(());
    }
    if let Some(held) = &held {
        if only_new || (session.is_some() && settled_recently(held)) {
            if let Some(session) = session {
                session.settled();
            }
            return Ok(());
        }
        if poll && attempted_recently(held) {
            if let Some(session) = session {
                session.check_started();
                bail!("the last incoming hub check did not finish");
            }
            return Ok(());
        }
    }
    if until.is_some_and(|deadline| Instant::now() >= deadline) {
        bail!("the hub check did not start in time");
    }
    if let Some(session) = session {
        session.check_started();
    }
    let held = match held {
        Some(held) => held,
        None => store.select_destination(repo, &destination.state)?,
    };
    let read = match why {
        Why::Pending { .. } => !attempted_recently(&held),
        Why::Save(_) => {
            held.inbound_checked_at.is_none()
                || held.inbound_error.is_some()
                || held.not_taken.is_some()
        }
        _ => true,
    };
    if !read && !pending && !store.has_unsent_plan(repo, held.sent_seq, held.scope)? {
        return Ok(());
    }
    if read {
        let automatic = poll || pending || matches!(why, Why::Owned(_));
        let attempted =
            automatic.then(|| unix_millis(tick.unwrap_or_else(SystemTime::now)) / 1_000);
        store.begin_incoming_check(repo, Carrier::Hub, attempted)?;
    }
    let connection = connect(&destination.machine, &repository, until);
    let (mut call, incoming) = match connection {
        Ok(mut call) => {
            let incoming = if read {
                receive(store, &mut call, repo, &repository, &held)
            } else {
                Ok(())
            };
            (Some(call), incoming)
        }
        Err(error) => (None, Err(error)),
    };
    if read {
        let error = carrier_error(incoming.as_ref().err());
        store.settle_incoming_check(
            repo,
            Carrier::Hub,
            error.as_deref(),
            unix_millis(SystemTime::now()),
            now / 1_000,
        )?;
        if let Some(session) = session {
            session.settled();
        }
    }
    let record_publication = |error: Option<&str>| -> Result<()> {
        store.record_publication(repo, Carrier::Hub, error, now / 1_000)?;
        Ok(())
    };
    let Some(call) = call.as_mut() else {
        if !read || pending {
            record_publication(carrier_error(incoming.as_ref().err()).as_deref())?;
        }
        return incoming;
    };
    // Applying incoming records may advance the sent watermark when caught up.
    let held = store
        .current_carrier(repo, &destination.state)?
        .context("hub carrier disappeared")?;
    if waiting_to_publish(&held) {
        return incoming;
    }
    let publication = send(store, call, repo, &repository, &held);
    let error = carrier_error(publication.as_ref().err());
    record_publication(error.as_deref())?;
    if !explicit {
        if let Some(error) = error {
            tracing::debug!(%repo, %error, "hub publication pending");
        }
        incoming
    } else {
        publication.and(incoming)
    }
}

fn receive(
    store: &SqliteStore,
    call: &mut impl FnMut(ServerOperation) -> Result<serde_json::Value>,
    repo: &str,
    repository: &RepositoryId,
    held: &PlanCarrier,
) -> Result<()> {
    let mut since = held.seen_seq;
    let mut records = Vec::new();
    let seq = loop {
        let page: PlanChanges = request(
            call,
            ServerOperation::PlanChanges {
                repository: repository.clone(),
                since,
            },
        )?;
        records.extend(page.records);
        if !page.more {
            break page.seq;
        }
        since = Some(page.seq);
    };
    let skipped = store.apply_scoped_plan_records(
        repo,
        &records,
        Some((Carrier::Hub, seq)),
        &crate::store::ownership::machine_names(store)?,
        held.scope,
    )?;
    NotTaken::of(&skipped).map_or(Ok(()), |not_taken| Err(not_taken.into()))
}

fn open(
    store: &SqliteStore,
    repo: &str,
    hub: &Machine,
    repository: &RepositoryId,
    until: Option<Instant>,
) -> Result<Connection> {
    let local = crate::store::machines::local_machine(store)?;
    let sender = Sender {
        repository: repository.clone(),
        selection: Selection {
            profile: crate::config::remote::outgoing(Some(Path::new(repo)), local.id.as_str())?,
            participant: None,
            agent: None,
            settings: None,
            source: None,
        },
        secrets: Secrets::default(),
    };
    Connection::open_on(hub, sender, until)
}

fn request<T: serde::de::DeserializeOwned>(
    call: &mut impl FnMut(ServerOperation) -> Result<serde_json::Value>,
    operation: ServerOperation,
) -> Result<T> {
    Ok(serde_json::from_value(call(operation)?)?)
}

/// Every record changed here past `sent_seq`, a page a request. The cursor
/// moves once the hub has answered a page; a page whose answer is lost goes
/// again, and the hub taking the same records twice changes nothing. From
/// the first page the hub could not write whole, the cursor stays: the later
/// pages still go, and all of them go again at the next exchange.
fn send(
    store: &SqliteStore,
    call: &mut impl FnMut(ServerOperation) -> Result<serde_json::Value>,
    repo: &str,
    repository: &RepositoryId,
    held: &PlanCarrier,
) -> Result<()> {
    let mut sent_seq = held.sent_seq;
    let mut refused = 0;
    loop {
        let page = store.scoped_plan_records_since(repo, sent_seq, BUDGET, held.scope)?;
        if !page.records.is_empty() {
            let applied: PlanApplied = request(
                call,
                ServerOperation::PlanApply {
                    repository: repository.clone(),
                    records: page.records,
                },
            )?;
            refused += applied.not_taken;
        }
        if refused == 0 {
            store.plan_sent(repo, Carrier::Hub, page.seq)?;
        }
        sent_seq = page.seq;
        if !page.more {
            ensure!(refused == 0, "the hub did not take {refused} plan records");
            return Ok(());
        }
    }
}

// ---- The hub's side ----

/// `plan.apply`: take in another Machine's records here.
pub fn apply_here(
    store: &SqliteStore,
    repository: &RepositoryId,
    records: &[StampedRecord],
) -> Result<PlanApplied> {
    let repo = checkout(store, repository)?;
    let skipped = store.apply_scoped_plan_records(
        &repo,
        records,
        None,
        &crate::store::ownership::machine_names(store)?,
        super::plan_carriers::scope(&repo),
    )?;
    Ok(PlanApplied {
        not_taken: skipped.len(),
    })
}

/// `plan.changes`: what changed here after `since`.
pub fn changes_here(
    store: &SqliteStore,
    repository: &RepositoryId,
    since: Option<i64>,
) -> Result<PlanChanges> {
    let repo = checkout(store, repository)?;
    let page = store.scoped_plan_records_since(
        &repo,
        since.unwrap_or(0),
        BUDGET,
        super::plan_carriers::scope(&repo),
    )?;
    Ok(PlanChanges {
        records: page.records,
        seq: page.seq,
        more: page.more,
    })
}

fn checkout(store: &SqliteStore, repository: &RepositoryId) -> Result<String> {
    store
        .repository_path(repository)
        .context("read the repository's checkout")?
        .ok_or_else(|| {
            anyhow!("the hub has no checkout of repository {repository}; clone it there and run `lf config repo --bind {repository}` in it, or when the hub already holds this plan, run `lf config repo --bind <id>` here with the id `lf config repo` prints in the hub's checkout")
        })
}

#[cfg(test)]
mod tests {
    use super::{apply_here, changes_here, exchange_with, set_hub, HubDestination, Why};
    use crate::machine::wire::{PlanApplied, ServerOperation};
    use crate::ops::plan_carriers::{destinations, first_read_with, unix_millis, IncomingCheck};
    use anyhow::Result;
    use loopflow_model::durable::{MemoryOwner, RepositoryId};
    use loopflow_storage::sqlite::plan_carriers::{Carrier, CurrentPlan, PlanCarrier};
    use loopflow_storage::sqlite::SqliteStore;
    use loopflow_storage::work::edit::MemoryText;
    use loopflow_storage::work::task::NewTask;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant, SystemTime};

    fn git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn canonical_path(dir: &Path) -> String {
        dir.canonicalize().unwrap().to_str().unwrap().to_owned()
    }

    struct HubFixture {
        _root: tempfile::TempDir,
        _origin: Option<loopflow_test_support::TestRepo>,
        hub_store: SqliteStore,
        clone_store: SqliteStore,
        clone_repo: String,
    }

    impl HubFixture {
        fn open_stores(root: &Path) -> (SqliteStore, SqliteStore) {
            let hub_store =
                crate::store::opening::open_ephemeral(&root.join("hub/loopflow.db")).unwrap();
            let clone_store =
                crate::store::opening::open_ephemeral(&root.join("clone/loopflow.db")).unwrap();
            let hub_machine = crate::store::machines::local_machine(&hub_store).unwrap();
            crate::store::machines::add_machine(&clone_store, &hub_machine.id, "hub", "hub")
                .unwrap();
            set_hub(&clone_store, Some(&hub_machine.id)).unwrap();
            (hub_store, clone_store)
        }

        fn hub_only() -> (Self, RepositoryId) {
            let root = tempfile::tempdir().unwrap();
            let hub_dir = root.path().join("hub-repo");
            let clone_dir = root.path().join("clone-repo");
            std::fs::create_dir_all(&hub_dir).unwrap();
            std::fs::create_dir_all(&clone_dir).unwrap();
            git(&hub_dir, &["init", "-q"]);
            git(&clone_dir, &["init", "-q"]);
            let hub_repo = canonical_path(&hub_dir);
            let clone_repo = canonical_path(&clone_dir);
            let (hub_store, clone_store) = Self::open_stores(root.path());

            let hub_repo_id =
                crate::repository::location::ensure_repository(&hub_store, &hub_repo).unwrap();
            let project =
                crate::test_support::seed_wave_project(&hub_store, &hub_repo, "plan").unwrap();
            hub_store
                .create_task(&NewTask {
                    parent_task_id: None,
                    repository_id: hub_repo_id.clone(),
                    id: loopflow_model::durable::TaskId::new(),
                    project_id: Some(project.id),
                    title: "from hub".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap();

            let registration = clone_store.repository_registration(&clone_repo).unwrap();
            assert!(clone_store
                .register_repository(&clone_repo, &registration, &hub_repo_id, true)
                .unwrap());

            (
                Self {
                    _root: root,
                    _origin: None,
                    hub_store,
                    clone_store,
                    clone_repo,
                },
                hub_repo_id,
            )
        }

        fn git_and_hub() -> Self {
            let root = tempfile::tempdir().unwrap();
            let origin = loopflow_test_support::TestRepo::new();
            let clone_dir = root.path().join("clone");
            git(
                root.path(),
                &[
                    "clone",
                    "-q",
                    origin.bare_path().to_str().unwrap(),
                    clone_dir.to_str().unwrap(),
                ],
            );
            let clone_repo = canonical_path(&clone_dir);
            let (hub_store, clone_store) = Self::open_stores(root.path());
            Self {
                _root: root,
                _origin: Some(origin),
                hub_store,
                clone_store,
                clone_repo,
            }
        }

        fn carrier(&self, carrier: Carrier) -> Option<PlanCarrier> {
            self.clone_store
                .plan_carrier(&self.clone_repo, carrier)
                .unwrap()
        }
    }

    fn exchange_in_memory(
        hub_store: &SqliteStore,
        store: &SqliteStore,
        repo: &str,
        why: Why,
        destination: &HubDestination,
    ) -> Result<()> {
        exchange_with(store, repo, destination, why, false, |_, _, _| {
            Ok(|operation| match operation {
                ServerOperation::PlanApply {
                    repository,
                    records,
                } => Ok(serde_json::to_value(apply_here(
                    hub_store,
                    &repository,
                    &records,
                )?)?),
                ServerOperation::PlanChanges { repository, since } => Ok(serde_json::to_value(
                    changes_here(hub_store, &repository, since)?,
                )?),
                other => panic!("unexpected hub op: {other:?}"),
            })
        })
    }

    fn exchange_failing(
        store: &SqliteStore,
        repo: &str,
        until: Instant,
        message: &str,
        destination: &HubDestination,
    ) -> Result<()> {
        exchange_with(
            store,
            repo,
            destination,
            Why::Read(until),
            false,
            |_, _, _| {
                Err::<fn(ServerOperation) -> Result<serde_json::Value>, _>(anyhow::anyhow!(
                    "{message}"
                ))
            },
        )
    }

    #[tokio::test]
    async fn a_hub_only_clone_reads_the_hub_on_its_first_list() {
        let (fixture, hub_repo_id) = HubFixture::hub_only();
        let hub_calls = Arc::new(AtomicUsize::new(0));
        let run = |now: i64| {
            let fixture = &fixture;
            let hub_calls = Arc::clone(&hub_calls);
            let until = Instant::now() + Duration::from_secs(60);
            async move {
                first_read_with(
                    &fixture.clone_store,
                    &fixture.clone_repo,
                    until,
                    now,
                    |_, _, _, _| async { panic!("hub-only clone must not run Git") },
                    |store, repo, until, destination| {
                        hub_calls.fetch_add(1, Ordering::SeqCst);
                        let res = exchange_in_memory(
                            &fixture.hub_store,
                            store,
                            repo,
                            Why::Read(until),
                            &destination,
                        );
                        async move { res }
                    },
                )
                .await
            }
        };

        assert!(run(1_000).await.unwrap());
        assert_eq!(hub_calls.load(Ordering::SeqCst), 1);
        let listed: Vec<String> = fixture
            .clone_store
            .open_tasks_matching(&hub_repo_id, "", None, None)
            .unwrap()
            .into_iter()
            .map(|task| task.title)
            .collect();
        assert_eq!(listed, ["from hub"]);
        assert!(fixture.carrier(Carrier::Hub).unwrap().has_read());

        // A second read skips the hub.
        assert!(!run(1_001).await.unwrap());
        assert_eq!(hub_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn replacing_the_hub_while_a_memory_save_waits_keeps_the_note_local() {
        let (fixture, repository) = HubFixture::hub_only();
        let store = &fixture.clone_store;
        let repo = &fixture.clone_repo;
        let hub = &fixture.hub_store;
        let hub_repo = hub.repository_path(&repository).unwrap().unwrap();
        let replacement = crate::store::opening::open_ephemeral(
            &fixture._root.path().join("replacement/loopflow.db"),
        )
        .unwrap();
        let replacement_machine = crate::store::machines::local_machine(&replacement).unwrap();
        crate::store::machines::add_machine(
            store,
            &replacement_machine.id,
            "replacement",
            "replacement",
        )
        .unwrap();
        let replacement_dir = fixture._root.path().join("replacement-repo");
        std::fs::create_dir(&replacement_dir).unwrap();
        git(&replacement_dir, &["init", "-q"]);
        let replacement_repo = canonical_path(&replacement_dir);
        let registration = replacement
            .repository_registration(&replacement_repo)
            .unwrap();
        assert!(replacement
            .register_repository(&replacement_repo, &registration, &repository, true)
            .unwrap());

        let save = |body: &str| {
            store
                .add_memory(
                    repo,
                    &MemoryOwner::Repository,
                    MemoryText {
                        title: None,
                        body: body.into(),
                    },
                    "test",
                )
                .unwrap()
                .id
        };
        let current_hub = || destinations(repo, Some(store)).hub.unwrap().unwrap();
        let first = save("Already shared");
        exchange_in_memory(hub, store, repo, Why::Asked, &current_hub()).unwrap();
        let before = fixture.carrier(Carrier::Hub).unwrap();
        let lock = super::lock(store, "plan-hub", &repository, None, || Ok(false)).unwrap();
        let second = save("Waiting to share");
        std::thread::scope(|scope| {
            let (resolved, queued) = std::sync::mpsc::sync_channel(0);
            let waiting = scope.spawn(move || {
                crate::observe::reading(|| {
                    let destination = current_hub();
                    resolved.send(()).unwrap();
                    let why = Why::Save(Instant::now() + Duration::from_secs(5));
                    exchange_in_memory(hub, store, repo, why, &destination)
                })
            });
            queued.recv().unwrap();
            let changed = set_hub(store, Some(&replacement_machine.id));
            drop(lock);
            changed.unwrap();
            waiting.join().unwrap().unwrap();
        });
        let read = |store: &SqliteStore, repo: &str, id: &str| {
            store
                .show_memory(repo, id, &CurrentPlan::default())
                .unwrap()
                .notes
        };
        assert_eq!(fixture.carrier(Carrier::Hub).unwrap(), before);
        assert!(read(hub, &hub_repo, first.as_str()).is_some());
        assert!(read(hub, &hub_repo, second.as_str()).is_none());
        assert_eq!(
            read(store, repo, second.as_str()).unwrap().body,
            "Waiting to share"
        );

        let destination = current_hub();
        exchange_in_memory(&replacement, store, repo, Why::Asked, &destination).unwrap();
        for note in [first, second] {
            assert!(read(&replacement, &replacement_repo, note.as_str()).is_some());
        }
        assert!(destination
            .state
            .matches(&fixture.carrier(Carrier::Hub).unwrap()));
    }

    #[test]
    fn a_hub_that_refuses_publication_still_delivers_memory() {
        let (fixture, repository) = HubFixture::hub_only();
        let store = &fixture.clone_store;
        let repo = &fixture.clone_repo;
        let hub = &fixture.hub_store;
        let hub_repo = hub.repository_path(&repository).unwrap().unwrap();
        let note = |store: &SqliteStore, repo: &str, body: &str| {
            store
                .add_memory(
                    repo,
                    &MemoryOwner::Repository,
                    MemoryText {
                        title: None,
                        body: body.into(),
                    },
                    "test",
                )
                .unwrap()
                .id
        };
        let from_hub = note(hub, &hub_repo, "Shared direction");
        let from_clone = note(store, repo, "Local direction");
        let destinations = destinations(repo, Some(store));
        let destination = destinations.hub.as_ref().unwrap().as_ref().unwrap();
        let exchange = |why, refuse| {
            exchange_with(store, repo, destination, why, false, |_, _, _| {
                Ok(|operation| match operation {
                    ServerOperation::PlanChanges { repository, since } => Ok(serde_json::to_value(
                        changes_here(hub, &repository, since)?,
                    )?),
                    ServerOperation::PlanApply {
                        repository,
                        records,
                    } => {
                        let applied = if refuse {
                            PlanApplied {
                                not_taken: records.len(),
                            }
                        } else {
                            apply_here(hub, &repository, &records)?
                        };
                        Ok(serde_json::to_value(applied)?)
                    }
                    other => panic!("unexpected hub op: {other:?}"),
                })
            })
        };
        let read = |id: &str| {
            store
                .show_memory(repo, id, &destinations.current())
                .unwrap()
        };
        let error = exchange(Why::Asked, true).unwrap_err();
        assert!(error.to_string().contains("hub did not take"), "{error}");
        let received = read(from_hub.as_str());
        assert_eq!(received.notes.unwrap().body, "Shared direction");
        assert_eq!(received.plan.incoming.notices().count(), 0);
        let held = received.plan.hub.unwrap();
        assert!(held.publication_error.is_some());
        assert_eq!(held.sent_seq, 0);

        // A reader can use the settled incoming check while another turn
        // holds the hub lock to publish.
        let publishing = super::lock(store, "plan-hub", &repository, None, || Ok(false)).unwrap();
        exchange(
            Why::Poll {
                until: Instant::now() + Duration::from_secs(5),
                session: Some(IncomingCheck::new(unix_millis(SystemTime::now()))),
            },
            false,
        )
        .unwrap();
        assert_eq!(read(from_hub.as_str()).plan.incoming.notices().count(), 0);
        drop(publishing);

        let later = note(hub, &hub_repo, "Updated direction");
        exchange(Why::Read(Instant::now() + Duration::from_secs(5)), true).unwrap();
        assert_eq!(
            read(later.as_str()).notes.unwrap().body,
            "Updated direction"
        );
        assert!(read(later.as_str())
            .plan
            .hub
            .unwrap()
            .publication_error
            .is_some());

        exchange(Why::Asked, false).unwrap();
        let held = read(from_clone.as_str()).plan.hub.unwrap();
        assert!(held.error().is_none());
        assert_eq!(
            store
                .plan_unsent(repo, held.sent_seq, held.scope, 0)
                .unwrap()
                .count,
            0
        );
        let delivered = hub
            .show_memory(&hub_repo, from_clone.as_str(), &CurrentPlan::default())
            .unwrap();
        assert_eq!(delivered.notes.unwrap().body, "Local direction");
    }

    #[test]
    fn the_hub_clock_retries_a_retirement_with_a_lost_acknowledgement() {
        let (fixture, repository) = HubFixture::hub_only();
        let store = &fixture.clone_store;
        let repo = &fixture.clone_repo;
        let hub = &fixture.hub_store;
        let hub_repo = hub.repository_path(&repository).unwrap().unwrap();
        let owner = MemoryOwner::Repository;
        let id = store
            .add_memory(
                repo,
                &owner,
                MemoryText {
                    title: None,
                    body: "Use the hub".into(),
                },
                "test",
            )
            .unwrap()
            .id;
        let mode = std::cell::Cell::new("send");
        let sent = std::cell::Cell::new(0);
        let connect =
            |_: &loopflow_model::durable::Machine, _: &RepositoryId, _: Option<Instant>| {
                Ok(|operation| match operation {
                    ServerOperation::PlanChanges { repository, since } => Ok(serde_json::to_value(
                        changes_here(hub, &repository, since)?,
                    )?),
                    ServerOperation::PlanApply {
                        repository,
                        records,
                    } => {
                        sent.set(sent.get() + 1);
                        if mode.get() == "refuse" {
                            return Ok(serde_json::to_value(PlanApplied {
                                not_taken: records.len(),
                            })?);
                        }
                        let answer = apply_here(hub, &repository, &records)?;
                        anyhow::ensure!(mode.get() != "lose reply", "the hub's reply was lost");
                        Ok(serde_json::to_value(answer)?)
                    }
                    other => panic!("unexpected hub op: {other:?}"),
                })
            };
        let tick = |now| {
            super::exchange_pending_at(store, now, |repo, dest, why| {
                exchange_with(store, repo, dest, why, false, connect)
            })
            .unwrap()
        };
        let active = || {
            hub.list_memory(&hub_repo, &owner, false, false, &CurrentPlan::default())
                .unwrap()
                .notes
                .entries
        };
        let cursor = || fixture.carrier(Carrier::Hub).unwrap().sent_seq;
        let direction = destinations(repo, Some(store));
        let destination = direction.hub.as_ref().unwrap().as_ref().unwrap();

        // No cursor exists for the first send. The next tick finds it anyway.
        assert!(fixture.carrier(Carrier::Hub).is_none());
        tick(SystemTime::now());
        assert_eq!(active()[0].id, id);
        let published = cursor();
        sent.set(0);

        mode.set("refuse");
        store.retire_memory(repo, id.as_str()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        exchange_with(store, repo, destination, Why::Save(until), false, connect).unwrap_err();
        assert_eq!(sent.get(), 1);
        assert_eq!(cursor(), published);

        // Even a healthy incoming exchange can run during publication backoff.
        mode.set("send");
        let from_hub = hub
            .add_memory(
                &hub_repo,
                &owner,
                MemoryText {
                    title: None,
                    body: "Still receiving".into(),
                },
                "test",
            )
            .unwrap()
            .id;
        exchange_with(store, repo, destination, Why::Read(until), false, connect).unwrap();
        assert!(store
            .show_memory(repo, from_hub.as_str(), &direction.current())
            .unwrap()
            .notes
            .is_some());
        assert!(active().iter().any(|entry| entry.id == id));
        assert_eq!(sent.get(), 1);

        let now = SystemTime::now();
        tick(now + Duration::from_secs(60));
        assert_eq!(sent.get(), 1);
        mode.set("lose reply");
        tick(now + Duration::from_secs(120));
        assert_eq!(sent.get(), 2);
        assert_eq!(cursor(), published);
        assert!(active().iter().all(|entry| entry.id != id));
        let applied = hub
            .plan_records_since(&hub_repo, 0, usize::MAX)
            .unwrap()
            .seq;

        mode.set("send");
        tick(now + Duration::from_secs(360));
        assert_eq!(sent.get(), 3);
        assert!(cursor() > published);
        assert_eq!(
            hub.plan_records_since(&hub_repo, 0, usize::MAX)
                .unwrap()
                .seq,
            applied
        );
        assert!(store
            .hub_repository_candidates(&destination.machine.id)
            .unwrap()
            .is_empty());
        tick(now + Duration::from_secs(420));
        assert_eq!(sent.get(), 3);

        // A turn selected before the hub was cleared leaves the local note queued.
        store.retire_memory(repo, from_hub.as_str()).unwrap();
        set_hub(store, None).unwrap();
        exchange_with(
            store,
            repo,
            destination,
            Why::Pending {
                until: Instant::now() + Duration::from_secs(5),
                now,
            },
            false,
            |_, _, _| -> Result<fn(ServerOperation) -> Result<serde_json::Value>> {
                panic!("a cleared hub must not be contacted")
            },
        )
        .unwrap();
        tick(now + Duration::from_secs(480));
        assert_eq!(sent.get(), 3);
        assert!(store
            .list_memory(repo, &owner, false, true, &CurrentPlan::default())
            .unwrap()
            .notes
            .entries
            .iter()
            .any(|entry| entry.id == from_hub));
    }

    #[tokio::test]
    async fn launch_joins_an_existing_hub_check_and_leaves_its_publication_running() {
        let (fixture, repository) = HubFixture::hub_only();
        let fixture = Arc::new(fixture);
        let store = &fixture.clone_store;
        let repo = &fixture.clone_repo;
        let hub = &fixture.hub_store;
        let hub_repo = hub.repository_path(&repository).unwrap().unwrap();
        let share = destinations(repo, Some(store));
        let destination = share.hub.as_ref().unwrap().as_ref().unwrap();
        let until = || Instant::now() + Duration::from_secs(5);
        exchange_in_memory(hub, store, repo, Why::Read(until()), destination).unwrap();

        let note = |store: &SqliteStore, repo: &str, body: &str| {
            store
                .add_memory(
                    repo,
                    &MemoryOwner::Repository,
                    MemoryText {
                        title: None,
                        body: body.into(),
                    },
                    "test",
                )
                .unwrap()
                .id
        };
        let shared = note(hub, &hub_repo, "Read while a Session opens");
        let local = note(store, repo, "Publish after the Session opens");

        let (receiving, receive_entered) = tokio::sync::oneshot::channel();
        let (publishing, publish_entered) = tokio::sync::oneshot::channel();
        let (release_receive, receive) = std::sync::mpsc::channel();
        let (release_publish, publish) = std::sync::mpsc::channel();
        let turn = tokio::task::spawn_blocking({
            let fixture = fixture.clone();
            move || {
                let repo = &fixture.clone_repo;
                let store = &fixture.clone_store;
                let share = destinations(repo, Some(store));
                let destination = share.hub.as_ref().unwrap().as_ref().unwrap();
                let mut receiving = Some(receiving);
                let mut publishing = Some(publishing);
                exchange_with(
                    store,
                    repo,
                    destination,
                    Why::Poll {
                        until: until(),
                        session: None,
                    },
                    false,
                    |_, _, _| {
                        Ok(|operation| match operation {
                            ServerOperation::PlanChanges { repository, since } => {
                                receiving.take().unwrap().send(()).unwrap();
                                receive.recv_timeout(Duration::from_secs(5)).unwrap();
                                Ok(serde_json::to_value(changes_here(
                                    &fixture.hub_store,
                                    &repository,
                                    since,
                                )?)?)
                            }
                            ServerOperation::PlanApply {
                                repository,
                                records,
                            } => {
                                publishing.take().unwrap().send(()).unwrap();
                                publish.recv_timeout(Duration::from_secs(5)).unwrap();
                                Ok(serde_json::to_value(apply_here(
                                    &fixture.hub_store,
                                    &repository,
                                    &records,
                                )?)?)
                            }
                            other => panic!("unexpected hub op: {other:?}"),
                        })
                    },
                )
            }
        });
        receive_entered.await.unwrap();

        let launch = |check: &IncomingCheck, deadline| {
            let fixture = fixture.clone();
            let check = check.clone();
            tokio::task::spawn_blocking(move || {
                let store = &fixture.clone_store;
                let repo = &fixture.clone_repo;
                let share = destinations(repo, Some(store));
                let destination = share.hub.as_ref().unwrap().as_ref().unwrap();
                exchange_with(
                    store,
                    repo,
                    destination,
                    Why::Poll {
                        until: deadline,
                        session: Some(check),
                    },
                    false,
                    |_, _, _| -> Result<fn(ServerOperation) -> Result<serde_json::Value>> {
                        panic!("a launch must reuse the running hub exchange");
                    },
                )
            })
        };
        let short = IncomingCheck::new(unix_millis(SystemTime::now()));
        assert!(launch(&short, Instant::now() + Duration::from_millis(200))
            .await
            .unwrap()
            .is_err());
        assert!(short.pending());
        assert!(store
            .show_memory(repo, shared.as_str(), &share.current())
            .unwrap()
            .notes
            .is_none());

        let check = IncomingCheck::new(unix_millis(SystemTime::now()));
        let incoming = launch(&check, until());
        tokio::time::timeout(Duration::from_secs(3), async {
            while !check.pending() {
                assert!(!incoming.is_finished(), "launch skipped the unsettled hub");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        release_receive.send(()).unwrap();
        publish_entered.await.unwrap();
        check.wait(async { incoming.await? }).await.unwrap();
        assert_eq!(
            store
                .show_memory(repo, shared.as_str(), &share.current())
                .unwrap()
                .notes
                .unwrap()
                .body,
            "Read while a Session opens"
        );
        assert!(hub
            .show_memory(&hub_repo, local.as_str(), &CurrentPlan::default())
            .unwrap()
            .notes
            .is_none());
        release_publish.send(()).unwrap();
        turn.await.unwrap().unwrap();
        assert!(hub
            .show_memory(&hub_repo, local.as_str(), &CurrentPlan::default())
            .unwrap()
            .notes
            .is_some());
    }

    #[tokio::test]
    async fn git_and_hub_fresh_clone_reads_git_once_and_skips_hub_on_second_read() {
        let fixture = HubFixture::git_and_hub();
        let git_calls = Arc::new(AtomicUsize::new(0));
        let hub_calls = Arc::new(AtomicUsize::new(0));
        let run = |now: i64| {
            let fixture = &fixture;
            let git_calls = Arc::clone(&git_calls);
            let hub_calls = Arc::clone(&hub_calls);
            let until = Instant::now() + Duration::from_secs(60);
            async move {
                first_read_with(
                    &fixture.clone_store,
                    &fixture.clone_repo,
                    until,
                    now,
                    |store, repo, until, destination| {
                        git_calls.fetch_add(1, Ordering::SeqCst);
                        let res = super::super::plan_git::exchange_to(
                            store,
                            repo,
                            &destination,
                            Some(until),
                        );
                        async move { res }
                    },
                    |store, repo, until, destination| {
                        hub_calls.fetch_add(1, Ordering::SeqCst);
                        let res = exchange_failing(
                            store,
                            repo,
                            until,
                            "hub does not know this repository id",
                            &destination,
                        );
                        async move { res }
                    },
                )
                .await
            }
        };

        // Read #1: no repository id yet, so only Git runs, minting a local id and marking Git read.
        assert!(run(1_000).await.unwrap());
        assert_eq!(git_calls.load(Ordering::SeqCst), 1);
        assert_eq!(hub_calls.load(Ordering::SeqCst), 0);
        assert!(fixture
            .clone_store
            .repository_id(&fixture.clone_repo)
            .unwrap()
            .is_some());
        assert!(fixture.carrier(Carrier::Git).unwrap().has_read());

        // Read #2: Git already marked the clone read, so neither carrier runs and no hub error is recorded.
        assert!(!run(1_001).await.unwrap());
        assert_eq!(git_calls.load(Ordering::SeqCst), 1);
        assert_eq!(hub_calls.load(Ordering::SeqCst), 0);
        assert!(fixture.carrier(Carrier::Hub).is_none());
    }

    #[tokio::test]
    async fn bound_clone_with_unreachable_hub_marks_via_git_and_skips_second_read() {
        let fixture = HubFixture::git_and_hub();
        crate::repository::location::ensure_repository(&fixture.clone_store, &fixture.clone_repo)
            .unwrap();
        let git_calls = Arc::new(AtomicUsize::new(0));
        let hub_calls = Arc::new(AtomicUsize::new(0));
        let run = |now: i64| {
            let fixture = &fixture;
            let git_calls = Arc::clone(&git_calls);
            let hub_calls = Arc::clone(&hub_calls);
            let until = Instant::now() + Duration::from_secs(60);
            async move {
                first_read_with(
                    &fixture.clone_store,
                    &fixture.clone_repo,
                    until,
                    now,
                    |store, repo, until, destination| {
                        git_calls.fetch_add(1, Ordering::SeqCst);
                        let res = super::super::plan_git::exchange_to(
                            store,
                            repo,
                            &destination,
                            Some(until),
                        );
                        async move { res }
                    },
                    |store, repo, until, destination| {
                        hub_calls.fetch_add(1, Ordering::SeqCst);
                        let res =
                            exchange_failing(store, repo, until, "hub unreachable", &destination);
                        async move { res }
                    },
                )
                .await
            }
        };

        // Read #1: both carriers run; Git succeeds and marks the clone read while the hub fails.
        assert!(run(1_000).await.unwrap());
        assert_eq!(git_calls.load(Ordering::SeqCst), 1);
        assert_eq!(hub_calls.load(Ordering::SeqCst), 1);
        assert!(fixture.carrier(Carrier::Git).unwrap().has_read());
        let hub = fixture.carrier(Carrier::Hub).unwrap();
        assert_eq!(hub.inbound_error.as_deref(), Some("hub unreachable"));
        assert!(hub.inbound_checked_at.is_some());
        assert!(hub.publication_error.is_none());
        assert_eq!(
            fixture
                .clone_store
                .last_scope_attempt(&format!("plan-first-read:{}", fixture.clone_repo))
                .unwrap(),
            None
        );

        // Read #2 (immediately and after the 60 s window): neither carrier runs again.
        assert!(!run(1_001).await.unwrap());
        assert!(!run(1_061).await.unwrap());
        assert_eq!(git_calls.load(Ordering::SeqCst), 1);
        assert_eq!(hub_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_offline_hub_does_not_hold_back_a_git_remote_that_came_back() {
        let fixture = HubFixture::git_and_hub();
        crate::repository::location::ensure_repository(&fixture.clone_store, &fixture.clone_repo)
            .unwrap();
        let git_online = Arc::new(AtomicBool::new(false));
        let git_calls = Arc::new(AtomicUsize::new(0));
        let run = |now: i64| {
            let fixture = &fixture;
            let git_online = Arc::clone(&git_online);
            let git_calls = Arc::clone(&git_calls);
            let until = Instant::now() + Duration::from_secs(60);
            async move {
                first_read_with(
                    &fixture.clone_store,
                    &fixture.clone_repo,
                    until,
                    now,
                    |store, repo, until, destination| {
                        git_calls.fetch_add(1, Ordering::SeqCst);
                        let res = if git_online.load(Ordering::SeqCst) {
                            super::super::plan_git::exchange_to(
                                store,
                                repo,
                                &destination,
                                Some(until),
                            )
                        } else {
                            Err(anyhow::anyhow!("network is down"))
                        };
                        async move { res }
                    },
                    |store, repo, until, destination| {
                        let res =
                            exchange_failing(store, repo, until, "hub unreachable", &destination);
                        async move { res }
                    },
                )
                .await
            }
        };

        // Offline: both fail, the cooldown starts, and the hub keeps its error.
        assert!(run(1_000).await.is_err());
        assert!(fixture.carrier(Carrier::Hub).unwrap().error().is_some());

        // Git is back with no error of its own; 25 s later the hub's error does
        // not keep it waiting out the minute.
        git_online.store(true, Ordering::SeqCst);
        assert!(run(1_025).await.unwrap());
        assert_eq!(git_calls.load(Ordering::SeqCst), 2);
        assert!(fixture.carrier(Carrier::Git).unwrap().has_read());
    }
}
