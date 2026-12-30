# b06c34 — Mobile speaks WorkId; TaskCheckout becomes WorkCheckout

Indivisible change, one PR. Pure type/naming refactor on the Mobile seam: no
wire, cache-file, or pixel change.

## Problem (observed at e90d0ab690)

`MobileWork.id` is a `String` built from `row.id.rawValue` / `detail.work.id.rawValue`,
so every consumer that needs the typed ID rewraps it: `WorkId(work.id)` appears in
`MobilePanelDeck.swift:30`, `MobileSubmissions.swift:244`, `MobileDeckView.swift:90,140,352`,
`WorkPanelsView.swift:55,725,856`, `SessionChatContainerView.swift:124`,
`TaskCheckout.swift:21`, `WorkFilesTree.swift:97` (`WorkId(issue)`),
`SessionTranscriptStream.swift:27,365` (`WorkId($0)` from `Route.work(String)`).
The RPC seam still says Task: `TaskCheckout`, `TaskNotStarted`, `task:` labels.

## What to build

One rule: **inside LoopflowMobile/LoopflowiOS a Work is a `WorkId`; `.rawValue`
appears only where a String leaves Mobile** — `ServerOperation` cases
(`.workShow(work:)`, `.sessionAttach(session:task:)`, `.sessionOpen(…task:)`), the
shared `Loopflow` chat types (`SessionChatModel.task`, `ChatDraftFile.task`,
`SessionLiveTailController`), `TerminalReplies` (its `Record` is a persisted cache
file), `Perf`/timing event payloads, and string keys.

### Data structures

- `MobileWork.id: WorkId` (`id = row.id`, `id = detail.work.id`).
- `SessionTranscriptStream.Route.work(WorkId)`; `Route.task: String?` becomes
  `Route.work: WorkId?`; `stream.work` returns it directly. Calls into shared chat
  types pass `route.work?.rawValue`.
- `MobilePanelDeck.modes: [WorkId: CompanionMode]` (in-memory only).
- `WorkFilesTree.work: WorkId` (was `issue: String`).
- Rename `TaskCheckout` → `WorkCheckout`, `TaskNotStarted` → `WorkNotStarted`;
  file `LoopflowMobile/TaskCheckout.swift` → `WorkCheckout.swift` (`git mv`).
  Doc comments say Work, not Task.

### Signatures (labels move from `task:` to `work:`)

```swift
// Loopflow/Services/RegistryQuery.swift
public func workDetail(_ work: WorkId) async throws -> WorkDetail   // .workShow(work: work.rawValue)

// LoopflowMobile/WorkCheckout.swift
public func checkout(work: WorkId) async throws -> WorkCheckout
private func workspace(work: WorkId) async throws -> (WorkspaceId, machine: String)
public func file(work: WorkId, path: String, maxBytes: UInt64? = nil) async throws -> TaskFileSnapshot
func shell(work: WorkId) async throws -> (WorkspaceId, machine: String, shellID: String)

// LoopflowMobile/RemoteMobileClient.swift
public func primarySession(work: WorkId) async throws -> String?
public func work(id: WorkId) async throws -> MobileWork
public func terminalReplies(for work: WorkId) -> TerminalReplies     // TerminalReplies(task: work.rawValue)
func terminalAttachment(_ terminal: TerminalTarget, work: WorkId, …)
func start(_ terminal: TerminalTarget, work: WorkId, size: …, progress: …)
static func shellID(work: WorkId) -> String { "mobile-\(work.rawValue)" }

// LoopflowMobile/WorkFilesTree.swift
public init(client: RemoteMobileClient, work: WorkId)

// LoopflowMobile/SessionTranscriptStream.swift (SessionChats)
public func stream(for sessionID: String, work: WorkId) -> SessionTranscriptStream
```

`RegistryQuery.workDetail(selector:directory:)` stays (a name, not an ID).
`TaskFileSnapshot` is a shared Loopflow type used by Desktop — out of scope.

## Constraints / traps

- **Shell ID must stay byte-identical.** `"mobile-\(work)"` with a `WorkId` would
  interpolate `WorkId(rawValue: …)` and orphan every phone shell already running on a
  Machine. Use `.rawValue`; `SessionChatTests.swift:2017` already pins
  `shellID(…: row.id.rawValue)` — keep that assertion comparing against the raw string.
- Same trap for `key: "task-sessions-\(work.id)"` (`WorkPanelsView.swift:268`) and any
  other interpolation: grep `\\(work.id)` / `\\(.*\.id)` after the type change. The
  compiler will not catch these.
- `@AppStorage("scope")` stays a String (`MobileDeckView.swift:40`); only its
  conversion sites change.
- `WorkId.init` normalizes (prefix/UUID canonicalization). Removing rewraps is
  lossless because every `MobileWork.id` already came from a `WorkId.rawValue`.
- No wire DTO, fixture, or migration changes. If anything under `tests/fixtures/dto/`
  or `ServerProtocol.swift` case shapes needs editing, the scope has drifted.

## Delete — do not maintain

- Every `WorkId(work.id)`, `WorkId(issue)`, `WorkId($0)` rewrap listed above.
- `WorkPanelsView.workID` (`WorkPanelsView.swift:55`) — becomes `work.id`.
- `Route.task` String accessor.
- `TaskCheckout` / `TaskNotStarted` names (no typealiases left behind).

## Slices (one PR, riskiest first)

1. `MobileWork.id: WorkId` + `RegistryQuery.workDetail(_: WorkId)`; let the compiler
   list every site; fix LoopflowMobile, then LoopflowiOS, then tests
   (`MobileRemoteWorkTests`, `MobilePanelDeckTests`, `SessionTranscriptStreamTests`,
   `SessionChatTests`, `WorkFeedTests`, `MachineThemeTests`, `WorkFixtureTransport`).
2. Labels `task:` → `work:` on the Mobile methods above; `Route.work(WorkId)`.
3. Rename `TaskCheckout`/`TaskNotStarted` + file; `TerminalLink.swift:148,179` catch
   clauses follow.
4. Interpolation sweep (constraint 1–2).

## Verify

```bash
uv run python scripts/test.py ios        # iOS app + model tests on a disposable Simulator
uv run python scripts/test.py swift      # Desktop build (RegistryQuery is shared) + headless tests
grep -rn 'WorkId(work\.id)\|WorkId(issue)\|TaskCheckout\|TaskNotStarted' swift   # → no hits
grep -rn '\\\\(work\.id)' swift/LoopflowMobile swift/LoopflowiOS                 # → none, or explicit .rawValue
```

Expected: both suites green; `shellID` test still asserts `"mobile-<raw id>"`.
Demo: on the Simulator, open a Work → Files lists the checkout, Shell attaches to
the same `mobile-…` shell as before the change, Chat streams. Rendered screenshots
of Work list, Files, Shell, Chat before/after should be pixel-identical
(`uv run python scripts/loopflow-dev.py screenshots`, Simulator).

## Visual Intent

No visual change intended; screenshots are a regression check, not a redesign.
- Hierarchy: unchanged.
- Density: unchanged.
- Ink/status: unchanged.
- Motion: unchanged.

## Placement

Wave: flow (from the Task). Runs on the `mobile` flow per AGENTS.md (Swift UI target
touched), even though no pixels change.
