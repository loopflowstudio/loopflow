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
    /// Scheduled for deletion once its last client moves.
    Legacy,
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

#[derive(Debug, Clone, Copy)]
pub(crate) struct OperationSpec {
    pub(crate) kind: &'static str,
    pub(crate) effect: Effect,
    pub(crate) subscribable: bool,
    pub(crate) callers: Callers,
    pub(crate) audience: Audience,
    pub(crate) replay: Replay,
    pub(crate) settings: Settings,
    /// Reads every connected Machine, which only a local client may ask.
    pub(crate) all_machines: bool,
}

impl OperationSpec {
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
    const fn legacy(mut self) -> Self {
        self.audience = Audience::Legacy;
        self
    }
    const fn replay(mut self, replay: Replay) -> Self {
        self.replay = replay;
        self
    }
    const fn all_machines(mut self) -> Self {
        self.all_machines = true;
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
        all_machines: false,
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

pub(crate) const CATALOG: &[OperationSpec] = &[
    // Shared reads.
    read("harness.catalog").resident().internal(),
    read("session.history.get").legacy(),
    read("session.transcript").resident(),
    read("session.transcript.chunk").resident(),
    read("session.turn_diffs").resident(),
    read("work.proof").resident(),
    read("session.continuity").resident(),
    read("session.live_tail").resident(),
    read("session.show").resident(),
    read("steer.get").resident(),
    read("checkpoint.get").resident(),
    read("creation.get").resident(),
    read("desktop.view.list").legacy(),
    read("view.select").legacy(),
    read("session.list").legacy(),
    read("plan.board").legacy(),
    read("task.detail").legacy(),
    read("session.card").legacy(),
    read("task.get").legacy(),
    read("work.show"),
    read("work.ls"),
    read("sync.status").legacy(),
    read("task.status").legacy(),
    read("task.changes").legacy(),
    read("task.diff").legacy(),
    read("task.file").legacy(),
    read("task.files.symbols").legacy(),
    read("task.files.grep").legacy(),
    read("task.files.find").legacy(),
    read("task.files").legacy(),
    read("task.files.watch").legacy(),
    read("wave.list").legacy(),
    read("machine.state").resident(),
    read("machines.state").all_machines(),
    read("workspace.ls").resident(),
    read("workspace.file.read").resident(),
    read("workspace.files.ls").resident(),
    read("workspace.files.find").resident(),
    read("workspace.files.grep").resident(),
    read("workspace.files.symbols").resident(),
    read("workspace.files.watch").resident(),
    read("run.show").resident(),
    read("run.ls"),
    read("session.ls").resident(),
    read("machine.self").legacy(),
    read("desktop.portfolio").legacy(),
    read("config.catalog"),
    read("config.show"),
    read("skill.show"),
    read("flow.ls"),
    read("flow.show"),
    read("memory.budget"),
    read("server.status"),
    read("config.settings").legacy(),
    read("config.scope").legacy(),
    read("config.get"),
    read("usage.report"),
    read("config.explain"),
    read("desktop.layout").legacy(),
    read("desktop.view.get").legacy(),
    read("task.runs").legacy(),
    read("graph.run.get").legacy(),
    read("session.usage").legacy(),
    read("task.context").legacy(),
    read("wave.plan").legacy(),
    read("task.list").legacy(),
    read("machine.ls"),
    read("machine.status").legacy(),
    read("session.history").legacy(),
    read("plan.list").legacy(),
    read("repo.tracker"),
    read("memory.ls"),
    read("work.link.resolve"),
    read("work.link.ls"),
    read("work.diff"),
    read("work.changes"),
    read("repo.path"),
    read("wave.graph").legacy(),
    read("session.retention").legacy(),
    read("machine.doctor"),
    read("repo.ci"),
    read("skill.ls"),
    read("task.wait").legacy(),
    // Shared writes.
    write("task.create").replay(Replay::Body).legacy(),
    write("memory.add"),
    write("memory.edit"),
    write("memory.promote"),
    write("memory.retire"),
    write("task.complete").legacy(),
    write("task.reopen").legacy(),
    write("task.update").legacy(),
    write("task.abandon").legacy(),
    write("task.claim").legacy(),
    write("task.unassign").legacy(),
    // Admission recovers its IDs from a receipt and reads the Run live.
    write("run.admit").replay(Replay::Body),
    // The checkpoint itself holds its winning answer and sender.
    write("run.answer").replay(Replay::Body),
    // The body's `creation_id` is its identity.
    write("work.create").replay(Replay::Body),
    write("work.attend"),
    write("work.auto"),
    write("work.complete"),
    write("work.reopen"),
    write("work.abandon"),
    write("work.update"),
    write("work.claim"),
    write("work.unassign"),
    write("work.move"),
    write("work.link.add"),
    write("work.link.rm"),
    write("work.link.sync"),
    write("run.pause"),
    write("task.run").legacy(),
    write("task.auto.on").legacy(),
    write("task.auto.off").legacy(),
    write("task.sync").legacy(),
    write("task.pause").legacy(),
    write("task.interrupt").legacy(),
    write("task.move").legacy(),
    write("task.save").replay(Replay::Body).legacy(),
    write("steer.send"),
    write("steer.retract").resident(),
    write("session.turn_fork").resident(),
    write("session.rename").resident(),
    write("session.status").only(Callers::LOCAL).internal(),
    write("session.bind").resident(),
    write("session.resume").legacy(),
    write("session.new").replay(Replay::Body).legacy(),
    write("wave.rename").legacy(),
    write("wave.remove").legacy(),
    write("wave.machine").legacy(),
    write("session.move").legacy(),
    write("wave.create").legacy(),
    write("wave.sync").legacy(),
    write("wave.plan.connect").legacy(),
    write("wave.plan.reteam").legacy(),
    write("flow.customize"),
    write("skill.customize"),
    write("workspace.commit").resident(),
    write("workspace.sync").resident(),
    write("workspace.file.save").resident().replay(Replay::Body),
    write("checkout.create").legacy(),
    write("flow.run"),
    write("skill.run"),
    write("desktop.portfolio.set").legacy(),
    write("desktop.dashboard.query").legacy(),
    write("desktop.dashboard.pin").legacy(),
    write("desktop.dashboard.unpin").legacy(),
    write("desktop.dashboard.rename").legacy(),
    write("desktop.dashboard.hide").legacy(),
    write("desktop.dashboard.show").legacy(),
    write("desktop.dashboard.slots").legacy(),
    write("desktop.dashboard.move").legacy(),
    write("config.set"),
    write("config.unset"),
    write("config.edit").replay(Replay::Body),
    write("config.preview").legacy(),
    write("config.promote").legacy(),
    write("config.theme"),
    // Server operations.
    change("session.attach").unplaced(),
    change("session.open").unplaced(),
    change("session.switch").resident().legacy(),
    change("session.restart").resident(),
    change("session.image.save").resident(),
    change("workspace.shell.start").resident(),
    change("workspace.shell.attach").resident(),
    change("workspace.shell.close").resident(),
    change("task.shell.start").legacy(),
    change("task.shell.attach").legacy(),
    change("task.shell.close").legacy(),
    answer("server.mobile.status").only(Callers::LOCAL),
    change("server.mobile.configure").only(Callers::LOCAL),
    answer("page.url").only(Callers::LOCAL).internal(),
    answer("request.upload").unplaced().internal(),
    change("session.boundary").only(Callers::LOCAL).internal(),
    change("session.draft.set").resident(),
    change("session.draft.claim").resident(),
    change("session.reading.handoff").resident(),
    answer("steer.preview").resident(),
    answer("session.steers").resident(),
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
    use super::{Callers, CATALOG};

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
