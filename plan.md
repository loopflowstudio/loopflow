# b06c34 — Mobile speaks WorkId; TaskCheckout becomes WorkPlacement

One cohesive PR. Pure type, placement-shape, and naming refactor across the
`LoopflowMobile` / `LoopflowiOS` / `RegistryQuery` Work-ID seam: zero
wire-format, cache-file, or visual changes.

## Outcome & demo

Inside `LoopflowMobile` and `LoopflowiOS`, every Work identity is a `WorkId`
and the Mobile Workspace-placement RPC seam speaks `Work` and `Workspace`
(`WorkPlacement`, `WorkNotStarted`, `Loopflow.WorkspaceAddress`, `work:` labels)
instead of `Task` / `Checkout`. Raw `.rawValue` conversions appear only at
outbound boundaries (`ServerOperation` string cases, shared `Loopflow` chat
types, persisted `TerminalReplies.Record.task` serialization, and explicit
string keys/IDs). Every `WorkId(work.id)` / `WorkId(issue)` / `WorkId($0)`
rewrap inside Mobile and iOS is gone, `WorkFilesTree.follow()` compares only
`(machine, workspace: WorkspaceId?)` instead of the full 13-field `Workspace`
DTO, and `MobileWork` screens and shell IDs stay byte-for-byte compatible with
running Machines.

**Headless acceptance check (demo):**

```bash
uv run python scripts/test.py swift
uv run python scripts/test.py ios
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileHomeChatAndCompanion \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewScreens
rg -n 'WorkId\((work\.id|issue|\$0)\)|TaskCheckout|TaskNotStarted' swift/LoopflowMobile swift/LoopflowiOS swift/LoopflowTests swift/LoopflowiOSTests
rg -n '\\\([^)]*(\.id|\bwork\b)[^)]*\)' swift/LoopflowMobile swift/LoopflowiOS
```

Passing means:
- `scripts/test.py swift` is green (`ServerProtocolTests` confirms byte-identical
  JSON for `work.show`, `work.proof`, `run.show`, and `repo.path`;
  `MobileControlConnectionTests` confirms `shellID` stays `"mobile-task_phone"`;
  `TerminalRepliesTests` confirms on-disk recovery files stay byte-identical;
  `DesignDisciplineTests` / `DesignRatchetTests` stay green).
- `scripts/test.py ios` is green on a disposable Simulator (Work list, Files,
  Shell, Chat, Review, and offline terminal reply recovery all pass).
- The first `rg` sweep returns zero hits (no leftover rewraps, no old
  `TaskCheckout` / `TaskNotStarted` symbols), and every hit in the second `rg`
  interpolation sweep is verified to use `.rawValue` (never raw `\(work)` or
  `\(work.id)`).
- Rendered Simulator PNGs in `.lf/scratch/screenshots/` (and offscreen shared
  mobile PNGs from `uv run python scripts/loopflow-dev.py screenshots`) show zero
  visual regression across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Noun inventory

| Noun | Disposition | Notes |
|---|---|---|
| `MobileWork.id` | **survives** (reshaped `String` → `WorkId`) | Carries the typed Work identity for an opened Work across deck, panels, sheets, and terminals; wraps wire `String` once in `init(_ created: TaskCreated)`. |
| `WorkPanelsView.workID` | **deleted** | Redundant `WorkId(work.id)` computed wrapper; callers use `work.id` directly. |
| `WorkFilesTree.issue` | **collapsed** → `WorkFilesTree.work: WorkId` | Single typed owner ID; drops `WorkId(issue)` rewrap in `placement(_:)`. |
| `SessionTranscriptStream.Route.task` | **deleted** | Replaced by `Route.work: WorkId?` from `Route.work(WorkId)`; `stream.work` returns `route.work` directly and chat boundary calls pass `route.work?.rawValue`. |
| `MobilePanelDeck.modes` | **survives** (reshaped `[String: CompanionMode]` → `[WorkId: CompanionMode]`) | In-memory per-Work Companion mode memory; drops `WorkId(work.id)` rewrap. |
| `RemoteMobileClient.repliesByTask` | **survives** (reshaped → `repliesByWork: [WorkId: TerminalReplies]`) | In-memory cache of `TerminalReplies` keyed by `WorkId`. |
| `WorkListView.active` / `AgentsGrid.active` / `agentJumpTarget(active:)` | **survives** (reshaped `String?` → `WorkId?`) | Matches `deck.work?.id` directly without `row.id.rawValue == active`. |
| `TerminalLink.TimingObserver.Event.opening` / `Perf.openings` | **survives** (reshaped `task: String` → `work: WorkId`, `[WorkId: Interaction]`) | In-memory correlation key for attach timing; never serialized to the JSON journal. |
| `TaskCheckout` (`TaskCheckout.swift`) & `RemoteMobileClient.checkout(task:)` | **deleted** (replaced by `WorkPlacement` in `WorkPlacement.swift` & `placement(for work:)`) | Retires the obsolete *Checkout* noun (`docs/view-ontology.md` §2). Reshaped from `(machine: String, workspace: Workspace?)` to `(machine: String, workspace: WorkspaceId?)` with derived `var address: WorkspaceAddress?`, reusing `Loopflow.WorkspaceAddress` instead of ad-hoc tuples and stopping `WorkFilesTree.follow()` from restarting `workspace.files.watch` on unrelated `Workspace` PR/CI/run metadata updates. No typealias retained. |
| `TaskNotStarted` | **deleted** (renamed → `WorkNotStarted`) | Distinct error when a Work's owning Machine has no open Workspace (`"No Workspace yet."`), mirroring `ServerError.notStarted`. Caught by `TerminalLink` to enter `.notStarted`. No typealias retained. |
| `ServedRead.workShow` / `RegistryQuery.workDetail(_:)` | **survives** (reshaped `String` → `WorkId`) | Matches Rust's `WorkShow { work_id: WorkId }`; `WorkId` encodes as a single JSON string (identical wire bytes). `workDetail(selector:directory:)` stays `String` (selector/name, not ID). |
| `ServedRead.workProof` / `RegistryQuery.workProof(work:machine:)` | **survives** (reshaped `String` → `WorkId`) | Matches Rust's `WorkProof { work_id: WorkId }`; drops `.rawValue` unwraps in `LiveWorkTransport` and `MobileReviewView` and avoids adding two more in `WorkPanelsView`. |
| `ServedRead.runShow` | **survives** (reshaped `task: String?` → `work: WorkId?`) | Matches Rust's `RunShow { work_id: Option<WorkId> }`; drops `work.rawValue` inside `RegistryQuery.runShow(_:work:machine:)`. |
| `ServedRead.repoPath` / `RegistryQuery.repositoryPath(_:)` | **survives** (reshaped `String` → `WorkId`) | Matches Rust's `RepoPath { id: RepositoryId }` (all repository IDs in Swift use `WorkId`); drops `.rawValue` unwraps in `WorkPanelsView` and `LiveWorkTransport` (which also types `repositoryPaths: [WorkId: String]`). |
| `TerminalReplies` (`work: WorkId`, persisted `Record.task: String`) & `SessionTranscriptCache.File.terminal(WorkId)` | **survives** (in-memory API reshaped `String` → `WorkId`; persisted `Record.task: String` unchanged) | Drops `.rawValue` unwraps in `RemoteMobileClient.terminalReplies(for:)` and `SessionChatTests` while preserving byte-identical on-disk JSON (`"task": work.rawValue`) and filenames (`terminal-<hex>.json`). |
| `TaskFileSnapshot`, `ServerOperation` `task:` params, shared `Loopflow` chat types (`SessionChatModel`, `ChatDraftFile`, `SessionContinuityController`, `SessionLiveTailController`), `WorkLink.Target.taskId`, `TaskCreateReceipt`, `CreationLookup` | **survives** (unchanged, out of scope) | Shared with Desktop or pinned to Rust wire DTOs; tracked under `## Deferred findings` as separate outcomes. |

Migration-only pieces: none (no schema, cache-file, or wire format migration).

## Source of truth & affected surfaces

- **Canonical Work & Workspace identity types:**
  - `WorkId` in `swift/Loopflow/Models/Contract/ContractIdentities.swift` — normalizes structured UUIDs/prefixes (`repo_`, `task_`, `proj_`) and encodes/decodes as a single JSON string. Because `MobileWork.id` already originated from `WorkId.rawValue` (or `TaskCreateReceipt.CreatedTask.id`, now normalized once in `MobileWork.init(_ created:)`), dropping downstream `WorkId(...)` rewraps is lossless.
  - `WorkspaceAddress` in `swift/Loopflow/Models/ViewAddress.swift` — canonical `(workspace: WorkspaceId, machine: String)` address already used by `RegistryQuery.watchFiles` and `MobileReviewView`. `WorkPlacement` keeps `(machine: String, workspace: WorkspaceId?)` so `WorkFilesTree.follow()` still knows the owning `machine` before a Workspace exists, and derives `var address: WorkspaceAddress?`.
- **Wire & disk boundaries (must emit raw string bytes, never `WorkId`'s struct description):**
  - `ServedRead.workShow(work:)`, `.workProof(work:machine:)`, `.runShow(_:work:machine:)`, and `.repoPath(id:)` encode `WorkId` via `SingleValueEncodingContainer` → identical wire JSON.
  - `RemoteMobileClient.shellID(work:)` → `"mobile-\(work.rawValue)"` (CRITICAL: interpolating `\(work)` would emit `"mobile-WorkId(rawValue: ...)"` and orphan running phone shells on Machines).
  - `WorkPanelsView.sessionsFailed` → `key: "task-sessions-\(work.id.rawValue)"`.
  - `TerminalReplies` / `SessionTranscriptCache.File.terminal(WorkId)` → persists `Record.task = work.rawValue` and hashes `work.rawValue` for `"terminal-\(component(work.rawValue)).json"`.
  - `RemoteMobileClient.ticket` / `start` → `.sessionAttach(session: id, task: work.rawValue)` and `.sessionOpen(..., task: work.rawValue)`.
  - `SessionTranscriptStream` → passes `route.work?.rawValue` to `SessionContinuityController`, `SessionLiveTailController`, `client.observe(.sessionTranscript(...))`, `client.query.*`, `image.upload(...)`, and `draftFile?.prepareSteer(...)`.
  - `@AppStorage("scope")` in `MobileDeckView` stays `String` (`UserDefaults` storage); only reads/writes `WorkId` via `WorkId(savedScope)` / `newValue?.rawValue ?? ""`.
  - `MobileDeckView.openDeepLink` wraps `WorkLink.Target.taskId` once via `client.work(id: WorkId(id))`.
- **Target & build surfaces:**
  - `Loopflow`: `RegistryQuery.swift` (`ServedRead.workShow`, `ServedRead.workProof`, `ServedRead.runShow`, `ServedRead.repoPath`, `workDetail(_:)`, `workProof(work:machine:)`, `repositoryPath(_:)`).
  - `LoopflowMac`: `Work/LiveWorkTransport.swift` (drops `.rawValue` on `.workShow`, `.workProof`, `.repoPath`; `repositoryPaths: [WorkId: String]`; `.runShow(id, work: nil, machine: machine)`).
  - `LoopflowMobile`: `MobileWorkList.swift`, `WorkPlacement.swift` (`git mv` from `TaskCheckout.swift`), `RemoteMobileClient.swift`, `WorkFilesTree.swift`, `SessionTranscriptStream.swift`, `MobilePanelDeck.swift`, `MobileSubmissions.swift`, `TerminalLink.swift`, `TerminalReplies.swift`, `SessionTranscriptCache.swift`, `MobileAgents.swift`.
  - `LoopflowiOS`: `MobileDeckView.swift`, `WorkPanelsView.swift`, `SessionChatContainerView.swift`, `WorkListView.swift`, `AgentsGrid.swift`, `MobileReviewView.swift`, `TerminalView.swift`, `Perf.swift`.
  - Tests: `ServerProtocolTests`, `ServerClientTests`, `RegistryQueryTests`, `MobileRemoteWorkTests`, `MobileAgentsTests`, `MobilePanelDeckTests`, `SessionTranscriptStreamTests`, `MobileControlConnectionTests`, `TerminalRepliesTests`, `MobileTaskCreationTests`, `SessionChatTests`, `WorkFeedTests`, `MachineThemeTests`, `SessionTerminalTests`.
  - Build manifests: `swift/Package.swift`, `swift/project.yml`, and `swift/ios.yml` all glob `LoopflowMobile/` by directory, so `git mv TaskCheckout.swift WorkPlacement.swift` is picked up automatically (with `xcodegen` via `scripts/test_ios.py`).
- **Absent / error states:** Unchanged. `WorkNotStarted` preserves the exact `"No Workspace yet."` message and `.notStarted` terminal/files state; unreachable owning Machine still throws `RegistryQueryError` rather than reading as not started.

### Signature map (`task:` → `work:` on Mobile seam)

```swift
// swift/Loopflow/Services/RegistryQuery.swift
case workShow(work: WorkId)
case workProof(work: WorkId, machine: String?)
case runShow(RunId, work: WorkId?, machine: String? = nil)
case repoPath(id: WorkId)
public func workDetail(_ work: WorkId) async throws -> WorkDetail
public func workProof(work: WorkId, machine: String? = nil) async throws -> WorkProof
public func repositoryPath(_ id: WorkId) async throws -> String

// swift/LoopflowMobile/WorkPlacement.swift (git mv from TaskCheckout.swift)
public struct WorkPlacement: Equatable, Sendable {
    public let machine: String
    public let workspace: WorkspaceId?
    public var address: WorkspaceAddress? { workspace.map { WorkspaceAddress(workspace: $0, machine: machine) } }
}
public struct WorkNotStarted: LocalizedError
public func placement(for work: WorkId) async throws -> WorkPlacement
private func workspaceAddress(for work: WorkId) async throws -> WorkspaceAddress
public func file(work: WorkId, path: String, maxBytes: UInt64? = nil) async throws -> TaskFileSnapshot
func shell(work: WorkId) async throws -> (WorkspaceId, machine: String, shellID: String)

// swift/LoopflowMobile/RemoteMobileClient.swift
public func terminalReplies(for work: WorkId) -> TerminalReplies
public func primarySession(work: WorkId) async throws -> String?
func terminalAttachment(_ terminal: TerminalTarget, work: WorkId, isCurrent: () -> Bool) async throws -> RemoteAttachment
func start(_ terminal: TerminalTarget, work: WorkId, size: TerminalGeometry, progress: @escaping @Sendable (String) -> Void = { _ in }) async throws
static func shellID(work: WorkId) -> String { "mobile-\(work.rawValue)" }
public func work(id: WorkId) async throws -> MobileWork

// swift/LoopflowMobile/TerminalReplies.swift & SessionTranscriptCache.swift
init(cache: SessionTranscriptCache?, work: WorkId)
case terminal(WorkId)

// swift/LoopflowMobile/WorkFilesTree.swift
public init(client: RemoteMobileClient, work: WorkId)

// swift/LoopflowMobile/SessionTranscriptStream.swift
enum Route: Equatable { case work(WorkId), machine(String); var work: WorkId? … }
public func stream(for sessionID: String, work: WorkId) -> SessionTranscriptStream

// swift/LoopflowMobile/MobileAgents.swift
func agentJumpTarget(active: WorkId?, columns: Int) -> AgentGridRow

// swift/LoopflowMobile/TerminalLink.swift & swift/LoopflowiOS/Perf.swift
public enum Event { case opening(work: WorkId), echo }
static func opening(_ work: WorkId)
static func takeOpening(_ work: WorkId) -> Interaction?
```

## Boundaries & security

- **Latency / scale / recovery:** Zero wire or cache-format change; `WorkId` is a single-field value struct over `String` (zero extra allocations once redundant `WorkId(...)` normalization calls are removed). Narrowing `WorkPlacement` to `(machine, workspace: WorkspaceId?)` strictly reduces redundant `workspace.files.watch` restarts during `WorkFilesTree.follow()`. Recovery files (`TerminalReplies`, `MobileSubmissionStore`, `SessionTranscriptCache`, `@AppStorage("scope")`) keep their exact on-disk keys and JSON shapes.
- **Security and privacy:** No change to Tailscale auth, credential forwarding, outbound telemetry, or wire DTOs. `lf security-review` is not needed.

## What goes

- `swift/LoopflowMobile/TaskCheckout.swift` (`git mv` → `swift/LoopflowMobile/WorkPlacement.swift`).
- `TaskCheckout`, `RemoteMobileClient.checkout(task:)`, and `TaskNotStarted` symbols (no compatibility typealiases).
- Ad-hoc `(WorkspaceId, machine: String)` tuples in `WorkPlacement.swift` and `WorkFilesTree.swift` (replaced by `Loopflow.WorkspaceAddress`).
- `WorkPanelsView.workID` computed property.
- `SessionTranscriptStream.Route.task` accessor.
- Every `WorkId(work.id)`, `WorkId(issue)`, and `WorkId($0)` rewrap in `LoopflowMobile`, `LoopflowiOS`, and their tests, plus the redundant `.rawValue` unwraps in `RegistryQuery.runShow`, `LiveWorkTransport.swift` (`.workShow`, `.workProof`, `.repoPath`), `WorkPanelsView.swift` (`repositoryPath`), `MobileReviewView.swift` (`workProof`, `client.work(id:)`), `RemoteMobileClient.terminalReplies(for:)`, `WorkListView.swift`, `AgentsGrid.swift`, `MobileAgents.swift`, and `MobileDeckView.swift`.
- **Exclusions (do not touch):** Rust `TaskCheckout` types (`rust/`), wire DTO fixtures under `tests/fixtures/dto/`, `ServerOperation` case labels, `TaskFileSnapshot`, shared `Loopflow` chat types (`SessionChatModel`, `ChatDraftFile`, `SessionContinuityController`, `SessionLiveTailController`), `TaskCreateReceipt` / `CreationLookup` / `WorkLink.Target`, and persisted `TerminalReplies.Record.task` JSON key.

## Passes

1. **Typed `WorkId` boundary & interpolation audit.**
   Convert `ServedRead.workShow` / `.workProof` / `.runShow` / `.repoPath`, `RegistryQuery.workDetail(_:)` / `workProof(work:machine:)` / `repositoryPath(_:)`, `MobileWork.id`, `WorkFilesTree`, `SessionTranscriptStream.Route`, `MobilePanelDeck.modes`, `RemoteMobileClient` methods & `repliesByWork`, `TerminalReplies` / `SessionTranscriptCache.File.terminal` (keeping persisted `Record.task: String`), `MobileAgents.agentJumpTarget`, `WorkListView.active`, `AgentsGrid.active`, `TerminalLink.TimingObserver.Event.opening`, and `Perf.opening`/`takeOpening` to `WorkId`. Update `LiveWorkTransport`, `LoopflowMobile`, `LoopflowiOS`, and all test suites. Run the widened `\\\([^)]*(\.id|\bwork\b)[^)]*\)` interpolation audit (pinning `shellID` to `"mobile-\(work.rawValue)"` and `"task-sessions-\(work.id.rawValue)"`), then run `ServerProtocolTests`, `RegistryQueryTests`, `MobileControlConnectionTests`, `TerminalRepliesTests`, `MobileAgentsTests`, `MobilePanelDeckTests`, and `SessionTranscriptStreamTests` to prove wire encoding, cache bytes, and shell IDs are unchanged.
2. **Placement reshape, `work:` label alignment & visual verification.**
   `git mv swift/LoopflowMobile/TaskCheckout.swift swift/LoopflowMobile/WorkPlacement.swift`, replace `TaskCheckout` with `WorkPlacement(machine: String, workspace: WorkspaceId?)` + `var address: WorkspaceAddress?` and `TaskNotStarted` → `WorkNotStarted` (including doc comments and `TerminalLink` catch clauses), switch `RemoteMobileClient.workspaceAddress(for:)` and `WorkFilesTree` to `WorkspaceAddress`, align all Mobile method labels `task:` → `work:` and `WorkFilesTree.init(client:work:)`, update remaining tests (including `MobileRemoteWorkTests` and `LoopflowiOSTests`), run `uv run python scripts/test.py swift`, `uv run python scripts/test.py ios`, `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'`, and capture/inspect Simulator + offscreen screenshots across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Visual Intent

No visual change intended; this is a pure type, placement-shape, and naming refactor, so screenshots serve as a regression check across themes.

- **Chrome budget:** Unchanged. Mobile deck keeps its single top header bar, thumb-zone `ModeStrip`, and `DeckTabBar` with zero added or altered chrome.
- **Hierarchy:** Unchanged. Monotonic typography, active-row/tile selection states (`WorkListView`, `AgentsGrid`), and panel layout remain identical.
- **Surfaces and themes:** Unchanged. Existing `LoopflowDesign` primitives (`StateView`, `ModeStrip`, `BorderedSurface`, `TaskRow`, `AgentsHeading`) and all 24 bundled themes are untouched.
- **Visual verification:** Capture Simulator screenshots via `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/SessionChatTests/testMobileHomeChatAndCompanion -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewScreens` (plus offscreen mobile entries via `uv run python scripts/loopflow-dev.py screenshots`) and inspect the resulting PNGs directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm zero pixel drift before publishing.

## Deferred findings

- **Shared `Loopflow` chat & session RPC `task: String?` seam (separate outcome, medium cost):** `SessionContinuityController`, `SessionLiveTailController`, `ChatDraftFile` (`PendingSessionSteer`), `ServedRead.session*` / `.steerGet` / `.creationGet` / `.harnessCatalog`, and `ServerOperation.session*` still accept `task: String?`. Converting those touches Desktop and persisted `PendingSessionSteer` recovery files and belongs in its own Task.
- **Shared wire DTO Work IDs (separate outcome, medium cost):** `TaskCreateReceipt.CreatedTask.id`, `CreationLookup.taskId`, and `WorkLink.Target.taskId` decode as `String` / `String?` and are shared with Desktop and pinned in `DTOFixtureTests`. Mobile wraps them once at entry.
- **Note — `WorkId` string interpolation safety:** `WorkId` and sibling `ContractIdentities` intentionally omit `CustomStringConvertible` so `.rawValue` conversions stay explicit, but Swift silently accepts `"\(work)"` via `String(describing:)`. Worth revisiting across `ContractIdentities` only if interpolation mistakes recur in practice.
