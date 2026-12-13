//! One row per operation `kind`: how the server admits and dispatches it.
//! The wire enums decode requests; this table is the only place that says what
//! a kind does, who may send it and how a client retries it.

use serde::{Serialize, Serializer};

/// What running an operation does to the Machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Effect {
    Read,
    Write,
    /// A wrapper: effect, callers, replay and settings are the wrapped
    /// operation's.
    Inner,
}

/// Which connections the server admits an operation from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Callers(u8);

impl Callers {
    /// Any authenticated carrier. A page's grant narrows Loopback further.
    pub(crate) const CLIENT: Self = Self(1);
    /// A client on the same-user local socket.
    pub(crate) const LOCAL: Self = Self(2);
    /// Another Machine's `lf`, over the Machine connection and acting for no
    /// sender.
    pub(crate) const PEER: Self = Self(4);
    pub(crate) const LOCAL_OR_PEER: Self = Self(2 | 4);

    pub(crate) fn includes(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl Serialize for Callers {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(
            [
                (Self::CLIENT, "client"),
                (Self::LOCAL, "local"),
                (Self::PEER, "peer"),
            ]
            .into_iter()
            .filter_map(|(caller, name)| self.includes(caller).then_some(name)),
        )
    }
}

/// Who the operation is documented for. Visibility only, never admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Audience {
    Public,
    Internal,
}

/// How a client retries after losing the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Replay {
    /// Resend under the same `idempotency_key`; the server answers the first outcome.
    IdempotencyKey,
    /// Resend the same body, which carries its own identity or precondition.
    Body,
    /// The operation cannot be repeated.
    Never,
}

/// Where another Machine's request runs when it names no sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Settings {
    /// The request must carry its sender.
    Sender,
    /// This Machine's settings and credentials.
    Resident,
    /// Admits a terminal or an upload, which needs no repository.
    Unplaced,
}

/// Whether a write must establish reachability before dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerPipe {
    Pooled,
    Fresh,
}

/// Which Machine runs a kind, from the `work_id` and `machine` the request
/// names. A request another Machine sent always runs where it arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Runs {
    /// The Machine that received it.
    Here,
    /// Every connected Machine, which only a local client may ask.
    AllMachines,
    /// The named `machine`, else here; a Workspace ID is on one Machine.
    OnMachine,
    /// The named `machine`, else wherever the Session's, Run's or Steer's
    /// Work runs.
    OnSession,
    /// Wherever the Work runs; a named `machine` pins that route. Without a
    /// Work, the named `machine`.
    OnWork,
    /// Wherever the Work runs, refused unless that is the named `machine`: a
    /// reply to what one owner showed never follows the Work to another.
    OnPinnedWork,
    /// The Machine that writes the Work's ownership.
    OnHub,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct OperationSpec {
    pub(crate) kind: &'static str,
    pub(crate) effect: Effect,
    pub(crate) subscribable: bool,
    pub(crate) callers: Callers,
    pub(crate) audience: Audience,
    pub(crate) replay: Replay,
    pub(crate) settings: Settings,
    pub(crate) runs: Runs,
    pub(crate) pipe: PeerPipe,
}

impl OperationSpec {
    const fn fresh_peer(mut self) -> Self {
        self.pipe = PeerPipe::Fresh;
        self
    }
    const fn resident(mut self) -> Self {
        self.settings = Settings::Resident;
        self
    }
    const fn unplaced(mut self) -> Self {
        self.settings = Settings::Unplaced;
        self
    }
    const fn only(mut self, callers: Callers) -> Self {
        self.callers = callers;
        self
    }
    const fn internal(mut self) -> Self {
        self.audience = Audience::Internal;
        self
    }
    const fn replay(mut self, replay: Replay) -> Self {
        self.replay = replay;
        self
    }
    const fn runs(mut self, runs: Runs) -> Self {
        self.runs = runs;
        self
    }
}

const fn row(kind: &'static str, effect: Effect, replay: Replay) -> OperationSpec {
    OperationSpec {
        kind,
        effect,
        subscribable: false,
        callers: Callers::CLIENT,
        audience: Audience::Public,
        replay,
        settings: Settings::Sender,
        runs: Runs::Here,
        pipe: PeerPipe::Pooled,
    }
}

/// A shared read: it can be requested or subscribed.
const fn read(kind: &'static str) -> OperationSpec {
    let mut spec = row(kind, Effect::Read, Replay::Body);
    spec.subscribable = true;
    spec
}

/// A shared write, whose answer the server remembers under its `idempotency_key`.
const fn write(kind: &'static str) -> OperationSpec {
    row(kind, Effect::Write, Replay::IdempotencyKey)
}

/// A server operation that changes something.
const fn change(kind: &'static str) -> OperationSpec {
    row(kind, Effect::Write, Replay::Body)
}

/// A server operation that only answers.
const fn answer(kind: &'static str) -> OperationSpec {
    row(kind, Effect::Read, Replay::Body)
}

use Runs::{AllMachines, OnHub, OnMachine, OnPinnedWork, OnSession, OnWork};

pub(crate) const CATALOG: &[OperationSpec] = &[
    // Shared reads.
    read("harness.catalog")
        .runs(OnSession)
        .resident()
        .internal(),
    read("session.transcript").runs(OnSession).resident(),
    read("session.transcript.chunk").runs(OnSession).resident(),
    read("session.turn_diffs").runs(OnSession).resident(),
    read("work.proof").runs(OnWork).resident(),
    read("session.continuity").runs(OnSession).resident(),
    read("session.live_tail").runs(OnSession).resident(),
    read("session.show").runs(OnSession).resident(),
    read("steer.get").runs(OnSession).resident(),
    read("checkpoint.get").runs(OnMachine).resident(),
    read("creation.get").runs(OnSession).resident(),
    read("work.show"),
    read("work.ls"),
    read("machine.state").resident(),
    read("machines.state").runs(AllMachines),
    read("workspace.ls").runs(OnWork).resident(),
    read("workspace.file.read").runs(OnMachine).resident(),
    read("workspace.files.ls").runs(OnMachine).resident(),
    read("workspace.files.find").runs(OnMachine).resident(),
    read("workspace.files.grep").runs(OnMachine).resident(),
    read("workspace.files.symbols").runs(OnMachine).resident(),
    read("workspace.files.watch").runs(OnMachine).resident(),
    read("run.show").runs(OnSession).resident(),
    read("run.ls").runs(OnWork),
    read("session.ls").runs(OnWork).resident(),
    read("config.catalog"),
    read("config.show"),
    read("skill.show"),
    read("flow.ls"),
    read("flow.show"),
    read("memory.budget"),
    read("server.status"),
    read("config.scope"),
    read("config.get"),
    read("usage.report"),
    read("config.explain"),
    read("machine.ls"),
    read("repo.tracker"),
    read("memory.ls"),
    read("work.link.resolve"),
    read("work.link.ls"),
    read("work.diff").runs(OnWork),
    read("work.changes").runs(OnWork),
    read("repo.path"),
    read("machine.doctor"),
    read("repo.ci"),
    read("skill.ls"),
    // Shared writes.
    write("memory.add"),
    write("memory.edit"),
    write("memory.promote"),
    write("memory.retire"),
    // Admission recovers its IDs from a receipt and reads the Run live.
    write("run.admit")
        .fresh_peer()
        .runs(OnWork)
        .replay(Replay::Body),
    // The checkpoint itself holds its winning answer and sender.
    write("run.answer")
        .fresh_peer()
        .runs(OnPinnedWork)
        .replay(Replay::Body),
    // The body's `creation_id` is its identity.
    write("work.create").replay(Replay::Body),
    write("work.attend").runs(OnWork),
    write("work.auto").fresh_peer().runs(OnWork),
    write("work.complete"),
    write("work.reopen"),
    write("work.abandon"),
    write("work.update"),
    write("work.claim").fresh_peer().runs(OnHub),
    write("work.unassign").fresh_peer().runs(OnHub),
    write("work.move"),
    write("work.link.add"),
    write("work.link.rm"),
    write("work.link.sync"),
    write("run.pause").fresh_peer().runs(OnWork),
    write("run.continue").fresh_peer().runs(OnWork),
    write("steer.send").runs(OnSession),
    write("steer.retract").runs(OnSession).resident(),
    write("session.turn_fork").runs(OnSession).resident(),
    write("session.rename").runs(OnSession).resident(),
    write("session.status").only(Callers::LOCAL).internal(),
    write("session.bind").runs(OnSession).resident(),
    write("flow.customize"),
    write("skill.customize"),
    write("workspace.commit").runs(OnMachine).resident(),
    write("workspace.sync").runs(OnMachine).resident(),
    write("workspace.file.save")
        .runs(OnMachine)
        .resident()
        .replay(Replay::Body),
    write("flow.run"),
    write("skill.run"),
    write("config.set"),
    write("config.unset"),
    write("config.edit").replay(Replay::Body),
    write("config.preview"),
    write("config.promote"),
    write("config.theme"),
    // Server operations.
    change("session.attach").runs(OnSession).unplaced(),
    change("session.open").runs(OnSession).unplaced(),
    change("session.restart").runs(OnSession).resident(),
    change("session.image.save").runs(OnSession).resident(),
    change("workspace.shell.start").runs(OnMachine).resident(),
    change("workspace.shell.attach").runs(OnMachine).resident(),
    change("workspace.shell.close").runs(OnMachine).resident(),
    answer("server.mobile.status").only(Callers::LOCAL),
    change("server.mobile.configure").only(Callers::LOCAL),
    answer("page.url").only(Callers::LOCAL).internal(),
    answer("request.upload").unplaced().internal(),
    change("session.boundary").only(Callers::LOCAL).internal(),
    change("session.draft.set").runs(OnSession).resident(),
    change("session.draft.claim").runs(OnSession).resident(),
    change("session.reading.handoff").runs(OnSession).resident(),
    answer("steer.preview").runs(OnSession).resident(),
    answer("session.steers").runs(OnSession).resident(),
    change("plan.sync").only(Callers::LOCAL).internal(),
    change("plan.apply")
        .resident()
        .only(Callers::PEER)
        .internal(),
    answer("plan.changes")
        .resident()
        .only(Callers::PEER)
        .internal(),
    answer("plan.tracker")
        .resident()
        .only(Callers::PEER)
        .internal(),
    answer("plan.watch")
        .resident()
        .only(Callers::PEER)
        .internal(),
    change("plan.replica")
        .resident()
        .only(Callers::PEER)
        .internal(),
    change("repo.checkout")
        .resident()
        .only(Callers::PEER)
        .internal(),
    change("rental.rent")
        .resident()
        .only(Callers::LOCAL_OR_PEER)
        .replay(Replay::Never)
        .internal(),
    change("rental.place")
        .resident()
        .only(Callers::LOCAL_OR_PEER)
        .replay(Replay::Never)
        .internal(),
    change("rental.route")
        .resident()
        .only(Callers::LOCAL_OR_PEER)
        .replay(Replay::Never)
        .internal(),
    change("rental.end")
        .resident()
        .only(Callers::LOCAL_OR_PEER)
        .replay(Replay::Never)
        .internal(),
    answer("server.diagnostics").only(Callers::LOCAL),
    // Measurement wrappers.
    row("performance.read", Effect::Inner, Replay::Body).internal(),
    row("performance.write", Effect::Inner, Replay::Body).internal(),
];

pub(crate) fn spec(kind: &str) -> Option<&'static OperationSpec> {
    CATALOG.iter().find(|spec| spec.kind == kind)
}

/// The row for a decoded operation. A schema test holds the wire enums and the
/// table in bijection, so every decoded `kind` has one.
pub(crate) fn of(operation: &impl Serialize) -> &'static OperationSpec {
    let kind = kind_of(operation);
    spec(&kind).unwrap_or_else(|| panic!("operation {kind:?} has no catalog row"))
}

/// The serde tag of an internally tagged operation. The tag is written first,
/// so serialization stops there and never copies a request's body.
fn kind_of(operation: &impl Serialize) -> String {
    const PREFIX: &[u8] = br#"{"kind":""#;

    struct Tag(Vec<u8>);
    impl std::io::Write for Tag {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            for byte in bytes {
                if self.0.len() > PREFIX.len() && *byte == b'"' {
                    return Err(std::io::Error::other("tag read"));
                }
                self.0.push(*byte);
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut tag = Tag(Vec::new());
    // Stopping at the tag is reported as an error.
    let _ = serde_json::to_writer(&mut tag, operation);
    let kind = tag
        .0
        .strip_prefix(PREFIX)
        .expect("an operation serializes its kind first");
    String::from_utf8(kind.to_vec()).expect("an operation kind is UTF-8")
}

#[cfg(test)]
mod tests {
    use super::{Callers, Effect, PeerPipe, Runs, CATALOG};

    #[test]
    fn only_routed_writes_open_fresh_pipes() {
        for row in CATALOG.iter().filter(|row| row.pipe == PeerPipe::Fresh) {
            assert_eq!(row.effect, Effect::Write, "{}", row.kind);
            assert_ne!(row.runs, Runs::Here, "{}", row.kind);
        }
    }

    /// The operations a Tailscale or Loopback client can never run.
    #[test]
    fn restricted_operations_name_their_callers() {
        let only = |callers: Callers| -> Vec<&str> {
            CATALOG
                .iter()
                .filter(|spec| spec.callers == callers)
                .map(|spec| spec.kind)
                .collect()
        };
        assert_eq!(
            only(Callers::LOCAL),
            [
                "session.status",
                "server.mobile.status",
                "server.mobile.configure",
                "page.url",
                "session.boundary",
                "plan.sync",
                "server.diagnostics",
            ]
        );
        assert_eq!(
            only(Callers::PEER),
            [
                "plan.apply",
                "plan.changes",
                "plan.tracker",
                "plan.watch",
                "plan.replica",
                "repo.checkout",
            ]
        );
        assert_eq!(
            only(Callers::LOCAL_OR_PEER),
            ["rental.rent", "rental.place", "rental.route", "rental.end"]
        );
    }
}
