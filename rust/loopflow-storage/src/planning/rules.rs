//! What a pass does with one unconfirmed action, one function per kind, and the
//! single lost-reply rule every kind shares. Pure: the drain supplies what the
//! provider holds; nothing here performs I/O.

use serde_json::Value;

use crate::planning::StateHistory;
use crate::sqlite::tracker_actions::{ActionKind, ActionPhase, Resolution, TrackerAction};
use loopflow_model::id::WorkId;
use loopflow_model::plan::WorkValue;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObservedProject {
    Work(WorkId),
    Unlinked(String),
    Absent,
}

impl ObservedProject {
    fn id(&self) -> Option<&str> {
        match self {
            Self::Work(id) => Some(id.as_str()),
            Self::Unlinked(external) => Some(external),
            Self::Absent => None,
        }
    }
}

/// The provider's current copy of an action's owner, in store words.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Observed {
    pub remote_id: Option<String>,
    pub revision: Option<String>,
    /// None when membership was not observed.
    pub project: Option<ObservedProject>,
    /// Other field values, including disposition.
    pub values: Vec<WorkValue>,
    /// The owner's complete child order, when the provider answered with all of it.
    pub order: Option<Vec<String>>,
    /// Caller-supplied comment IDs observed on this Task.
    pub comments: Vec<String>,
    pub deleted: bool,
    /// Whether the state moved since a state action's base, when the provider
    /// keeps that history. `None`: compare values only.
    pub state_history: Option<StateHistory>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Send,
    /// Wait without a request; the owner's later actions wait too.
    Hold,
    Resolve(Resolution),
}

/// What to do with a sent action before anything else on its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LostReply {
    /// The send carries our id, so repeating it cannot duplicate.
    Resend,
    Look,
    /// Looked recently; the owner waits for the next window.
    Wait,
}

/// A sent action is looked for at most once per `window` seconds; its
/// first look happens on the next pass. Idempotent sends repeat instead, at
/// most once per `window` after the last send, so one that keeps failing
/// does not go out again from every pass.
pub fn lost_reply(action: &TrackerAction, idempotent: bool, now: i64, window: i64) -> LostReply {
    if idempotent {
        return match action.sent_at {
            Some(at) if now - at < window => LostReply::Wait,
            _ => LostReply::Resend,
        };
    }
    match action.looked_at {
        Some(at) if now - at < window => LostReply::Wait,
        _ => LostReply::Look,
    }
}

/// Resolve `action` against what the provider holds (`None`: no such object).
/// `parent_uncreated` is true while a Project this action names has no remote id.
pub fn decide(
    action: &TrackerAction,
    observed: Option<&Observed>,
    parent_uncreated: bool,
) -> Decision {
    match action.kind {
        ActionKind::Create => create(observed, parent_uncreated),
        ActionKind::Field => match field(action, observed) {
            Decision::Send if parent_uncreated => Decision::Hold,
            decision => decision,
        },
        ActionKind::State => field(action, observed),
        ActionKind::Order => order(action, observed),
        ActionKind::Comment => comment(action, observed),
        ActionKind::Delete => delete(action, observed),
        ActionKind::Link => link(observed),
    }
}

fn confirmed(observed: &Observed) -> Decision {
    Decision::Resolve(Resolution::Confirmed {
        revision: observed.revision.clone(),
        remote_id: observed.remote_id.clone(),
    })
}

fn create(observed: Option<&Observed>, parent_uncreated: bool) -> Decision {
    match observed {
        Some(observed) => confirmed(observed),
        None if parent_uncreated => Decision::Hold,
        None => Decision::Send,
    }
}

fn work_value(value: &Value) -> Option<WorkValue> {
    serde_json::from_value(value.clone()).ok()
}

// State compares the state and completion, never the completion time a
// provider stamps itself.
fn same(a: &WorkValue, b: &WorkValue) -> bool {
    match (a, b) {
        (WorkValue::Disposition(a), WorkValue::Disposition(b)) => {
            a.planning_state == b.planning_state && a.planning_completed == b.planning_completed
        }
        _ => a == b,
    }
}

/// Unsent values go out even over a provider edit: the change sent last wins.
/// A sent value whose reply was lost is confirmed when it is there, sent
/// again when the provider still holds the baseline, and otherwise loses to
/// the provider's current value.
fn field(action: &TrackerAction, observed: Option<&Observed>) -> Decision {
    let Some(value) = work_value(&action.value) else {
        return Decision::Resolve(Resolution::Retire {
            reason: "unreadable saved value".into(),
        });
    };
    if action.phase == ActionPhase::Queued {
        return Decision::Send;
    }
    let Some(observed) = observed else {
        return Decision::Send;
    };
    let base = action.base.as_ref().and_then(|base| base.get("value"));
    let at_base = if let WorkValue::TaskProject(desired) = &value {
        let Some(remote) = &observed.project else {
            return Decision::Send;
        };
        let landed = match remote {
            ObservedProject::Work(id) => desired.as_ref() == Some(id),
            ObservedProject::Absent => desired.is_none(),
            ObservedProject::Unlinked(_) => false,
        };
        // An upgrade may have translated the destination of an outstanding move.
        let original_landed = action.phase == ActionPhase::Sent
            && action
                .sent_project()
                .is_some_and(|id| remote.id() == Some(id));
        if landed || original_landed {
            return confirmed(observed);
        }
        // Baselines can name unlinked tracker projects. Only explicit null means absent.
        base.filter(|base| base["field"] == value.field())
            .and_then(|base| base.get("value"))
            .is_some_and(|id| match remote.id() {
                Some(remote) => id == remote,
                None => id.is_null(),
            })
    } else {
        let Some(remote) = observed.values.iter().find(|v| v.field() == value.field()) else {
            return Decision::Send;
        };
        if same(remote, &value) {
            return confirmed(observed);
        }
        base.and_then(work_value)
            .is_some_and(|base| same(&base, remote))
    };
    if !at_base {
        return keep_tracker_value();
    }
    // State can leave the baseline and return to it after a lost reply.
    // Only the provider's history distinguishes that from a send that never landed.
    match (action.kind, observed.state_history) {
        (ActionKind::State, Some(StateHistory::Unknown)) => Decision::Hold,
        (ActionKind::State, Some(StateHistory::Changed)) => keep_tracker_value(),
        _ => Decision::Send,
    }
}

fn keep_tracker_value() -> Decision {
    Decision::Resolve(Resolution::Retire {
        reason: "the tracker kept a different value".into(),
    })
}

/// Only a complete list says where Tasks are; without one nothing is sent.
fn order(action: &TrackerAction, observed: Option<&Observed>) -> Decision {
    let Some(observed) = observed else {
        return Decision::Hold;
    };
    let Some(order) = &observed.order else {
        return Decision::Hold;
    };
    let desired: Vec<String> = serde_json::from_value(action.value.clone()).unwrap_or_default();
    if desired.iter().all(|id| order.contains(id)) && same_order(&desired, order) {
        return confirmed(observed);
    }
    if action.phase == ActionPhase::Queued {
        return Decision::Send;
    }
    let base: Option<Vec<String>> = action
        .base
        .as_ref()
        .and_then(|base| serde_json::from_value(base["value"].clone()).ok());
    match base {
        Some(base) if !same_order(&base, order) => keep_tracker_value(),
        _ => Decision::Send,
    }
}

/// Relative order among shared members. A new member does not conflict with
/// a saved move; a missing one is incomplete evidence, not a move.
pub fn same_order(left: &[String], right: &[String]) -> bool {
    left.iter()
        .filter(|id| right.contains(id))
        .eq(right.iter().filter(|id| left.contains(id)))
}

fn comment(action: &TrackerAction, observed: Option<&Observed>) -> Decision {
    match (&action.subject, observed) {
        (Some(id), Some(observed)) if observed.comments.contains(id) => confirmed(observed),
        _ => Decision::Send,
    }
}

/// Removal is confirmed by a trashed or missing object. An object active at a
/// revision newer than the one the deletion saw was restored by someone else,
/// and that wins.
fn delete(action: &TrackerAction, observed: Option<&Observed>) -> Decision {
    let Some(observed) = observed else {
        return Decision::Resolve(Resolution::Confirmed {
            revision: None,
            remote_id: None,
        });
    };
    if observed.deleted {
        return confirmed(observed);
    }
    let nanos = |revision: Option<&str>| crate::planning::revision_nanos(revision).ok().flatten();
    let base = action
        .base
        .as_ref()
        .and_then(|base| base["revision"].as_str());
    let newer = match (nanos(base), nanos(observed.revision.as_deref())) {
        (Some(base), Some(seen)) => seen > base,
        _ => false,
    };
    if newer && action.phase == ActionPhase::Sent {
        Decision::Resolve(Resolution::Retire {
            reason: "restored in the tracker after this deletion".into(),
        })
    } else {
        Decision::Send
    }
}

fn link(observed: Option<&Observed>) -> Decision {
    observed.map_or(Decision::Send, confirmed)
}

#[cfg(test)]
mod tests {
    use super::{decide, lost_reply, Decision, LostReply, Observed, ObservedProject};
    use crate::planning::StateHistory;
    use crate::planning_sync::TrackerKind;
    use crate::sqlite::tracker_actions::{
        ActionKind, ActionOwner, ActionPhase, Resolution, TrackerAction,
    };
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::{Disposition, WorkValue};
    use serde_json::json;

    fn action(kind: ActionKind, phase: ActionPhase, value: serde_json::Value) -> TrackerAction {
        TrackerAction {
            seq: 1,
            id: "action".into(),
            owner: ActionOwner::Task(WorkId::new()),
            subject: None,
            kind,
            value,
            base: None,
            phase,
            tracker: TrackerKind::Linear,
            remote_id: None,
            confirmed_revision: None,
            error: None,
            sent_at: None,
            looked_at: None,
            retired_at: None,
        }
    }

    fn title(value: &str) -> WorkValue {
        WorkValue::TaskTitle(Some(value.into()))
    }

    fn holding(values: Vec<WorkValue>, revision: &str) -> Observed {
        Observed {
            revision: Some(revision.into()),
            values,
            ..Observed::default()
        }
    }

    #[test]
    fn a_lost_reply_is_looked_for_once_per_window() {
        let mut sent = action(ActionKind::Field, ActionPhase::Sent, json!(null));
        assert_eq!(lost_reply(&sent, false, 1_000, 600), LostReply::Look);
        sent.looked_at = Some(900);
        assert_eq!(lost_reply(&sent, false, 1_000, 600), LostReply::Wait);
        assert_eq!(lost_reply(&sent, false, 1_500, 600), LostReply::Look);
    }

    #[test]
    fn an_idempotent_send_repeats_once_per_window() {
        let mut sent = action(ActionKind::Link, ActionPhase::Sent, json!(null));
        assert_eq!(lost_reply(&sent, true, 1_000, 600), LostReply::Resend);
        sent.sent_at = Some(900);
        assert_eq!(lost_reply(&sent, true, 1_000, 600), LostReply::Wait);
        assert_eq!(lost_reply(&sent, true, 1_500, 600), LostReply::Resend);
        // `lf work link sync` sends now.
        assert_eq!(lost_reply(&sent, true, 1_000, 0), LostReply::Resend);
    }

    #[test]
    fn a_lost_field_reply_resolves_on_what_the_provider_holds() {
        let mut sent = action(
            ActionKind::Field,
            ActionPhase::Sent,
            serde_json::to_value(title("Mine")).unwrap(),
        );
        sent.base = Some(json!({"revision":"2026-11-01T00:00:00Z","value":title("Before")}));
        assert!(matches!(
            decide(&sent, Some(&holding(vec![title("Mine")], "r2")), false),
            Decision::Resolve(Resolution::Confirmed { .. })
        ));
        assert_eq!(
            decide(&sent, Some(&holding(vec![title("Before")], "r1")), false),
            Decision::Send,
            "the provider never saw it"
        );
        assert_eq!(
            decide(&sent, Some(&holding(vec![title("Theirs")], "r3")), false),
            Decision::Resolve(Resolution::Retire {
                reason: "the tracker kept a different value".into()
            }),
            "a coworker's newer value wins and the action keeps ours"
        );
        sent.base = None;
        assert!(matches!(
            decide(&sent, Some(&holding(vec![title("Theirs")], "r3")), false),
            Decision::Resolve(Resolution::Retire { .. })
        ));
        sent.phase = ActionPhase::Queued;
        assert_eq!(
            decide(&sent, Some(&holding(vec![title("Theirs")], "r3")), false),
            Decision::Send,
            "an unsent save goes out over a provider edit"
        );
    }

    #[test]
    fn a_sent_move_compares_the_chapter_it_reached_before_upgrade() {
        use ObservedProject::*;
        let kept = WorkId::new();
        let mut sent = action(
            ActionKind::Field,
            ActionPhase::Sent,
            json!(WorkValue::TaskProject(Some(kept.clone()))),
        );
        let source = "abcdef12-3456-4789-abcd-123456789abc";
        sent.base =
            Some(json!({"value":{"field":"task_project","value":source}, "sent_project":"former"}));
        let observed = |project| Observed {
            project: Some(project),
            ..holding(vec![], "r2")
        };
        for destination in [Unlinked("former".into()), Work(kept.clone())] {
            assert!(matches!(
                decide(&sent, Some(&observed(destination)), false),
                Decision::Resolve(Resolution::Confirmed { .. })
            ));
        }
        for changed in [Absent, Unlinked(kept.to_string()), Work(WorkId::new())] {
            assert!(matches!(
                decide(&sent, Some(&observed(changed)), false),
                Decision::Resolve(Resolution::Retire { .. })
            ));
        }
        let unchanged = observed(Unlinked(source.into()));
        assert_eq!(decide(&sent, Some(&unchanged), false), Decision::Send);
        assert_eq!(decide(&sent, Some(&unchanged), true), Decision::Hold);
    }

    #[test]
    fn an_absent_project_matches_only_an_explicitly_empty_baseline() {
        let mut sent = action(
            ActionKind::Field,
            ActionPhase::Sent,
            json!(WorkValue::TaskProject(Some(WorkId::new()))),
        );
        let empty = Observed {
            project: Some(ObservedProject::Absent),
            ..Default::default()
        };
        for base in [
            json!({"field":"task_project"}),
            json!({"field":"task_project","value":"1204429107704617"}),
        ] {
            sent.base = Some(json!({"value":base}));
            assert!(matches!(
                decide(&sent, Some(&empty), false),
                Decision::Resolve(Resolution::Retire { .. })
            ));
        }
        sent.base = Some(json!({"value":WorkValue::TaskProject(None)}));
        assert_eq!(decide(&sent, Some(&empty), false), Decision::Send);
    }

    #[test]
    fn a_sent_move_distinguishes_asana_membership_from_absent_and_unknown() {
        let mut sent = action(
            ActionKind::Field,
            ActionPhase::Sent,
            json!(WorkValue::TaskProject(None)),
        );
        let gid = "1204429107704617";
        sent.base = Some(json!({"value":{"field":"task_project","value":gid}}));
        let check = |project| {
            decide(
                &sent,
                Some(&Observed {
                    project,
                    ..Default::default()
                }),
                false,
            )
        };
        assert_eq!(check(None), Decision::Send);
        assert_eq!(
            check(Some(ObservedProject::Unlinked(gid.into()))),
            Decision::Send
        );
        assert!(matches!(
            check(Some(ObservedProject::Unlinked("1204429107704618".into()))),
            Decision::Resolve(Resolution::Retire { .. })
        ));
        assert!(matches!(
            check(Some(ObservedProject::Absent)),
            Decision::Resolve(Resolution::Confirmed { .. })
        ));
    }

    #[test]
    fn a_deletion_restored_later_in_the_tracker_retires() {
        let mut removal = action(ActionKind::Delete, ActionPhase::Sent, json!({"value":true}));
        removal.base = Some(json!({"revision":"2026-11-01T00:00:00Z","value":false}));
        let active = holding(vec![], "2026-11-02T00:00:00Z");
        assert!(matches!(
            decide(&removal, Some(&active), false),
            Decision::Resolve(Resolution::Retire { .. })
        ));
        let trashed = Observed {
            deleted: true,
            ..active.clone()
        };
        assert!(matches!(
            decide(&removal, Some(&trashed), false),
            Decision::Resolve(Resolution::Confirmed { .. })
        ));
        assert!(matches!(
            decide(&removal, None, false),
            Decision::Resolve(Resolution::Confirmed { .. })
        ));
        let unchanged = holding(vec![], "2026-11-01T00:00:00Z");
        assert_eq!(decide(&removal, Some(&unchanged), false), Decision::Send);
    }

    #[test]
    fn order_moves_only_on_complete_list_evidence() {
        let sent = action(ActionKind::Order, ActionPhase::Sent, json!(["a", "b"]));
        let partial = holding(vec![], "r1");
        assert_eq!(decide(&sent, Some(&partial), false), Decision::Hold);
        let done = Observed {
            order: Some(vec!["a".into(), "b".into()]),
            ..partial.clone()
        };
        assert!(matches!(
            decide(&sent, Some(&done), false),
            Decision::Resolve(Resolution::Confirmed { .. })
        ));
        let other = Observed {
            order: Some(vec!["b".into(), "a".into()]),
            ..partial
        };
        assert_eq!(decide(&sent, Some(&other), false), Decision::Send);
    }

    #[test]
    fn a_task_waits_for_its_projects_creation() {
        let create = action(ActionKind::Create, ActionPhase::Queued, json!([]));
        assert_eq!(decide(&create, None, true), Decision::Hold);
        assert_eq!(decide(&create, None, false), Decision::Send);
    }

    #[test]
    fn a_comment_resolves_only_on_its_id() {
        let mut note = action(
            ActionKind::Comment,
            ActionPhase::Sent,
            json!({"field":"comment_content","value":{"body":"first comment"}}),
        );
        note.subject = Some("comment-1".into());
        let by_text = Observed {
            comments: vec!["first comment".into()],
            ..Observed::default()
        };
        assert_eq!(decide(&note, Some(&by_text), false), Decision::Send);
        let by_id = Observed {
            comments: vec!["comment-1".into()],
            ..Observed::default()
        };
        assert!(matches!(
            decide(&note, Some(&by_id), false),
            Decision::Resolve(Resolution::Confirmed { .. })
        ));
        assert_eq!(
            decide(&note, Some(&Observed::default()), false),
            Decision::Send
        );
    }

    fn disposition(state: &str) -> WorkValue {
        WorkValue::Disposition(Disposition {
            planning_state: Some(state.into()),
            planning_completed: i64::from(state == "completed"),
            planning_completed_at: None,
        })
    }

    #[test]
    fn a_lost_state_reply_at_its_base_follows_the_provider_history() {
        let mut sent = action(
            ActionKind::State,
            ActionPhase::Sent,
            serde_json::to_value(disposition("completed")).unwrap(),
        );
        sent.base = Some(json!({"revision":"r1","value":disposition("unstarted")}));
        let at_base = |history| Observed {
            state_history: Some(history),
            ..holding(vec![disposition("unstarted")], "r2")
        };
        assert_eq!(
            decide(&sent, Some(&at_base(StateHistory::Unknown)), false),
            Decision::Hold
        );
        assert_eq!(
            decide(&sent, Some(&at_base(StateHistory::Unchanged)), false),
            Decision::Send
        );
        assert!(matches!(
            decide(&sent, Some(&at_base(StateHistory::Changed)), false),
            Decision::Resolve(Resolution::Retire { .. })
        ));
        assert_eq!(
            decide(
                &sent,
                Some(&holding(vec![disposition("unstarted")], "r2")),
                false
            ),
            Decision::Send,
            "a provider without history compares values"
        );
    }
}
