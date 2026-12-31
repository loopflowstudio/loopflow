# Report retained checkout and PR on work.abandon

Task 723ceb. Follow-up from 261ec0 (PR #2512) ship-review d1.
Indivisible change, one PR: the wire result, both mirrors, and both Notices
ship behind one protocol revision.

## Observations

- `abandon()` (`rust/loopflow-execution/src/ops/task/lifecycle.rs:95`) commits
  the cancellation, then runs `finish_abandon`. A cleanup failure (dirty
  checkout, live Run via `require_idle`, unreadable PR, branch moved) is
  written to the request journal and returned as
  `AbandonOutcome { label, cleaned: false }`.
- The CLI reads `cleaned` (`mutation.rs:217`: "checkout and branches
  retained"). Served `work.abandon` (`write.rs:435`) declares `=> String` and
  returns `.label`, so `cleaned` stops at the Machine.
- Desktop `abandonWork` returns only `Revisions?`
  (`LiveWorkTransport.swift:73`); `WorkWindow.write` posts nothing on a
  successful abandon. Mobile's `.abandon` branch passes no `received:` closure
  (`WorkListView.swift:244`).
- Both apps promise, before the write, "Cancels the Work, closes its PRs and
  deletes its branches." (`WorkEnding.consequence`, `WorkScopes.swift:13`).
  Nothing says when that promise was not kept.
- Cleanup error text is CLI-worded ("use --force to discard them") and can
  fail after partly succeeding (checkout gone, branch delete failed). `cleaned:
  false` means "cleanup did not finish", not "everything is still there".
- A later retirement pass retries abandoned cleanup only when a retirement
  intent exists (`retirement.rs:202`). A repeat `lf work abandon <id>` also
  reruns it.
- A new event Notice replaces the current one (`Notice.swift:70`).

## What to build

After an abandon whose cleanup did not finish, Desktop and Mobile say so once,
in a Notice. A clean abandon stays silent, as today.

- One Work: `LOO-12 is canceled, but cleanup didn’t finish. Its checkout,
  branch or PR may remain.`
- Desktop batch, n of them retained: `Canceled, but cleanup didn’t finish for
  3 Work. Checkouts, branches or PRs may remain.`

"May remain" is deliberate: the Machine knows cleanup stopped, not which
resources survived.

## Data structures

Rust — `AbandonOutcome` is the wire type; no wrapper, no second struct:

```rust
/// `work.abandon` result. Wire type; no defaults.
#[derive(Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct AbandonOutcome {
    /// Read before ending; an ended Work's name is free.
    pub label: String,
    /// False when the Work is canceled but its checkout, branch or PR cleanup did not finish.
    pub cleaned: bool,
}
```

`write.rs`: `} => loopflow_execution::ops::task::AbandonOutcome;` and drop
`.label`.

Swift — `swift/Loopflow/Models/Contract/WorkContract.swift`, beside
`TaskCompletionReceipt`:

```swift
public struct WorkAbandoned: Codable, Sendable {
    public let label: String
    public let cleaned: Bool
    // explicit init(from:) with decode(_:forKey:) on both keys; no defaults
}
```

## Key functions

- `WorkTransport.abandonWork(_:children:) async throws -> (revisions: Revisions?, receipt: WorkAbandoned)`
  — same shape as `completeWork`. `LiveWorkTransport` decodes
  `answer.result`; `WorkFixtureTransport` gains a settable set of Work whose
  cleanup is retained.
- `WorkEnding.retained(_ names: [String]) -> String` in `WorkScopes.swift`,
  next to `consequence`: the one sentence both apps post. One name gives the
  singular form, several the count form.
- Desktop `WorkWindow.write`: collect `work?.displayName ?? receipt.label` for
  each `cleaned == false`; after the loop post
  `Notice(WorkEnding.retained(names), key: "abandon-retained")`. Post it after
  per-row failure Notices: failed rows stay selected, retained rows leave no
  other trace.
- Mobile `WorkListView.answer`, `.abandon`: pass `received:` that decodes
  `WorkAbandoned` and posts the same sentence with `row.noticeName`, key
  `complete-<id>`, action `question.show`. A decode failure posts "Couldn’t
  read the abandon result", mirroring the completion branch.

## Constraints

- Protocol 73, exact match: `REVISION`/`MIN_REVISION` in
  `rust/loopflow-execution/src/machine/wire.rs`, `ServerProtocol.swift`, the
  `hello`/`welcome`/`readiness`/`status` fixtures, and every other `72` the
  #2515 bump touched (`git show --stat 6e1cba65d7`).
- New fixture `tests/fixtures/dto/work_abandoned.json` with `cleaned` and
  `retained` entries; Rust and Swift each round-trip it and fail when either
  key is removed.
- Regenerate `tests/fixtures/dto/server_schema.json` with `lf server describe
  --json`.
- `release/unreleased/protocol-73-abandon-result.md`.
- Docs: `docs/server.md` (result shape), `docs/surfaces.md` (PR #2512's
  limit "Desktop does not report retained checkouts" becomes the Notice),
  `docs/work.md` if it restates the limit.
- No new table, column, or migration. CLI output and `lf work abandon --json`
  unchanged.

## Visual Intent

- **Chrome budget.** No new chrome. One existing `NoticePill`; nothing folded
  or removed.
- **Hierarchy.** The pill is the only change and stays transient; the sidebar
  and Work list keep their order. No badge, dot, or row marking for retained
  Work.
- **Surfaces and themes.** Reuses `Notice` / `NoticePill` as an `.event`. No
  color: a retained checkout is not a failure state and not green.
- **Visual verification.** Screenshot the pill with the long batch sentence on
  Desktop (`uv run python scripts/loopflow-dev.py screenshots`) and the
  single-Work sentence on iPhone Simulator, in Loopflow Dark, Loopflow Light,
  and Terracotta; check wrapping at the narrowest sidebar-collapsed width.

## Demo

On a rental or container Machine: start a Task, leave an uncommitted file in
its checkout, select it in the Desktop sidebar, **Abandon…**, confirm. The row
leaves the open list and the pill reads "… is canceled, but cleanup didn’t
finish. Its checkout, branch or PR may remain." Repeat on Mobile from `···`.
Abandon a clean Task: no pill.

## Verify

```bash
cargo test -p loopflow --test integration dto_fixtures::work_abandoned
cargo test -p loopflow --lib server::schema::
swift test --disable-sandbox --package-path swift --filter 'DTOFixtureTests|ServerProtocolTests|WorkDesktopNavigationTests|PendingChangesTests'
uv run python scripts/check_repo_rules.py
```

Expected: all pass; the Swift navigation test abandons two fixture Work, one
retained, and finds the retained Notice text with one name; the iOS
`WorkFeedTests` abandon case finds it after the write is received.
`rust/loopflow/tests/task_abandonment.rs` already produces a real
`cleaned: false`; extend it only if a served-path assertion is cheap.

## Delete — do not maintain

- The `String` result of `work.abandon` and its `.label` projection.
- The "Desktop does not report retained checkouts" limit in docs.
- Nothing else: `AbandonOutcome`, the journal diagnostic, and the CLI sentence
  survive.

## Slices

1. Rust wire: derive on `AbandonOutcome`, `write.rs`, fixture, revision 73,
   schema regen. Riskiest: the schema and revision checks.
2. Swift mirror and transport signature, fixture round-trip, fixture
   transport.
3. Desktop Notice in `WorkWindow.write` with its test.
4. Mobile Notice in `WorkListView.answer` with its test.
5. Release note and docs.

## Not in this change

- Children abandoned with their parent run `finish_abandon` too
  (`task.rs:2699`); their failures reach only the journal. `cleaned` describes
  the named Work alone.
- A **Retry** action on the Notice, or abandon for already-ended Work.
- The reason cleanup stopped.

Wave placement: open; the Task already sits under LOO-1270 in `flow`.
