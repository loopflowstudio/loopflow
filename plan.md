# Report retained checkout and PR on `work.abandon`

Task `723ceb` (follow-up from `261ec0` / PR #2512 ship-review d1). One indivisible PR: wire result, protocol revision 73, Swift mirror, Desktop and Mobile Notices, tests, release note, and docs ship together.

## Outcome & demo

When `work.abandon` commits cancellation on a Machine whose checkout, branch, or PR cleanup cannot finish (dirty checkout, live Run/Session, unreadable PR, moved branch), Desktop and Mobile surface a single neutral transient Notice instead of staying silent:

- **One Work (Desktop & Mobile):** `<name> is canceled, but cleanup didn’t finish. Its checkout, branch or PR may remain.`
- **Desktop batch (`n > 1` retained):** `Canceled, but cleanup didn’t finish for <n> Work. Checkouts, branches or PRs may remain.`
- **Clean abandon (`cleaned: true`):** stays silent, matching current behavior.

### Concrete headless acceptance check

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test integration dto_fixtures::abandon_outcome_requires_label_and_cleaned < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::schema:: < /dev/null
swift test --disable-sandbox --package-path swift --filter 'DTOFixtureTests|ServerProtocolTests|WorkScopesTests|WorkDesktopNavigationTests|LiveWorkTransportTests'
uv run python scripts/check_repo_rules.py
```

Plus iOS test target (`WorkFeedTests`) and visual verification via `uv run python scripts/loopflow-dev.py screenshots` (Desktop) and Simulator capture (`WorkFeedTests`, Mobile) across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

### Live walkthrough (rental or container Machine)

Start a Task, leave an uncommitted file in its checkout, select it in the Desktop sidebar, choose **Abandon…**, confirm: the row leaves the open list and the Notice reads `<name> is canceled, but cleanup didn’t finish. Its checkout, branch or PR may remain.` Repeat on Mobile from `··· → Abandon Work…`. Abandon a clean Task: no Notice.

## Noun inventory

| Noun | Disposition | Notes / distinct behavior |
|---|---|---|
| `AbandonOutcome` (`rust/loopflow-execution/src/ops/task/lifecycle.rs`) | **survives** (reshaped) | Existing struct `{ label: String, cleaned: bool }`; gains `PartialEq, Eq, Serialize, Deserialize, JsonSchema` and `#[serde(deny_unknown_fields)]` to serve directly as the `work.abandon` wire result with zero wrappers. |
| Bare `String` result of `work.abandon` (`write.rs:435`) | **deleted** | Replaced directly by `AbandonOutcome`; `.label` projection removed. |
| Swift `AbandonOutcome` (`swift/Loopflow/Models/Contract/WorkContract.swift`) | **survives** (new Swift mirror, same name as Rust and the schema title) | Strict Codable mirror (`label: String`, `cleaned: Bool`) using `decoder.contractFields(CodingKeys.self)` (rejects missing and unknown keys, zero defaults) beside `TaskCompletionReceipt`. |
| `WorkEnding.retained(_:)` (`swift/Loopflow/Models/WorkScopes.swift`) | **survives** (new helper on existing enum) | Single sentence builder shared by Desktop and Mobile beside `WorkEnding.consequence` and `WorkEnding.question(issue:openChildren:)`. |
| `WorkTransport.abandonWork` (`WorkTransport.swift`, `LiveWorkTransport.swift`, `WorkFixtureTransport.swift`) | **survives** (reshaped) | Signature changes from `-> Revisions?` to `-> (revisions: Revisions?, receipt: AbandonOutcome)`, matching `completeWork`. |
| `tests/fixtures/dto/abandon_outcome.json` | **survives** (new wire fixture) | Pins `"cleaned"` and `"retained"` wire shapes; validated by Rust serde, `server::schema` (`x-result`), and Swift `DTOFixtureTests`. |
| Separate `work_abandon_answer.json` server fixture | **collapsed** | Validated directly against `operations["work.abandon"]["x-result"]` in `server::schema` using `tests/fixtures/dto/abandon_outcome.json`; no second fixture file. |
| `task_retirements` row (`phase`) | **survives** (unchanged; now the source of `cleaned`) | Single owner of whether the checkout and branch are gone. `cleaned` is read from it after `finish_abandon`, never from `is_ok()` alone. |
| `Notice` / `NoticePill` / `NoticeCenter` | **survives** (unchanged) | Existing `.event` Notice channel carries the retained sentence with zero new UI types or chrome. |
| Retained reason / per-resource breakdown / Retry action | **deleted** (out of scope) | Machine cleanup errors are CLI-worded and partial cleanup cannot enumerate surviving resources; not added here. |

Migration-only pieces: **none** (no SQLite tables, columns, or migrations; exact-match protocol bump 72 → 73).

## Source of truth & affected surfaces

- **Canonical producer:** `abandon()` in `rust/loopflow-execution/src/ops/task/lifecycle.rs` commits `abandon_task_now`, runs `finish_abandon`, logs any cleanup error to the request journal (`{label} is canceled; retained checkout/PR: {error}`), and returns `AbandonOutcome { label, cleaned }`, where `cleaned` is `cleanup.is_ok()` **and** the Work has no unretired `task_retirements` row afterwards (`store.sqlite.task_retirement(&task.id).is_ok_and(|intent| intent.is_none_or(|intent| intent.phase == "retired"))`; an unreadable retirement is not a clean one). `finish_abandon` returns `Ok` while keeping the checkout when the PR already merged (`abandon_delivery` early return, pinned by `retirement_tests.rs:841`), so `is_ok()` alone would leave both apps silent on a retained checkout. When cleanup returned `Ok` but the retirement is pending, log the same journal diagnostic with `checkout kept` as the cause.
- **Wire operation:** `work.abandon` in `rust/loopflow/src/lf/commands/write.rs` returns `AbandonOutcome` directly. Checked-in schema `tests/fixtures/dto/server_schema.json` regenerated via `lf server describe --json`. Protocol revision moves `72 → 73` (`REVISION` & `MIN_REVISION` in `rust/loopflow-execution/src/machine/wire.rs`, `ServerProtocol.swift`, `rust/loopflow/src/server/README.md`, and `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,readiness,status}.json`).
- **Consumers across sibling surfaces:**
  - **CLI human (`lf work abandon`):** already reads `outcome.cleaned` (`rust/loopflow/src/lf/commands/mutation.rs:212`) and prints `"<label>: canceled; checkout and branches retained"` plus the journal diagnostic on stderr. Unchanged.
  - **CLI JSON (`lf work abandon --json`):** prints the updated `Work` record (`mutation.rs:208`). Unchanged.
  - **Desktop (`WorkWindow.write` in `swift/LoopflowMac/Work/WorkWindow.swift`):** decodes `AbandonOutcome` in `LiveWorkTransport.abandonWork`. For each row where `!receipt.cleaned`, collects `work?.displayName ?? receipt.label`. After the loop, if non-empty, posts `Notice(WorkEnding.retained(retained), key: "abandon-retained")`. Posted even when another row in the same batch failed: failed rows remain visibly open and selected in the sidebar, whereas a retained row vanishes from the open list and would otherwise leave no trace.
  - **Mobile (`WorkListView.answer` in `swift/LoopflowiOS/WorkListView.swift`):** passes `received:` to `change(.workAbandon(...))`. Decodes `AbandonOutcome`; when `!receipt.cleaned`, posts `Notice(WorkEnding.retained([row.noticeName]), key: key, action: question.show)` (`question.show` is `nil` from `WorkPanelsView`'s `···` menu and wired if a list caller provides `show:`).
- **Absent / error states:**
  - Abandoned Work with a merged PR keeps its checkout: `cleaned: false`, Notice shown, CLI prints the retained line.
  - Unstarted Work has no retirement row: `cleaned: true`, silent.
  - `cleaned: false` means cleanup stopped before finishing — never claims all three of checkout, branch, and PR still exist (hence `"may remain"`).
  - Refusal (`open_children` or other `ServerError`): write is not committed, `received:` does not run, existing refusal / re-preview flow stands.
  - Mobile decode failure on `received:`: posts `Notice("Couldn’t read the abandon result", failure: FailureText(error), key: key)`, mirroring `.complete`.
  - Desktop decode failure in `LiveWorkTransport.abandonWork`: throws into `WorkWindow.write`'s `catch` block, posting the row's failure Notice.
  - Mixed protocol versions: handshake fails cleanly with `incompatible` (exact match 73).
  - Children settled under `--children abandon`: `settle_children` (`task.rs:2699`) runs `finish_abandon` per child and logs child failures to the journal; `AbandonOutcome.cleaned` describes the named Work alone.

## Boundaries & security

- **Latency & scale:** Zero extra RPCs, Git/GitHub calls, or SQLite queries. Wire payload grows by ~25 bytes (`{"label":...,"cleaned":...}` vs bare string). Desktop batches aggregate `n` retained rows into one Notice (`NoticePill` `.lineLimit(3)`).
- **Recovery:** Cancellation commits before cleanup; repeat `lf work abandon <id>` (or background retirement when an intent exists) retries cleanup. `NoticeCenter` is transient (6 s event lifetime, held on hover/touch).
- **Security & privacy:** No auth, credentials, sandbox, outbound data, or untrusted input changes. `AbandonOutcome` carries only the Work label and a boolean; raw machine/CLI error text is not sent on the wire. `lf security-review` is not needed.

## Visual Intent

- **Chrome budget.** Zero new chrome. Reuses the existing `NoticePill` overlay; nothing added to `WindowHeader`, `PaneHeader`, or `Composer`, and nothing folded or removed.
- **Hierarchy.** The transient pill is the sole UI signal after confirm; the sidebar and Work list preserve existing order, typography (`Heading > Content > Control/Metadata`), and `sidebarFirstControl.minY == topRowStage.minY` alignment. No badge, dot, or row chrome for retained Work.
- **Surfaces and themes.** Uses `Notice` / `NoticePill` as a neutral `.event` (no failure red, no success green) across all 24 themes.
- **Visual verification.** Add Desktop snapshot scene (`workNoticeAbandonRetained` at narrow `840×560`, batch sentence) in `OffscreenSnapshotHarnessTests.swift` and Mobile Simulator capture (`notice-abandon-retained-*` at `375 pt`, single-Work sentence) in `WorkFeedTests.swift`. Inspect rendered PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` for wrapping within `.lineLimit(3)` before publishing.

## What goes

**Deleted in this change:**
- `=> String` return type and `.label` projection on `WorkAbandon` in `rust/loopflow/src/lf/commands/write.rs`.
- Outdated statement `"neither app reports retained checkouts"` in `docs/surfaces.md`.

**Explicitly excluded:**
- Reporting retained cleanup on abandoned descendants (`settle_children`).
- Surfacing the underlying CLI-worded cleanup blocker reason in apps.
- Adding a **Retry** action or allowing abandon on already-ended Work in Desktop/Mobile.
- Changing CLI text output or `lf work abandon --json`.

## Passes

1. **Rust wire, protocol 73, and schema proof (highest risk first)**
   - Derive `PartialEq, Eq, Serialize, Deserialize, JsonSchema` with `#[serde(deny_unknown_fields)]` on `AbandonOutcome` (`rust/loopflow-execution/src/ops/task/lifecycle.rs`).
   - Compute `cleaned` from the retirement row in `abandon()` (see Source of truth). Add a `retirement_tests.rs` case: abandon the merged-PR fixture through `abandon()`/`task_abandon` and expect `cleaned == false` with the checkout present; keep the existing clean path at `cleaned == true`.
   - Change `WorkAbandon` in `rust/loopflow/src/lf/commands/write.rs` to return `AbandonOutcome` directly.
   - Bump `REVISION`/`MIN_REVISION` `72 → 73` in `rust/loopflow-execution/src/machine/wire.rs`, `rust/loopflow/src/server/README.md`, and `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,readiness,status}.json`.
   - Add `tests/fixtures/dto/abandon_outcome.json` (`cleaned` and `retained`), add round-trip + missing-key + unknown-key tests in `rust/loopflow/tests/dto_fixtures.rs`, and validate it against `operations["work.abandon"]["x-result"]` in `rust/loopflow/src/server/schema.rs`.
   - Regenerate `tests/fixtures/dto/server_schema.json` with `lf server describe --json`.
   - Verify Rust DTO, schema, and `task_abandonment` tests pass.

2. **Swift mirror, Desktop & Mobile Notices, tests, and screenshots**
   - Bump `ServerProtocol.revision` / `minRevision` to `73` (`swift/Loopflow/Services/ServerProtocol.swift`).
   - Add `AbandonOutcome` in `swift/Loopflow/Models/Contract/WorkContract.swift` (`contractFields`, zero defaults) and `WorkEnding.retained(_:)` in `swift/Loopflow/Models/WorkScopes.swift`.
   - Update `WorkTransport.abandonWork`, `LiveWorkTransport.abandonWork`, and `WorkFixtureTransport.abandonWork` (with `setRetainedAbandon(for:)`).
   - Wire Desktop Notice in `swift/LoopflowMac/Work/WorkWindow.swift` and Mobile `received:` Notice in `swift/LoopflowiOS/WorkListView.swift`.
   - Add tests: `DTOFixtureTests` (`abandon_outcome.json` round-trip + missing/unknown key rejection), `WorkScopesTests` (singular + batch wording), `WorkDesktopNavigationTests` (batch with 1 retained, batch with >1 retained, mixed failed + retained, clean silent), `WorkFeedTests` (`HeldServer.finishAbandon(label:cleaned:)`, retained Notice + clean silent + malformed result + 3-theme iPhone captures), and `OffscreenSnapshotHarnessTests` (`workNoticeAbandonRetained` 3-theme narrow Desktop captures).
   - Run Swift tests (including `LiveWorkTransportTests` and `DesignDisciplineTests|DesignRatchetTests`) and inspect Desktop + Mobile PNGs across Dark, Light, and Terracotta.

3. **Release note, docs, and repo-rule verification**
   - Docs written upfront (verify still accurate after implementation):
     - `docs/surfaces.md`
     - `docs/server.md`
     - `docs/work.md`
     - `rust/loopflow/src/server/README.md`
     - `release/unreleased/protocol-73-abandon-result.md`
   - Run `uv run python scripts/check_repo_rules.py` and affected suites from `uv run python scripts/test.py --list`.

## Deferred findings

From concept-review (plan stage, 2026-12-31; page `.lf/scratch/concept-review.html`). None blocks this Task.

- **d1 — Pending cleanup of ended Work is invisible once the Notice fades (separate outcome, medium).** `task_retirements.reason` and `failures` are written by the sweep and read only by tests. Live store on this Machine: 228 abandoned Tasks had a checkout, 192 failed the sweep at least once before retiring; of 65 abandoned 2–8 weeks ago, 40 failed more than six times (hours to days; one reached 296 over fifteen days). Limits: `reason` is cleared on retirement so blockers are unrecoverable, and `failures` counts sweep passes, not the first attempt. Shape: a served read or a field on the Workspace row in `machine.state`, plus one place in Desktop.
- **d2 — The Notice cannot say whether to wait or act (separate outcome, small after d1).** Challenges the "no reason" exclusion: a running Session clears itself, a dirty checkout needs `lf abandon --force`, an unreadable PR needs `gh`. A typed cause on the retirement would serve CLI, sweep and apps.
- **d3 — CLI wording (separate outcome, tiny).** `checkout and branches retained` omits the PR and asserts all survive; `PRs and branches removed` prints for unstarted Work. Excluded from this Task by the plan.
- **d4 — Retained children (separate outcome, small).** `settle_children` logs `finish_abandon` failures to the journal only; d1 would cover it without widening the receipt.
- **Note.** `finish_abandon` also fails when only `close_conversations` fails; "may remain" covers it.
