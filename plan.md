# Lost link is a fact on the error, not a sentence

Task `b83bb7`. One-PR Swift change (~80 lines of source, ~60 lines of tests). No wire change, no
SQLite migration, no UI/visual change.

## Outcome & demo

`ServerLink.lostLink(_:)` determines lost-link status from a typed `LinkLoss?` field on
`RegistryQueryError` instead of comparing `error.message` against display strings. Attaching a
`machine:` diagnostic to a disconnect or timeout error preserves retry, watch-resume, and
link-loss handling across Desktop and Mobile; plain-text `RegistryQueryError`s (even with matching
copy) and `ServerLink.closed` never trigger retries. User-visible copy is unchanged.

**Headless acceptance check (demo):**

```bash
scripts/test_desktop.sh --filter 'ServerClientTests|PendingChangesTests|MobileRemoteWorkTests|WorkAdmissionVerticalSliceTests'
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionChatTests
rg -n 'ServerLink\.(disconnected|unanswered|handshakeExpired)|contains\(error\.message\)' swift
```

Pass criteria:
1. Both test suites pass — including `WorkAdmissionVerticalSliceTests` (dropped reply from a live
   server still recognized as a lost link) and the new `ServerClientTests` cases proving every
   `LinkLoss` case is recognized both with and without `machine:` diagnostics while plain text and
   `ServerLink.closed` are rejected.
2. The `rg` check produces no output.

## Noun inventory

| Noun | Disposition | Role / reason |
| --- | --- | --- |
| `LinkLoss` | `survives` (new) | Closed `public enum LinkLoss: Hashable, Sendable, CaseIterable` (`disconnected`, `unanswered`, `handshakeExpired`) in `ServerLink.swift`; owns the lost-link causes and their verbatim `sentence: String` |
| `ServerLink.disconnected`, `.unanswered`, `.handshakeExpired` | `deleted` | Replaced by `LinkLoss` cases; deleting the `String` constants forces a compile error on every `RegistryQueryError(ServerLink.disconnected)` site (including test doubles) so none can silently lose retry semantics |
| `RegistryQueryError.loss` + `init(lost:machine:)` | `survives` (new) | `public let loss: LinkLoss?` on `RegistryQueryError` (`nil` for all existing initializers); `init(lost:machine:)` sets both `loss` and `failure = .sentence(loss.sentence, machine: machine)` |
| `LinkLoss.handshakeExpired` | `survives` (copy only) | Differs from `unanswered` only by the words "within 10s"; no consumer branches on the case. Collapsing it would change a sentence people read |
| `init(lost:machine:)`'s `machine:` | `survives` | No production caller passes it; it exists so the brief's hazard (a diagnostic attached to a lost-link error) can be built and tested |
| `LinkLoss` as its own thrown error type (alternative) | `rejected` | The brief asks for a field on `RegistryQueryError`; a separate type would also fall out of `machineConnectionMessage`'s `is RegistryQueryError` pass-through and change phone copy. See Deferred findings |
| `isLostLink: Bool` (brief alternative) | `collapsed` | Collapsed into `loss: LinkLoss?` — `LinkLoss` already selects the sentence, so a separate boolean would be a parallel fact that could drift |
| `ServerLink.lostLink(_:)` | `survives` | Canonical lost-link predicate; checks `error.loss != nil` for `RegistryQueryError`, keeps `URLError` and `NSPOSIXErrorDomain` branches |
| `ServerLink.bounded(_:_:expired:_:)` | `survives` | Reshaped: `expired:` takes `LinkLoss` instead of `String` and throws `RegistryQueryError(lost: loss)` on expiry |
| `ServerLink.closed` | `survives` | Remains a `String` constant on `ServerLink`; intentional client close is deliberately not a lost link |
| `FailureText`, `StructuredError`, `ServerWatchUnavailable`, `machineConnectionMessage(_:)` | `survives` | Unchanged; display copy stays decoupled from retry authority, and watch resume already matches `ServerWatchUnavailable` by type |

Migration-only pieces: none.

## Source of truth & affected surfaces

**Canonical API:**

```swift
// swift/Loopflow/Services/ServerLink.swift
/// A connection lost before an answer arrived: the request's outcome is unknown, not failed.
public enum LinkLoss: Hashable, Sendable, CaseIterable {
    case disconnected, unanswered, handshakeExpired

    public var sentence: String {
        switch self {
        case .disconnected: "Server disconnected; refresh state before retrying a command"
        case .unanswered: "Loopflow server did not answer in time; check lf server status"
        case .handshakeExpired: "Loopflow server did not answer within 10s; check lf server status"
        }
    }
}

// swift/Loopflow/Services/RegistryQuery.swift
public struct RegistryQueryError: StructuredError, Sendable {
    public let failure: FailureText
    public let loss: LinkLoss?

    public init(_ sentence: String, machine: String? = nil) {
        failure = .sentence(sentence, machine: machine)
        loss = nil
    }
    public init(machine: String) {
        failure = .machine(machine)
        loss = nil
    }
    public init(failure: FailureText) {
        self.failure = failure
        loss = nil
    }
    public init(lost loss: LinkLoss, machine: String? = nil) {
        failure = .sentence(loss.sentence, machine: machine)
        self.loss = loss
    }

    public var message: String { failure.line }
}

// swift/Loopflow/Services/ServerLink.swift
if let error = error as? RegistryQueryError { return error.loss != nil }
```

**Producers (13 production sites across core + both sibling carriers):**
- `swift/Loopflow/Services/ServerLink.swift`:
  - `open(_:)` (lines 88, 92): `bounded(..., expired: .handshakeExpired)` and `RegistryQueryError(lost: .disconnected)`.
  - `request(_:requestID:deadline:)` (line 224): `RegistryQueryError(lost: .unanswered)`.
  - `read()` (line 387): `RegistryQueryError(lost: .disconnected)`.
  - `ticketed(_:_:)` (lines 445, 456): `bounded(..., expired: .handshakeExpired)` and `bounded(..., expired: .unanswered)`.
  - `fail(_:resumable:)` (line 474): `RegistryQueryError(lost: .disconnected)` for in-flight `pending` continuations.
  - `recycleStalledWatch()` (line 483): `RegistryQueryError(lost: .unanswered)`.
  - `bounded(_:_:expired:_:)` (line 497): `RegistryQueryError(lost: loss)`.
  - `ServerSubscription.armBaselineTimer` (line 650): `RegistryQueryError(lost: .unanswered)`.
- Desktop Unix socket carrier (`swift/LoopflowMac/Services/ServerClient.swift`):
  - `UnixSocketCarrier.write` (line 300) and `LineReader.next` (lines 372, 379): `RegistryQueryError(lost: .disconnected)`.
- Mobile WebSocket carrier (`swift/LoopflowMobile/MachineConnection.swift`):
  - `MachineSocket.connectionError` (lines 142, 150): `RegistryQueryError(lost: .unanswered)` and `RegistryQueryError(lost: .disconnected)`. Underlying `URLSession` disconnects continue to surface as `URLError` and match `lostLink`'s `URLError` branch.

**Display-only sentence sites (2 production sites, not thrown as lost-link errors):**
- `swift/Loopflow/Services/ServerLink.swift:694`: `ServerSubscription.failed` cancellation fallback becomes `.sentence(LinkLoss.disconnected.sentence)`.
- `swift/LoopflowMobile/RemoteMobileClient.swift:540`: `RemoteAttachment.attachmentRequest` timeout copy becomes `self?.fail(LinkLoss.unanswered.sentence)`. (`RemoteAttachment` drives a terminal stream, not `ServerLink` requests; `TerminalLink.open()` catches its errors and renders `machineConnectionMessage(error)` without calling `lostLink`.)

**Consumers of `ServerLink.lostLink(_:)` (9 production sites, unchanged call syntax):**
- Shared (`Loopflow`): `ServerLink.swift:692` (watch resume), `PendingChanges.swift:181` (write resend), `CheckpointReply.swift:213` (unconfirmed checkpoint outcome).
- Desktop (`LoopflowMac`): `LiveWorkTransport.swift:317` (write resend), `WorkStore.swift:602` (terminal attach retry).
- Mobile (`LoopflowMobile` / `LoopflowiOS`): `RemoteMobileClient.swift:308` (link-lost observer), `MobileSubmissions.swift:290` (defer pending creation checks), `WorkFilesTree.swift:78` (keep cached listing on blip), `WorkPanelsView.swift:265` (suppress session-watch outage notice).

**Absent / error states:**
- `loss == nil` means the error is not a lost link: intentional close (`ServerLink.closed`), protocol/decoding errors, server refusals, and plain-text `RegistryQueryError`s (even if constructed with identical copy) return `false` from `lostLink`.
- The fact does not survive a `FailureText` round trip, where text matching did. `WorkListView.swift:80` and `RemoteMobileClient.swift:393/402` produce errors that count as lost links today only because their wording matches; after this change they do not. Re-traced in concept review: neither reaches `lostLink`, so nothing visible changes. Do not add `loss` to `init(failure:)` to preserve it.
- Three sites rebuild a `RegistryQueryError` from stored text or `FailureText` (`WorkListView.swift:80` -> `MobileWorkCreation.refreshReading`, `ServerClient.swift:225` -> `ServerLocation.path`, `RemoteMobileClient.swift:393/402` -> `TerminalLink.open`). Traced every caller: none flows into `ServerLink.lostLink(_:)`, so none loses retry behavior.
- `ServerLink.swift:414` and `:448` (closed bulk/ticketed connection without payload/admission) were not lost-link errors before and stay plain `RegistryQueryError(...)`.

**Test sites updated:**
- Lost-link test doubles -> `RegistryQueryError(lost: .disconnected)`: `swift/LoopflowTests/PendingChangesTests.swift:538`, `swift/LoopflowTests/MobileRemoteWorkTests.swift:377`, `swift/LoopflowiOSTests/SessionChatTests.swift:525, 2335`.
- Reading/copy assertions -> `LinkLoss.<case>.sentence`: `swift/LoopflowTests/PendingChangesTests.swift:197-198`, `swift/LoopflowTests/ServerClientTests.swift:53, 101, 104, 136, 522, 594, 613, 643`.
- Unchanged (`ServerLink.closed`): `swift/LoopflowTests/ServerClientTests.swift:177`, `swift/LoopflowiOSTests/WorkFeedTests.swift:877`.

**Docs updated:**
- `swift/README.md`: documents `RegistryQueryError(lost:machine:)` and `ServerLink.lostLink(_:)`'s `error.loss != nil` contract beside the existing `RegistryQueryError` rule. No end-user docs under `docs/` apply (internal Swift error-model change; user-visible copy is unchanged).

## Boundaries & security

- **Recovery / latency:** Zero runtime overhead; `lostLink` replaces a 3-string linear scan and `failure.line` allocation with an optional check (`error.loss != nil`). Existing backoff, deadline, and idempotency-key limits are unchanged.
- **Compatibility:** Xcode 16.4 / Swift 6 strict concurrency compatible (`LinkLoss: Hashable, Sendable, CaseIterable`); no `isolated deinit` or OS-gated APIs.
- **Security & privacy:** No auth, secrets, credential forwarding, Tailscale auth, telemetry, wire schemas, or untrusted-input parsing change. `lf security-review` is not needed.
- **UI:** No `swift/` views, layouts, or strings change. `Visual Intent` and screenshot capture do not apply.

## What goes

- Delete `ServerLink.disconnected`, `ServerLink.unanswered`, and `ServerLink.handshakeExpired` `String` constants.
- Delete `[disconnected, handshakeExpired, unanswered].contains(error.message)` from `ServerLink.lostLink(_:)`.
- **Exclusions (do not change):** user-facing sentences (including `"10s"` in `handshakeExpired`), `ServerLink.closed`, `FailureText`, `StructuredError`, `ServerWatchUnavailable`, `machineConnectionMessage(_:)`, and the three rebuilt-error sites noted above.

## Passes

Single end-to-end pass (indivisible compiler-guided refactor + unit tests):

1. Add `LinkLoss` in `swift/Loopflow/Services/ServerLink.swift`, add `loss: LinkLoss?` and `init(lost:machine:)` to `RegistryQueryError` in `swift/Loopflow/Services/RegistryQuery.swift`, switch `ServerLink.lostLink(_:)` to `error.loss != nil`, switch `ServerLink.bounded(_:_:expired:_:)` to take `LinkLoss`, and delete the three `String` constants.
2. Update all 13 production lost-link throw sites (`ServerLink.swift`, `ServerClient.swift`, `MachineConnection.swift`), the 2 display-only sentence sites (`ServerLink.swift:694`, `RemoteMobileClient.swift:540`), and the existing test doubles and expectations (`ServerClientTests.swift`, `PendingChangesTests.swift`, `MobileRemoteWorkTests.swift`, `SessionChatTests.swift`).
3. Add focused tests in `swift/LoopflowTests/ServerClientTests.swift`:
   - Every `LinkLoss` case (`LinkLoss.allCases`) returns `true` from `ServerLink.lostLink(_:)` both without and with a `machine:` diagnostic (the PR #2455 regression).
   - A plain `RegistryQueryError(loss.sentence)` for every `LinkLoss` case, `RegistryQueryError(machine: loss.sentence)`, and `RegistryQueryError(ServerLink.closed)` all return `false`.
   - `ServerLink.bounded` expiry throws an error accepted by `ServerLink.lostLink(_:)` with the expected `loss` and sentence (fast unit test with a stub carrier, plus assert `ServerLink.lostLink(error)` at existing `servedReadDeadlineDoesNotExpireWrites` line 522 and `stalledHandshakeFailsWithinTheBoundAndTheNextRequestReopens` line 660).
   - Existing non-`RegistryQueryError` branches stay intact: the six retryable `URLError` codes and `POSIXError` return `true`; `URLError(.badURL)` and `ServerError` return `false`.
4. Run the verification commands in **Outcome & demo**.

## Deferred findings

Concept review (plan stage, 2026-12-30) found nothing that blocks `implement`. For `ship-review`:

- **Dedicated error type instead of a field** (challenge to the brief; separate outcome). `throw LinkLoss.disconnected` with `error is LinkLoss`, matching how `ServerWatchUnavailable` is recognized, is about ten lines smaller. Cost: `machineConnectionMessage` (`MachineConnection.swift:193`) must learn the type or the phone shows the generic "Couldn’t connect…" sentence for a disconnect. Recommendation: keep the field.
- **`URLError` and POSIX stay separate encodings of the same fact** (separate outcome, ~60 lines across both carriers). Translating at the carriers would leave `lostLink` reading one field, but phone copy depends on the raw `URLError` code.
- **Any `NSPOSIXErrorDomain` error is a lost link** (note, pre-existing). A permissions error from `ServerConnection.swift:97,108` retries like a refused connection.
- **A phone socket closed locally reads as `.disconnected`** (note, pre-existing). `MachineSocket.connectionError` checks its own `closed` flag, which makes the "Machine connection closed" sentence at `MachineConnection.swift:132` unreachable. Carried over unchanged.
