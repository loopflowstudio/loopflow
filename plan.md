# Lost link is a fact on the error, not a sentence

Task b83bb7. Indivisible change, one PR, roughly 80 lines of source and 60 of tests. No UI change, no
wire change, no migration.

## Problem

`ServerLink.lostLink(_:)` (`swift/Loopflow/Services/ServerLink.swift:69`) decides whether a failed
request may be sent again under the same request ID. For a `RegistryQueryError` it asks whether
`error.message` equals one of three sentences. `message` is `failure.line`, which appends the
`machine:` diagnostic. Attach a diagnostic to a disconnect and every retry loop below stops retrying,
with no test failing.

Eight callers depend on the answer: write resend (`LiveWorkTransport.swift:317`,
`PendingChanges.swift:181`), checkpoint outcome (`CheckpointReply.swift:213`), terminal attach retry
(`WorkStore.swift:602`), watch resume (`ServerLink.swift:692`), and four Mobile sites that stay quiet
or mark the link lost (`RemoteMobileClient.swift:308`, `MobileSubmissions.swift:290`,
`WorkFilesTree.swift:78`, `WorkPanelsView.swift:265`).

## Observations

- Lost-link `RegistryQueryError`s are built at 13 production sites, all with one of
  `ServerLink.disconnected`, `.unanswered`, `.handshakeExpired`: ServerLink.swift 92, 224, 387, 474,
  483, 497 (via `bounded(expired:)`, called at 88, 445, 456), 650; `ServerClient.swift` 300, 372, 379;
  `MachineConnection.swift` 142, 150.
- `ServerLink.closed` is deliberately not a lost link: the client ended the connection on purpose.
- Three places rebuild a `RegistryQueryError` from stored text (`RemoteMobileClient.swift:393/402`,
  `ServerClient.swift:225`, `WorkListView.swift:80`). None of them reaches a `lostLink` check, so
  none needs to carry the fact. `RemoteMobileClient.swift:540` passes `ServerLink.unanswered` as
  plain terminal copy.
- The sentences are also shown as readings: `FailureText.sentence(ServerLink.disconnected)` at
  `ServerLink.swift:694` and in about a dozen test expectations.
- Test doubles simulate a lost link with `RegistryQueryError(ServerLink.disconnected)`
  (`MobileRemoteWorkTests.swift:377`, `PendingChangesTests.swift:538`, iOS
  `SessionChatTests.swift:525, 2335`). After this change that spelling must not compile, or those
  tests would quietly stop exercising retries.

## What to build

One closed type names the ways a link is lost and owns each sentence. `RegistryQueryError` records
which one it is, and `lostLink` reads that record.

```swift
// ServerLink.swift, replacing the three String constants
/// A connection lost before an answer arrived: the request's outcome is unknown, not failed.
public enum LinkLoss: Sendable, CaseIterable {
    case disconnected, unanswered, handshakeExpired
    public var sentence: String { … }   // the three existing strings, verbatim
}

// RegistryQuery.swift
public struct RegistryQueryError: StructuredError, Sendable {
    public let failure: FailureText
    public let loss: LinkLoss?          // nil for every existing initializer

    public init(lost loss: LinkLoss, machine: String? = nil) {
        failure = .sentence(loss.sentence, machine: machine)
        self.loss = loss
    }
}

// ServerLink.lostLink
if let error = error as? RegistryQueryError { return error.loss != nil }
```

- `ServerLink.bounded(_:_:expired:_:)` takes `expired: LinkLoss` instead of a `String`.
- `ServerLink.closed` stays a `String` constant; it is not a loss.
- `URLError` and POSIX branches of `lostLink` are unchanged.
- Copy is unchanged everywhere. A person sees the same three sentences.

`loss` is stored as the kind rather than a `Bool` because the kind already exists to pick the
sentence; a second boolean would be a parallel fact that could disagree with it.

## Constraints

- `ServerLink.disconnected`, `.unanswered`, `.handshakeExpired` are removed, not kept as aliases.
  A surviving `String` constant is exactly how `RegistryQueryError(ServerLink.disconnected)` would
  keep compiling while no longer being a lost link.
- `ServerWatchUnavailable` stays as it is; watch resume already checks it by type.
- No change to `FailureText`, `StructuredError`, or `machineConnectionMessage`.

## Delete — do not maintain

- The three `String` constants on `ServerLink` and the `[…].contains(error.message)` comparison.
- Must survive: the sentences themselves, `ServerLink.closed`, and every existing reading
  expectation (rewritten to `.sentence(LinkLoss.disconnected.sentence)`).

## Slices

1. `LinkLoss`, `RegistryQueryError.loss` and `init(lost:machine:)`, `lostLink` reads `loss`.
   Remove the constants; the compiler then lists every site.
2. Convert the 13 production sites and `bounded(expired:)`. `RemoteMobileClient.swift:540` becomes
   `fail(LinkLoss.unanswered.sentence)`; `ServerLink.swift:694` becomes
   `.sentence(LinkLoss.disconnected.sentence)`.
3. Convert test doubles to `RegistryQueryError(lost: .disconnected)` and reading expectations to
   `LinkLoss.….sentence` (`ServerClientTests`, `PendingChangesTests`, `MobileRemoteWorkTests`,
   iOS `SessionChatTests`; `WorkFeedTests.swift:877` uses `closed` and stays).
4. New tests, in `ServerClientTests.swift` beside the existing lost-link test:
   - every `LinkLoss` case is a lost link, with and without a `machine:` diagnostic (the regression
     this Task exists for);
   - a `RegistryQueryError` built from the same sentence as plain text is not a lost link, and
     neither is `RegistryQueryError(ServerLink.closed)`;
   - `bounded` expiry throws an error `lostLink` accepts (extend the assertion at line 522);
   - the `URLError` codes listed in `lostLink` and a `POSIXError` still count, `.badURL` does not.

## Verify

```bash
scripts/test_desktop.sh --filter 'ServerClientTests|PendingChangesTests|MobileRemoteWorkTests|WorkAdmissionVerticalSliceTests'
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionChatTests
grep -rn 'ServerLink\.\(disconnected\|unanswered\|handshakeExpired\)\|contains(error.message)' swift   # no output
```

Expected: both suites pass, the grep prints nothing. `WorkAdmissionVerticalSliceTests` is the real
demo: a dropped reply from a live server is still recognised as a lost link.

## Placement

Child of LOO-1270 in the `flow` Wave, as filed. The Run is on the `desktop` flow; nothing here
renders, so no Visual Intent or screenshots apply.
