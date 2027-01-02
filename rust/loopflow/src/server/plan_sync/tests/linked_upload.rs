use super::{apply_here, changes_here, exchange, TestHub, BUDGET};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::ops::{tracker, tracker_events};
use loopflow_execution::store::opening;
use loopflow_execution::test_support::planning_tasks::with_planning_task;
use loopflow_model::durable::MachineId;
use loopflow_model::id::WorkId;
use loopflow_model::plan::{PlanApplyRequest, SyncScope};
use loopflow_storage::planning_sync::TrackerKind;
use loopflow_storage::sqlite::tracker_actions::{
    ActionKind, ActionOwner, ActionPhase, TrackerAction,
};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::TaskUpdate;
use std::{fs, path::Path};

struct Pair<'a> {
    hub: &'a SqliteStore,
    machine: MachineId,
    spoke: SqliteStore,
    repo: String,
    scope: SyncScope,
    task: &'a WorkId,
}

impl<'a> Pair<'a> {
    fn new(hub: &'a SqliteStore, checkout: &Path, task: &'a WorkId) -> Self {
        let dir = checkout.parent().unwrap().join("spoke");
        let repo = dir.to_str().unwrap().to_owned();
        let spoke = opening::open_ephemeral(&dir.join("loopflow.db")).unwrap();
        let id = hub
            .repository_id(checkout.to_str().unwrap())
            .unwrap()
            .unwrap();
        let registration = spoke.repository_registration(&repo).unwrap();
        assert!(spoke
            .register_repository(&repo, &registration, &id, true, None)
            .unwrap());
        let machine = hub.saved_local_machine().unwrap().id;
        assert_ne!(spoke.saved_local_machine().unwrap().id, machine);
        let pair = Self {
            hub,
            machine,
            spoke,
            repo,
            scope: SyncScope::repository(id),
            task,
        };
        pair.sync().unwrap();
        pair.assert_titles("Deliver locally");
        pair.rename(&pair.spoke, "A");
        pair
    }

    fn sync(&self) -> anyhow::Result<()> {
        exchange(
            &self.spoke,
            &self.repo,
            &self.machine,
            &mut TestHub::new(self.hub, changes_here),
        )
    }

    fn rename(&self, store: &SqliteStore, title: &str) {
        let current = store.task(self.task).unwrap().unwrap();
        store
            .edit_task(
                self.task,
                current.revision,
                &TaskUpdate {
                    title: Some(title.into()),
                    ..Default::default()
                },
            )
            .unwrap();
    }

    fn page(&self) -> PlanApplyRequest {
        self.spoke
            .stage_plan_upload(&self.repo, &self.scope, self.machine.as_str(), None, BUDGET)
            .unwrap()
            .unwrap()
            .0
    }

    fn history(&self) -> Vec<TrackerAction> {
        self.hub
            .tracker_actions_for(&ActionOwner::Task(self.task.clone()))
            .unwrap()
    }

    fn assert_titles(&self, title: &str) {
        for store in [self.hub, &self.spoke] {
            assert_eq!(store.task(self.task).unwrap().unwrap().title, title);
        }
    }

    fn receipt(&self) -> Option<i64> {
        let conn = rusqlite::Connection::open(self.hub.path().unwrap()).unwrap();
        conn.query_row(
            "SELECT max(seq) FROM plan_received WHERE repository_id=?1 AND sender_machine=?2",
            [
                self.scope.channel_id(),
                self.spoke.saved_local_machine().unwrap().id.as_str(),
            ],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn assert_settled(&self, title: &str) {
        self.assert_titles(title);
        let carrier = self.spoke.plan_carrier(&self.repo).unwrap().unwrap();
        assert_eq!(carrier.error, None);
        assert_eq!(carrier.failing_since, None);
        assert_eq!(
            self.spoke
                .plan_unsent(&self.repo, self.machine.as_str(), 0)
                .unwrap()
                .count,
            0
        );
    }

    fn assert_refused(&self, checkout: &Path, operation: &str) -> PlanApplyRequest {
        let page = self.page();
        let history = self.history();
        let receipt = self.receipt();
        let err = self.sync().unwrap_err();
        let response = err.downcast_ref::<Error>().unwrap();
        assert_eq!(response.code, ErrorCode::Unavailable);
        assert!(response.data.is_none());
        let carrier = self.spoke.plan_carrier(&self.repo).unwrap().unwrap();
        assert!(carrier.failing_since.is_some());
        assert!(carrier.not_taken.is_none());
        let message = carrier.error.unwrap();
        assert_eq!(message, format!("{err:#}"));
        let repository = self.scope.repository_id().unwrap();
        assert!(
            message.contains(&format!("{operation} for repository {repository}")),
            "{message}"
        );
        assert!(!message.contains("synthetic-private"));
        assert!(!message.contains(checkout.to_str().unwrap()));
        let unsent = self
            .spoke
            .plan_unsent(&self.repo, self.machine.as_str(), 1)
            .unwrap();
        assert_eq!(unsent.count, 1);
        assert_eq!(unsent.first[0].1, self.task.as_str());
        assert_eq!(self.spoke.task(self.task).unwrap().unwrap().title, "A");
        assert_eq!(
            self.hub.task(self.task).unwrap().unwrap().title,
            "Deliver locally"
        );
        assert_eq!(self.history(), history);
        assert_eq!(self.receipt(), receipt);
        assert_eq!(
            serde_json::to_vec(&page).unwrap(),
            serde_json::to_vec(&self.page()).unwrap()
        );
        page
    }
}

enum Failure {
    TrackedYaml,
    TrackedDirectory,
    Private,
    Global,
    PrivateOverAsana,
}

fn recovery(failure: Failure) {
    with_planning_task(|runtime, fixture, repo, task, state| {
        let tracked = repo.join(".lf/config.yaml");
        let path = match failure {
            Failure::TrackedYaml | Failure::TrackedDirectory => tracked.clone(),
            Failure::Private | Failure::PrivateOverAsana => repo.join(".lf/config.local.yaml"),
            Failure::Global => fixture.directory.path().join("config.yaml"),
        };
        if path != tracked {
            fs::rename(&tracked, &path).unwrap();
        }
        if matches!(failure, Failure::PrivateOverAsana) {
            fs::write(&tracked, "planning: {provider: asana, team: design}").unwrap();
        }
        assert_eq!(
            tracker::configured_tracker(repo, fixture.directory.path()).unwrap(),
            Some(TrackerKind::Linear)
        );
        let pair = Pair::new(&fixture.store.sqlite, repo, &task.id);
        let original = fs::read(&path).unwrap();
        if matches!(failure, Failure::TrackedDirectory) {
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
        } else {
            fs::write(&path, "planning: [synthetic-private\n").unwrap();
        }
        let page = pair.assert_refused(repo, "read tracker settings");
        if path.is_dir() {
            fs::remove_dir(&path).unwrap();
        }
        fs::write(&path, &original).unwrap();
        // Commit at the Hub but drop the response before acknowledging locally.
        assert!(apply_here(pair.hub, &page).unwrap().not_taken.is_empty());
        assert_eq!(pair.receipt(), Some(page.sender_seq));
        let queued = pair.history();
        assert_eq!(queued.len(), 1, "{queued:?}");
        assert_eq!(queued[0].tracker, TrackerKind::Linear);
        assert_eq!(queued[0].kind, ActionKind::Field);
        assert_eq!(queued[0].phase, ActionPhase::Queued);
        assert_eq!(queued[0].value["value"], "A");
        pair.sync().unwrap();
        pair.assert_settled("A");
        assert_eq!(pair.history(), queued);
        assert_eq!(state.blocking_lock().field_writes, 0);

        let drain = || {
            runtime.block_on(tracker_events::sync_repository(
                &fixture.store,
                repo.to_str().unwrap(),
            ))
        };
        let lost_provider_reply = !matches!(failure, Failure::TrackedYaml);
        state.blocking_lock().field_reply_lost = lost_provider_reply;
        drain();
        if lost_provider_reply {
            assert_eq!(pair.history()[0].phase, ActionPhase::Sent);
            assert_eq!(state.blocking_lock().field_writes, 1);
            // The link suffices for the write. Readback checks the Team
            // binding from the repository file, even for a personal selection.
            if path != tracked {
                fs::write(&tracked, original).unwrap();
            }
            state.blocking_lock().field_reads_blocked = false;
            drain();
        }
        pair.sync().unwrap();
        drain();
        pair.assert_settled("A");
        let history = pair.history();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, queued[0].id);
        assert_eq!(history[0].phase, ActionPhase::Confirmed, "{history:?}");
        let provider = state.blocking_lock();
        assert_eq!(provider.field_writes, 1);
        assert_eq!(provider.issues[0]["title"], "A");
    });
}

#[test]
fn malformed_yaml_then_lost_hub_reply() {
    recovery(Failure::TrackedYaml);
}

#[test]
fn unreadable_file_then_lost_hub_and_tracker_replies() {
    recovery(Failure::TrackedDirectory);
}

#[test]
fn malformed_private_tracker_then_lost_replies() {
    recovery(Failure::Private);
}

#[test]
fn malformed_global_tracker_then_lost_replies() {
    recovery(Failure::Global);
}

#[test]
fn malformed_private_tracker_cannot_fall_back_to_asana() {
    recovery(Failure::PrivateOverAsana);
}

#[test]
fn replay_preserves_a_newer_hub_title() {
    with_planning_task(|_, fixture, repo, task, _| {
        let pair = Pair::new(&fixture.store.sqlite, repo, &task.id);
        assert!(apply_here(pair.hub, &pair.page())
            .unwrap()
            .not_taken
            .is_empty());
        pair.rename(pair.hub, "B");
        let history = pair.history();
        assert_eq!(history.last().unwrap().value["value"], "B");
        for _ in 0..2 {
            pair.sync().unwrap();
            pair.assert_settled("B");
            assert_eq!(pair.history(), history);
        }
    });
}

#[test]
fn replay_leaves_a_newer_spoke_title_for_its_own_page() {
    with_planning_task(|_, fixture, repo, task, _| {
        let pair = Pair::new(&fixture.store.sqlite, repo, &task.id);
        let page = pair.page();
        apply_here(pair.hub, &page).unwrap();
        pair.rename(&pair.spoke, "B");
        let history = pair.history();
        pair.sync().unwrap();
        assert_eq!(pair.history(), history);
        let next = pair.page();
        assert!(next.sender_seq > page.sender_seq);
        pair.sync().unwrap();
        assert_eq!(pair.receipt(), Some(next.sender_seq));
        let history = pair.history();
        assert_eq!(history.last().unwrap().value["value"], "B");
        pair.sync().unwrap();
        pair.assert_settled("B");
        assert_eq!(pair.history(), history);
    });
}

#[test]
fn no_tracker_still_accepts_titles() {
    with_planning_task(|_, fixture, repo, task, _| {
        let pair = Pair::new(&fixture.store.sqlite, repo, &task.id);
        let path = repo.join(".lf/config.yaml");
        fs::remove_file(&path).unwrap();
        pair.sync().unwrap();
        pair.assert_settled("A");
        for (title, settings) in [
            ("B", "graph: code"),
            ("C", "tracker: {git: {}}"),
            ("D", "planning: null"),
        ] {
            fs::write(&path, settings).unwrap();
            pair.rename(&pair.spoke, title);
            pair.sync().unwrap();
            pair.assert_settled(title);
        }
        assert!(pair.history().is_empty());
    });
}

#[test]
fn authority_read_failure_differs_from_another_machine_carrying_the_tracker() {
    with_planning_task(|_, fixture, repo, task, _| {
        let pair = Pair::new(&fixture.store.sqlite, repo, &task.id);
        let conn = rusqlite::Connection::open(&fixture.database).unwrap();
        conn.execute_batch("ALTER TABLE plan_carriers RENAME TO unavailable_carriers")
            .unwrap();
        pair.assert_refused(repo, "determine which Machine handles the tracker");
        conn.execute_batch("ALTER TABLE unavailable_carriers RENAME TO plan_carriers")
            .unwrap();
        pair.hub
            .select_carrier(repo.to_str().unwrap(), &pair.scope, "other-hub")
            .unwrap();
        pair.sync().unwrap();
        pair.assert_settled("A");
        assert!(pair.history().is_empty());
    });
}

#[test]
fn invalid_selection_is_not_an_absent_tracker() {
    with_planning_task(|_, fixture, repo, task, _| {
        let pair = Pair::new(&fixture.store.sqlite, repo, &task.id);
        fs::write(
            repo.join(".lf/config.yaml"),
            "repo: {tracker: {synthetic-private: {}}}",
        )
        .unwrap();
        pair.assert_refused(repo, "read tracker settings");
    });
}

#[test]
fn only_the_effective_tracker_must_be_valid() {
    with_planning_task(|_, fixture, repo, task, _| {
        let pair = Pair::new(&fixture.store.sqlite, repo, &task.id);
        let global = fixture.directory.path().join("config.yaml");
        let tracked = repo.join(".lf/config.yaml");
        let bad = "planning: {provider: synthetic-private}";
        fs::write(&global, "tracker: {asana: {team: design}}").unwrap();
        fs::write(&tracked, bad).unwrap();
        pair.assert_refused(repo, "read tracker settings");
        fs::write(&tracked, "tracker: {asana: {team: design}}").unwrap();
        for shadowed in [bad, "repo:\n  tracker: [synthetic-private"] {
            fs::write(&global, shadowed).unwrap();
            assert_eq!(
                tracker::configured_tracker(repo, fixture.directory.path()).unwrap(),
                Some(TrackerKind::Asana)
            );
        }
        fs::write(&tracked, bad).unwrap();
        fs::write(
            repo.join(".lf/config.local.yaml"),
            "repo: {tracker: {linear: {team: team-1}}}\ngraph: []\nskills:\n  tracker: [broken",
        )
        .unwrap();
        pair.sync().unwrap();
        pair.assert_settled("A");
        assert_eq!(pair.history()[0].tracker, TrackerKind::Linear);
    });
}

#[test]
fn clearing_a_saved_tracker_restores_the_checkout_selection() {
    with_planning_task(|_, fixture, repo, task, _| {
        let pair = Pair::new(&fixture.store.sqlite, repo, &task.id);
        let work = WorkId::parse(pair.scope.channel_id()).unwrap();
        pair.hub
            .edit_work_settings(&work, None, |settings| {
                settings.insert(
                    "planning".into(),
                    serde_json::json!({"provider":"asana", "team":"design"}),
                );
                Ok(())
            })
            .unwrap();
        assert_eq!(
            tracker::configured_tracker(repo, fixture.directory.path()).unwrap(),
            Some(TrackerKind::Asana)
        );
        pair.hub
            .edit_work_settings(&work, Some("planning"), |settings| {
                settings.remove("planning");
                Ok(())
            })
            .unwrap();
        pair.sync().unwrap();
        pair.assert_settled("A");
        assert_eq!(pair.history()[0].tracker, TrackerKind::Linear);
    });
}

#[test]
fn a_moved_claim_restores_the_missing_assignee_through_the_spokes_next_exchange() {
    with_planning_task(|runtime, fixture, repo, task, state| {
        let pair = Pair::new(&fixture.store.sqlite, repo, &task.id);
        let config = Path::new(&pair.repo).join(".lf");
        fs::create_dir_all(&config).unwrap();
        fs::copy(repo.join(".lf/config.yaml"), config.join("config.yaml")).unwrap();
        pair.hub.record_local_person("linear:lee", None).unwrap();
        let mut facts = loopflow_storage::test_fixture::ownership(
            pair.hub,
            pair.hub.task_scope(pair.task).unwrap(),
        );
        facts.planning_connected = true;
        let target = pair.spoke.saved_local_machine().unwrap().id;
        pair.hub
            .move_claim_prepared(pair.task, &target, &facts)
            .unwrap()
            .unwrap();

        pair.sync().unwrap();
        assert!(pair.spoke.task_claimed_here(pair.task).unwrap());
        let assignee = loopflow_model::plan::PlanField::Assignee(Some("lee".into()));
        assert!(pair
            .page()
            .records
            .iter()
            .any(|record| record.fields.contains(&assignee)));
        pair.sync().unwrap();
        runtime.block_on(tracker_events::sync_repository(
            &fixture.store,
            repo.to_str().unwrap(),
        ));
        assert_eq!(state.blocking_lock().issues[0]["assignee"]["id"], "lee");
    });
}
