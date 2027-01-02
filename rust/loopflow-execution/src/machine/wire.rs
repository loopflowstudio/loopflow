//! Carrier-independent server protocol: one connection per client,
//! negotiated revision, requests multiplexed by id. Local admission is
//! same-user only; the remote carrier admits the Machine owner's other
//! Tailscale devices. Each carrier delimits messages its own way: the Unix
//! socket carries one JSON object per line, the WebSocket one per text frame.
use super::schema::Untyped;
use crate::engine::{Error, ErrorCode};
use crate::read_stream::SubscriptionFrame;
use loopflow_model::contract::{
    ContinuitySeat, DraftText, ImageBase64, SessionContinuity, SessionDraftClaim,
    SessionImageSaved, TranscriptItemKey,
};
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::LfSessionId;
use loopflow_model::plan::{
    NotTakenRecord, PlanApplyRequest, PlanApplyResponse, PlanChangesRequest, PlanChangesResponse,
};
pub use loopflow_storage::sqlite::Revisions;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Revision 84 reports unshared clients on session.attach so clients can offer take-over.
pub const REVISION: u32 = 84;
pub const MIN_REVISION: u32 = 84;

pub fn compatible_revision(revision: u32, min_revision: u32) -> Option<u32> {
    let selected = REVISION.min(revision);
    (selected >= MIN_REVISION && selected >= min_revision).then_some(selected)
}

/// The largest message a control connection carries, so a reading never waits
/// behind a large body. Larger messages travel on a ticketed connection.
pub const MAX_MESSAGE: usize = 1024 * 1024;
/// The largest message a ticketed connection carries in either direction.
pub const MAX_BULK: usize = 32 * 1024 * 1024;
/// Welcomed client connections; terminal bridges are not among them.
pub const MAX_CONNECTIONS: usize = 64;
/// How long a `session.attach` ticket opens a bridge.
pub const TICKET_LIFETIME: std::time::Duration = std::time::Duration::from_secs(60);

/// One message from the client.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(rename = "ClientMessage")]
pub enum ClientMessage<O = serde_json::Value, R = serde_json::Value> {
    /// The connection's first message; the server answers `welcome`.
    Hello(Hello),
    /// A pre-hello readiness probe; the server answers `status` and closes.
    Status,
    Readiness,
    /// A bridge's first and only message: the ticket `session.attach` issued.
    /// The server answers `bridged`, and the connection then speaks the owner
    /// protocol. A ticket opens one bridge, within [`TICKET_LIFETIME`], for the
    /// user who requested it; otherwise the answer is `error` and the connection closes.
    Attach {
        ticket: String,
    },
    /// `id` is 1–128 bytes and unique among this connection's unanswered requests.
    Request {
        id: String,
        operation: O,
        /// Names one write across connections and restarts: for a day, a
        /// repeat under the same key gets the first answer and runs nothing; a
        /// different operation under it is `invalid`. Only writes whose
        /// `x-replay` is `idempotency_key` take one; every read, creation,
        /// precondition-checked and unrepeatable operation takes null.
        #[serde(deserialize_with = "Option::deserialize")]
        idempotency_key: Option<String>,
    },
    /// A read with a subscription; answers a null `response`, then `reading` messages
    /// until cancelled. The id follows the same rules as a request's.
    Subscribe {
        id: String,
        operation: R,
        /// The last applied reading's opaque checkpoint; null starts fresh.
        resume: Option<String>,
    },
    /// A repository-scoped read forwarded by another Machine over SSH.
    PeerRead {
        id: String,
        operation: O,
        repository: RepositoryId,
    },
    /// A write another Machine forwards for `sender` over SSH.
    PeerRequest {
        id: String,
        operation: O,
        sender: Box<Sender>,
        /// As for a request.
        #[serde(deserialize_with = "Option::deserialize")]
        idempotency_key: Option<String>,
    },
    /// A repository-scoped watch forwarded by another Machine over SSH.
    PeerSubscribe {
        id: String,
        operation: R,
        #[serde(deserialize_with = "Option::deserialize")]
        resume: Option<String>,
        repository: RepositoryId,
    },
    /// Ask the live subscription `id` for a reading now; the next reading's
    /// `answers` carries `mark` even when the reading is unchanged.
    Mark {
        id: String,
        mark: u64,
    },
    /// Forget a request's answer, or end a subscription.
    Cancel {
        id: String,
    },
}

impl<O, R> ClientMessage<O, R> {
    pub fn watch(
        id: String,
        operation: R,
        repository: Option<RepositoryId>,
        resume: Option<String>,
    ) -> Self {
        match repository {
            Some(repository) => Self::PeerSubscribe {
                id,
                operation,
                resume,
                repository,
            },
            None => Self::Subscribe {
                id,
                operation,
                resume,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub revision: u32,
    pub min_revision: u32,
    pub client: ClientIdentity,
}

/// Who connected; it grants nothing. A `kind` of [`MACHINE_CLIENT`] is
/// another Machine: every operation it sends runs here and is never sent on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClientIdentity {
    pub kind: String,
    pub platform: String,
    pub name: String,
    pub version: String,
}

/// The [`ClientIdentity::kind`] of another Machine's `lf`.
pub const MACHINE_CLIENT: &str = "machine";

/// What the Machine that sent a request runs with. An operation names the
/// sender's own directory; it runs in this Machine's checkout of `repository`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sender {
    pub repository: loopflow_model::durable::RepositoryId,
    pub selection: Selection,
    pub secrets: Secrets,
}

/// Who asks, and how: what a launch the request starts runs with.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// The sender's personal settings and definitions.
    #[schemars(with = "Untyped")]
    pub profile: crate::config::remote::Profile,
    /// The name its person's Task claims carry.
    #[serde(deserialize_with = "Option::deserialize")]
    pub participant: Option<String>,
    /// `--agent` as the sender selected it.
    #[serde(deserialize_with = "Option::deserialize")]
    pub agent: Option<String>,
    /// Command-line settings (`LF_SETTINGS`), as YAML.
    #[serde(deserialize_with = "Option::deserialize")]
    pub settings: Option<String>,
    /// A Task's ID and the branch and commit pushed from its checkout.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schemars(with = "Option<Untyped>")]
    pub source: Option<crate::ops::task::remote::TaskSource>,
}

/// The values `forward.env` names, by name, for the launch a request starts.
/// Nothing prints them: `Debug` shows names, and only the wire carries values.
#[derive(Clone, Default)]
pub struct Secrets(pub Vec<(String, secrecy::SecretString)>);

impl Secrets {
    /// Tell the launch the name this Machine gives its destination, which
    /// the sign-in advice printed there uses.
    pub fn carry_launcher_name(&mut self, name: String) {
        self.0.push((
            crate::machine::login::MACHINE_NAME_ENV.into(),
            secrecy::SecretString::new(name),
        ));
    }
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Secrets")
            .field(&self.0.iter().map(|(name, _)| name).collect::<Vec<_>>())
            .finish()
    }
}

impl Serialize for Secrets {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use secrecy::ExposeSecret;
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, value) in &self.0 {
            map.serialize_entry(name, value.expose_secret())?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Secrets {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let values = std::collections::BTreeMap::<String, String>::deserialize(deserializer)?;
        Ok(Self(
            values
                .into_iter()
                .map(|(name, value)| (name, secrecy::SecretString::new(value)))
                .collect(),
        ))
    }
}

impl JsonSchema for Secrets {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Secrets".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "Values by environment variable name; never logged.",
            "type": "object",
            "additionalProperties": { "type": "string" },
        })
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TrackerSyncTarget {
    Work { selector: String },
    Claim { work_id: loopflow_model::id::WorkId },
}

/// Operations the server owns rather than a shared read or write.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum ServerOperation {
    /// A ticket for the Session's held terminal, answered `{ticket,
    /// terminal_id, expires_in_ms}`. A new connection presents the ticket as
    /// its first message (`attach`) and becomes the bridge; this connection
    /// stays a client. An orderly terminal sends a final `0x07` frame with
    /// JSON `{reason: replaced|finished|retired}` (see `x-terminal-close`).
    /// After `replaced`, attaching by the same Session reaches its next terminal.
    /// Bare EOF leaves the reason unknown. Without a terminal ID or a held
    /// or pending terminal, a live or possibly live unshared interactive
    /// client gives `conflict` (`take_over_required`), otherwise `not_found`.
    /// Attaching never starts a provider or settles an exit. A Session
    /// another Machine runs is attached there and bridged through here.
    #[serde(rename = "session.attach")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionAttached>()))]
    SessionAttach {
        session_id: loopflow_model::id::LfSessionId,
        /// Attach only to this held terminal.
        #[serde(deserialize_with = "Option::deserialize")]
        terminal_id: Option<loopflow_model::id::TerminalId>,
        /// The Session's Work: route to the Machine running that Work.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<loopflow_model::id::WorkId>,
        /// Pin the terminal to this Machine.
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
    },
    /// Open an existing Session in a held terminal. Repeating `request`
    /// answers the terminal it started. The provider runs in its Machine's
    /// environment.
    #[serde(rename = "session.open")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionStarted>()))]
    SessionOpen {
        session_id: loopflow_model::id::LfSessionId,
        request: String,
        rows: u16,
        cols: u16,
        /// The Session's Work: route to the Machine running that Work.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<loopflow_model::id::WorkId>,
        /// Pin the terminal to this Machine.
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
        /// Command-line settings as YAML, applied only to a provider start
        /// caused by this open. Null supplies no overrides.
        #[serde(deserialize_with = "Option::deserialize")]
        settings: Option<String>,
        /// The local terminal's validated Desktop pane, when present.
        #[serde(deserialize_with = "Option::deserialize")]
        placement: Option<String>,
        /// Allow stopping the client in an unshared terminal.
        take_over: bool,
    },
    /// `lf session restart`: the Session continues on `agent`, or with
    /// `fresh_thread` on a new provider thread seeded with what the last knew.
    #[serde(rename = "session.restart")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_model::contract::SessionSwitchResult>()))]
    SessionRestart {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<loopflow_model::id::WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
        /// Required unless `fresh_thread`, which keeps the current agent.
        #[serde(deserialize_with = "Option::deserialize")]
        agent: Option<String>,
        fresh_thread: bool,
        confirm_restart: bool,
        /// The fresh thread's identity; a retry returns the same thread.
        creation_id: String,
    },
    /// Save a Chat image in the Session's checkout on its owning Machine.
    #[serde(rename = "session.image.save")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionImageSaved>()))]
    SessionImageSave {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<loopflow_model::id::WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
        name: String,
        content_base64: ImageBase64,
    },
    /// Start a shell in a Workspace on the Machine that holds it and answer
    /// `{terminal_id}`. `(workspace_id, shell_id)` names it: repeating that
    /// answers the same terminal and starts nothing. `command` runs first
    /// after login startup; `bootstrap` is Desktop's Ghostty startup JSON.
    #[serde(rename = "workspace.shell.start")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionStarted>()))]
    WorkspaceShellStart {
        workspace_id: loopflow_model::id::WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
        shell_id: String,
        rows: u16,
        cols: u16,
        #[serde(deserialize_with = "Option::deserialize")]
        bootstrap: Option<String>,
        command: Vec<String>,
    },
    /// A ticket for a Workspace shell's running terminal, like
    /// `session.attach`. It never starts one: an ended or unknown shell is
    /// `not_found`.
    #[serde(rename = "workspace.shell.attach")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionAttached>()))]
    WorkspaceShellAttach {
        workspace_id: loopflow_model::id::WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
        shell_id: String,
    },
    /// Close a Workspace shell and end its terminal; answers `{}`.
    #[serde(rename = "workspace.shell.close")]
    #[schemars(extend("x-result" = schemars::json_schema!({"type": "object", "additionalProperties": false})))]
    WorkspaceShellClose {
        workspace_id: loopflow_model::id::WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
        shell_id: String,
    },
    /// Mobile access readiness; same-user local socket only.
    #[serde(rename = "server.mobile.status")]
    #[schemars(extend("x-result" = generator.subschema_for::<super::mobile::Status>()))]
    MobileStatus {},
    /// Turn mobile access on with `configuration`, or off with null; same-user
    /// local socket only. Answers `{configuration}`.
    #[serde(rename = "server.mobile.configure")]
    #[schemars(extend("x-result" = schemars::json_schema!({"type": "object", "properties": {"configuration": generator.subschema_for::<Option<super::mobile::Configuration>>()}, "required": ["configuration"], "additionalProperties": false}))) ]
    MobileConfigure {
        #[serde(deserialize_with = "Option::deserialize")]
        configuration: Option<super::mobile::Configuration>,
    },
    /// A capability URL for a local review page served over loopback; same-user
    /// local socket only.
    #[serde(rename = "page.url")]
    #[schemars(extend("x-result" = generator.subschema_for::<PageUrl>()))]
    PageUrl { path: std::path::PathBuf },
    /// A ticket for a connection that carries one request of `bytes` bytes,
    /// larger than `limits.max_message`; answers `{ticket}`. The uploaded
    /// request is answered here under its own id.
    #[serde(rename = "request.upload")]
    #[schemars(extend("x-result" = schemars::json_schema!({"type": "object", "properties": {"ticket": {"type": "string"}}, "required": ["ticket"], "additionalProperties": false}))) ]
    RequestUpload { bytes: usize },
    /// A provider hook at a turn or tool boundary. The server records what the
    /// boundary says (the native turn, the acknowledged input, `gap`) and
    /// answers the Session's pending steers. At `stop` it answers first, then
    /// refreshes planning and applies a pending Session move.
    #[serde(rename = "session.boundary")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionBoundaryAnswer>()))]
    SessionBoundary(SessionBoundary),
    /// Save or clear the draft held by this install. No text in the answer.
    #[serde(rename = "session.draft.set")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionContinuity>()))]
    SessionDraftSet {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<loopflow_model::id::WorkId>,
        seat: ContinuitySeat,
        text: DraftText,
        #[serde(deserialize_with = "Option::deserialize")]
        draft_id: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
    },
    /// Transfer the draft and return its text to the claiming install.
    #[serde(rename = "session.draft.claim")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionDraftClaim>()))]
    SessionDraftClaim {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<loopflow_model::id::WorkId>,
        seat: ContinuitySeat,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
    },
    /// Save the source install's bottom-most visible transcript item and,
    /// optionally, its draft at the observed revision in the same update.
    #[serde(rename = "session.reading.handoff")]
    #[schemars(extend("x-result" = generator.subschema_for::<SessionContinuity>()))]
    SessionReadingHandoff {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<loopflow_model::id::WorkId>,
        seat: ContinuitySeat,
        last_read_key: TranscriptItemKey,
        #[serde(deserialize_with = "Option::deserialize")]
        draft: Option<DraftText>,
        #[serde(deserialize_with = "Option::deserialize")]
        draft_id: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        expected_draft_revision: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
    },
    /// Who would read a steer sent now to `target`, by the resolver
    /// delivery uses: nothing is saved. Null when the target is not here.
    #[serde(rename = "steer.preview")]
    #[schemars(extend("x-result" = generator.subschema_for::<Option<crate::engine::steer::SteerReaders>>()))]
    SteerPreview {
        target: loopflow_model::contract::SteerTarget,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
    },
    /// A page of the steers a Session can read or has read, with why any are waiting.
    #[serde(rename = "session.steers")]
    #[schemars(extend("x-result" = generator.subschema_for::<crate::steer::SessionSteerPage>()))]
    SessionSteers {
        session_id: loopflow_model::id::LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<loopflow_model::id::WorkId>,
        after: i64,
        limit: usize,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<loopflow_model::durable::MachineId>,
    },
    /// Exchange the repository plan now. Null wakes the worker after hub setup.
    /// Same-user local socket only. Answers {}.
    #[serde(rename = "plan.sync")]
    #[schemars(extend("x-result" = schemars::json_schema!({"type": "object", "additionalProperties": false})))]
    PlanSync {
        #[serde(deserialize_with = "Option::deserialize")]
        directory: Option<std::path::PathBuf>,
    },
    /// Local tracker exchange. Returns the Work report or null for a claim.
    #[serde(rename = "tracker.sync")]
    #[schemars(extend("x-result" = generator.subschema_for::<Option<String>>()))]
    TrackerSync {
        directory: std::path::PathBuf,
        target: TrackerSyncTarget,
    },
    /// Apply changed fields in the hub’s order.
    #[serde(rename = "plan.apply")]
    #[schemars(extend("x-result" = generator.subschema_for::<PlanApplyResponse>()))]
    PlanApply(PlanApplyRequest),
    /// Read complete hub records changed since a cursor. Null reads from the start.
    #[serde(rename = "plan.changes")]
    #[schemars(extend("x-result" = generator.subschema_for::<PlanChangesResponse>()))]
    PlanChanges(PlanChangesRequest),
    /// The hub's saved tracker queue for a repository. Machine servers read it
    /// after exchanging plan records.
    #[serde(rename = "plan.tracker")]
    #[schemars(extend("x-result" = generator.subschema_for::<loopflow_storage::planning_sync::TrackerReading>()))]
    PlanTracker {
        repository: loopflow_model::durable::RepositoryId,
    },
    /// Wait for the Machine's plan to change since the previous watch answer.
    /// Null reads the current sequence. The sequence is only a wake signal.
    #[serde(rename = "plan.watch")]
    #[schemars(extend("x-result" = generator.subschema_for::<i64>()))]
    PlanWatch {
        #[serde(deserialize_with = "Option::deserialize")]
        since: Option<i64>,
    },
    /// Exchange with a rental over the SSH connection opened by the hub.
    #[serde(rename = "plan.replica")]
    #[schemars(extend("x-result" = generator.subschema_for::<PlanReplicaAnswer>()))]
    PlanReplica {
        protocol_version: u32,
        hub: loopflow_model::durable::MachineId,
        action: PlanReplicaAction,
    },
    /// Prepare the receiving Machine's checkout for this repository. Same-user
    /// Machine connections over the local socket only. Answers {}.
    #[serde(rename = "repo.checkout")]
    #[schemars(extend("x-result" = schemars::json_schema!({"type": "object", "additionalProperties": false})))]
    RepoCheckout {
        repository: loopflow_model::durable::RepositoryId,
        origin: String,
    },
    /// Rent from a template on the selected hub. Uses the hub's provider account
    /// and returns the rental receipt without its SSH destination. Send a null
    /// idempotency_key because this operation cannot be replayed.
    #[serde(rename = "rental.rent")]
    #[schemars(extend("x-result" = generator.subschema_for::<RentalRented>()))]
    RentalRent {
        hub: loopflow_model::durable::MachineId,
        name: String,
        #[serde(deserialize_with = "Option::deserialize")]
        hours: Option<f64>,
        #[serde(deserialize_with = "Option::deserialize")]
        max_usd: Option<loopflow_storage::rental::Usd>,
    },
    /// Rent from a template on the selected hub and hand it a Task from the
    /// hub's checkout of `repository`. The hub signs the rental in with its own
    /// logins, prepares the checkout, and drains the placement before answering.
    /// Send a null idempotency_key because this operation cannot be replayed.
    #[serde(rename = "rental.place")]
    #[schemars(extend("x-result" = generator.subschema_for::<RentalPlaced>()))]
    RentalPlace {
        hub: loopflow_model::durable::MachineId,
        repository: loopflow_model::durable::RepositoryId,
        work_id: loopflow_model::id::WorkId,
        name: String,
        launch: RentalLaunch,
    },
    /// Authorize the caller's public key for a live rental and hand back the
    /// route and its trusted host keys. Uses a same-user Machine connection.
    #[serde(rename = "rental.route")]
    #[schemars(extend("x-result" = generator.subschema_for::<Option<RentalRoute>>()))]
    RentalRoute {
        hub: loopflow_model::durable::MachineId,
        machine: loopflow_model::durable::MachineId,
        #[serde(deserialize_with = "Option::deserialize")]
        public_key: Option<String>,
    },
    /// Give a rental back from the hub that holds it, after a final plan
    /// exchange and history copy. Send a null idempotency_key.
    #[serde(rename = "rental.end")]
    #[schemars(extend("x-result" = schemars::json_schema!({"type": "object", "additionalProperties": false})))]
    RentalEnd {
        hub: loopflow_model::durable::MachineId,
        label: String,
        force: bool,
    },
    /// Live runtime counters for the serving process: OS threads, cumulative
    /// SQLite opens, spawned subprocesses, and held observation facts.
    #[serde(rename = "server.diagnostics")]
    #[schemars(extend("x-result" = generator.subschema_for::<ServerDiagnostics>()))]
    ServerDiagnostics {},
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlanReplicaAction {
    Cursor {
        scope: loopflow_model::plan::SyncScope,
    },
    Import {
        scope: loopflow_model::plan::SyncScope,
        page: PlanChangesResponse,
    },
    Stage {
        scope: loopflow_model::plan::SyncScope,
    },
    Acknowledge {
        scope: loopflow_model::plan::SyncScope,
        sequence: i64,
        receipt: PlanApplyResponse,
    },
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlanReplicaAnswer {
    Cursor {
        #[serde(deserialize_with = "Option::deserialize")]
        since: Option<i64>,
        bootstrapped: bool,
    },
    Imported {
        not_taken: Vec<NotTakenRecord>,
    },
    Staged {
        #[serde(deserialize_with = "Option::deserialize")]
        upload: Option<PlanApplyRequest>,
    },
    Acknowledged,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RentalPlaced {
    /// The rental's Machine label on the hub.
    pub label: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RentalLaunch {
    #[serde(deserialize_with = "Option::deserialize")]
    pub flow: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub from: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub agent: Option<String>,
}

// A rental's private endpoint travels only to an authorized SSH peer.
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct RentalRoute {
    pub machine: loopflow_model::durable::Machine,
    pub host_keys: Vec<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub endpoint: Option<String>,
}

impl std::fmt::Debug for RentalRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RentalRoute")
            .field("machine", &self.machine.id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RentalRented {
    pub label: String,
    pub rental: loopflow_storage::rental::Rental,
}

/// What `server.diagnostics` answers: live counters for the serving process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServerDiagnostics {
    /// Live OS threads in the server process.
    pub threads: u64,
    /// Cumulative SQLite connections opened since this server started.
    pub store_opens: u64,
    /// Cumulative subprocesses spawned by the server.
    pub spawns: u64,
    /// External facts currently held by open subscriptions.
    pub held_facts: u64,
}

/// What `page.url` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageUrl {
    pub url: String,
}

/// What a hook says at a turn or tool boundary.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionBoundary {
    pub moment: BoundaryMoment,
    /// The Session's context delivery file.
    pub delivery: std::path::PathBuf,
    /// The provider context the launch gave the agent; null for a
    /// conversation lf did not start (a Codex app-server thread), whose
    /// `stop` only refreshes planning.
    #[serde(deserialize_with = "Option::deserialize")]
    pub adapter: Option<crate::steer::SteerAdapter>,
    /// The JSON the provider sent the hook, unchanged.
    #[schemars(with = "Untyped")]
    pub callback: serde_json::Value,
    /// The hook's open recording gap; the server writes it into the
    /// Session's history as one `store-gap` observation.
    #[serde(deserialize_with = "Option::deserialize")]
    pub gap: Option<BoundaryGap>,
    /// Unused: hooks claim their own steers from the store. Conversations
    /// started before then still send it. TODO(LOO-838): delete it with
    /// `ContextMoment::TaskUpdates`, once none of them is live.
    pub printed: Vec<String>,
    /// Where an idle conversation takes steers and Task updates: Claude's
    /// inbox key, or an OpenCode or Pi work session's socket. Null from
    /// Codex, a worker and a Claude with no inbox.
    #[serde(deserialize_with = "Option::deserialize")]
    pub inbox: Option<crate::steer::Inbox>,
}

/// Where in a native conversation a hook fired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryMoment {
    Start,
    Compact,
    Tool,
    Stop,
    /// A Pi event the extension reports (`callback` is the event): the server
    /// records the turn from it and, while a turn runs, answers steers.
    Event,
}

/// Boundaries the hook could not record, in Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoundaryGap {
    pub first: i64,
    pub last: i64,
}

/// What `session.boundary` answers: nothing. Hooks claim their own steers and
/// Task update from the store. The three fields are what conversations
/// started before then still parse. TODO(LOO-838): delete them with
/// `ContextMoment::TaskUpdates`, once none of those conversations is live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionBoundaryAnswer {
    #[serde(deserialize_with = "Option::deserialize")]
    #[schemars(with = "Untyped")]
    pub steers: Option<()>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schemars(with = "Untyped")]
    pub update: Option<()>,
    pub waiting: bool,
}

/// The terminal opened by `session.open` or `workspace.shell.start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionStarted {
    pub terminal_id: loopflow_model::id::TerminalId,
}

/// What `session.attach` answers: a ticket that opens one bridge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionAttached {
    /// Opaque random ticket; single use.
    pub ticket: String,
    /// The held terminal the bridge reaches.
    pub terminal_id: loopflow_model::id::TerminalId,
    /// How long the ticket opens a bridge, from when it was issued.
    pub expires_in_ms: u64,
}

/// One message from the server.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerMessage {
    Welcome(Welcome),
    Status(Status),
    Readiness(Readiness),
    /// What the request returned: the value its operation's `x-result` names,
    /// null once a subscription is confirmed. `trace_id` correlates the server's
    /// diagnostics for it.
    Response {
        id: String,
        trace_id: loopflow_model::id::TraceId,
        result: serde_json::Value,
        /// The owning Machine's planning revision after the write, even if
        /// unchanged. Null for reads and server operations.
        #[serde(deserialize_with = "Option::deserialize")]
        revisions: Option<Revisions>,
    },
    /// A startup update before the final response or error for this request.
    Progress {
        id: String,
        step: String,
    },
    /// The answer to `attach`: the connection now speaks the viewer protocol
    /// with this held terminal, and nothing more arrives from the server.
    Bridged {
        terminal_id: loopflow_model::id::TerminalId,
    },
    /// One subscription line; its `body` has the shape of the read's `x-result`.
    Reading {
        id: String,
        /// Resume this reading on another connection to the same server.
        resume: String,
        #[schemars(with = "SubscriptionFrame<'static, Untyped>")]
        frame: serde_json::Value,
    },
    /// The answer for `id` is `bytes` long, more than `limits.max_message`:
    /// a ticketed connection delivers it as one message.
    Bulk {
        id: String,
        ticket: String,
        bytes: usize,
    },
    /// A ticketed connection's answer; what follows is what the ticket names.
    Admitted,
    /// The subscription's last reading was its answer (`task.wait` reached
    /// its state); nothing follows for `id`.
    Ended {
        id: String,
    },
    /// `id` is null before a request exists. An error for a subscription ends it.
    #[schemars(extend("anyOf" = serde_json::json!([
        {"properties": {"sentence": {"type": "string"}}},
        {"properties": {"machine": {"type": "string"}}}
    ])))]
    Error {
        #[serde(deserialize_with = "Option::deserialize")]
        id: Option<String>,
        code: ErrorCode,
        /// Loopflow-authored guidance, including commands to run.
        #[serde(deserialize_with = "Option::deserialize")]
        sentence: Option<String>,
        /// Verbatim diagnostics. At least one of sentence and machine must be present.
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<String>,
        /// Structured detail a client can act on, such as the missing resource.
        #[serde(deserialize_with = "Option::deserialize")]
        data: Option<serde_json::Value>,
        /// The planning revision if it advanced while the failed write ran,
        /// even due to another writer. Otherwise null.
        #[serde(deserialize_with = "Option::deserialize")]
        revisions: Option<Revisions>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Welcome {
    /// The server's name for this connection, as `lf server status` lists it.
    pub client_id: String,
    /// The revision both sides speak for this connection.
    pub revision: u32,
    pub server_revision: u32,
    pub min_revision: u32,
    /// Changes with every server start.
    pub instance: String,
    pub build: String,
    pub executable_sha256: String,
    /// Null while the Machine registry is unavailable or uninitialized.
    #[schemars(with = "Option<loopflow_model::durable::Machine>")]
    pub machine: Option<serde_json::Value>,
    pub limits: Limits,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub revision: u32,
    pub min_revision: u32,
    pub instance: String,
    pub executable_sha256: String,
    /// Every welcomed connection still open.
    pub clients: Vec<ConnectedClient>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Readiness {
    #[serde(flatten)]
    pub status: Status,
    pub work: WorkReadiness,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkReadiness {
    pub state: WorkReadinessState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkReadinessState {
    Ready,
    Stalled,
    Unavailable,
    Unknown,
}

/// One welcomed connection, from `welcome` until it closes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectedClient {
    pub id: String,
    pub client: ClientIdentity,
    /// RFC 3339.
    pub connected_at: String,
    /// Requests the connection has sent, subscriptions included.
    pub requests: u64,
    pub open: usize,
    pub retained_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub max_message: usize,
    pub max_connections: usize,
    pub max_open: usize,
    pub max_retained_bytes: usize,
}

impl ServerMessage {
    /// Preserve the peer's typed refusal when forwarding a response or subscription.
    pub fn accepted(self) -> Result<Self, Error> {
        match self {
            Self::Error {
                code,
                sentence,
                machine,
                data,
                ..
            } => Err(Error::from_wire(code, sentence, machine, data)?),
            other => Ok(other),
        }
    }

    /// The `error` message that answers request `id` (null: the connection) with `error`.
    pub fn error(id: Option<String>, error: Error) -> Self {
        Self::written_error(id, error, None)
    }

    /// A failed write and the revision a client needs before releasing its preview.
    pub fn written_error(id: Option<String>, error: Error, revisions: Option<Revisions>) -> Self {
        Self::Error {
            id,
            code: error.code,
            sentence: error.sentence,
            machine: error.machine,
            data: error.data,
            revisions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ServerMessage;

    #[test]
    fn uncertain_write_keeps_its_guidance_and_diagnostic() {
        use crate::engine::{Error, ErrorCode};
        let error = Error::outcome_unknown(&anyhow::anyhow!("database is locked"));
        let frame = ServerMessage::error(Some("wu-1".into()), error);
        let raw = include_str!("../../tests/fixtures/dto/server/error_outcome_unknown.json");
        let mut expected: serde_json::Value = serde_json::from_str(raw).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap(), expected);

        let refusal = |frame| {
            serde_json::from_value::<ServerMessage>(frame)
                .unwrap()
                .accepted()
                .unwrap_err()
        };
        let error = refusal(expected.clone());
        assert_eq!(error.to_string(), "The request may have gone through. Inspect the affected work before retrying. database is locked");
        for key in ["sentence", "machine", "data", "id", "revisions"] {
            let mut missing = expected.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(
                serde_json::from_value::<ServerMessage>(missing).is_err(),
                "{key}"
            );
        }
        expected["sentence"] = serde_json::Value::Null;
        let decoded = refusal(expected.clone());
        assert_eq!(decoded.code, ErrorCode::OutcomeUnknown);
        assert_eq!(decoded.sentence, None);
        assert_eq!(decoded.machine.as_deref(), Some("database is locked"));
        assert_eq!(decoded.data, None);
        expected["machine"] = serde_json::Value::Null;
        assert_eq!(refusal(expected).code, ErrorCode::Unavailable);
    }

    #[test]
    fn checkout_missing_matches_the_shared_refusal() {
        use crate::repository::location::checkout_refusal;
        use loopflow_model::durable::RepositoryId;
        use loopflow_storage::sqlite::repositories::RepositoryCheckoutRecord;

        let repository = RepositoryId::parse("repo_30115cfb3a8ecb51494082029703a1fa").unwrap();
        let record = RepositoryCheckoutRecord {
            path: Some("/Users/you/src/payments".into()),
            removed: false,
            remote_url: Some("git@github.com:acme/payments.git".into()),
        };
        let refusal = ServerMessage::error(
            Some("run-1".into()),
            checkout_refusal(None, &repository, &record),
        );
        let raw = include_str!("../../tests/fixtures/dto/server/error_checkout_missing.json");
        let expected: serde_json::Value = serde_json::from_str(raw).unwrap();
        assert_eq!(serde_json::to_value(refusal).unwrap(), expected);
    }

    #[test]
    fn shared_server_fixtures_decode_and_round_trip_without_defaults() {
        for raw in [
            include_str!("../../tests/fixtures/dto/server/welcome.json"),
            include_str!("../../tests/fixtures/dto/server/status.json"),
            include_str!("../../tests/fixtures/dto/server/readiness.json"),
            include_str!("../../tests/fixtures/dto/server/response.json"),
            include_str!("../../tests/fixtures/dto/server/attached.json"),
            include_str!("../../tests/fixtures/dto/server/bridged.json"),
            include_str!("../../tests/fixtures/dto/server/session_started.json"),
            include_str!("../../tests/fixtures/dto/server/session_progress.json"),
            include_str!("../../tests/fixtures/dto/server/reading.json"),
            include_str!("../../tests/fixtures/dto/server/error.json"),
            include_str!("../../tests/fixtures/dto/server/error_agent_selection.json"),
            include_str!("../../tests/fixtures/dto/server/error_checkout_missing.json"),
            include_str!("../../tests/fixtures/dto/server/error_open_children.json"),
            include_str!("../../tests/fixtures/dto/server/error_written.json"),
            include_str!("../../tests/fixtures/dto/server/error_outcome_unknown.json"),
            include_str!("../../tests/fixtures/dto/server/not_found.json"),
            include_str!("../../tests/fixtures/dto/server/remote.json"),
            include_str!("../../tests/fixtures/dto/server/mobile_status.json"),
            include_str!("../../tests/fixtures/dto/server/server_diagnostics_answer.json"),
            include_str!("../../tests/fixtures/dto/server/ticket_reply.json"),
            include_str!("../../tests/fixtures/dto/server/bulk.json"),
            include_str!("../../tests/fixtures/dto/server/admitted.json"),
            include_str!("../../tests/fixtures/dto/server/task_running.json"),
            include_str!("../../tests/fixtures/dto/server/steer_sent.json"),
            include_str!("../../tests/fixtures/dto/server/session_boundary_answer.json"),
            include_str!("../../tests/fixtures/dto/server/repo_ci_report.json"),
            include_str!("../../tests/fixtures/dto/server/launched.json"),
            include_str!("../../tests/fixtures/dto/server/checkout_committed.json"),
            include_str!("../../tests/fixtures/dto/server/checkout_sync_planned.json"),
            include_str!("../../tests/fixtures/dto/server/checkout_syncing.json"),
            include_str!("../../tests/fixtures/dto/server/skill_entries.json"),
            include_str!("../../tests/fixtures/dto/server/ended.json"),
        ] {
            let message: ServerMessage = serde_json::from_str(raw).unwrap();
            assert_eq!(
                serde_json::to_value(message).unwrap(),
                serde_json::from_str::<serde_json::Value>(raw).unwrap()
            );
        }
        assert!(
            serde_json::from_str::<ServerMessage>(r#"{"type":"reading","id":"tasks-1"}"#).is_err()
        );
    }
}
