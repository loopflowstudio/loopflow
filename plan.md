# dd771e — Mobile offers Take over on first open

Indivisible change, one PR: server refusal on `session.attach`, CLI/Desktop
fallthrough, Mobile `TerminalLink` arm, docs, and protocol revision 83 move
together.

## Outcome & demo

**Outcome.** Opening a Session whose provider runs unshared in someone's
terminal (`lf -i`) from Loopflow Mobile lands directly on `"This Session is
running in another terminal."` with **Take over…** (never showing `"The Session
is saved, but not running."` / **Start it**). Confirming sends one
`session.open` (`take_over: true`) and opens the shared terminal. Saved
Sessions with no live client still show `"The Session is saved, but not
running."` / **Start it**.

**Manual demo.** Run `lf -i` on a Machine. Open that Session on Loopflow Mobile
(**Use terminal here**). First screen: `"This Session is running in another
terminal."` with **Take over…** (no **Start it** at any point). Confirm; the
terminal on the Machine exits and the phone goes live.

**Headless acceptance checks.**

```bash
# Rust: local live unshared PTY + peer launcher-without-PID + storeless attach
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::session::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib server::remote:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test transport_tests confirm_unshared_pty < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test machine_commands remote_pane_waits_for_take_over_and_reports_a_failed_stop < /dev/null

# Swift & iOS Simulator: direct take-over on open + 6 theme PNGs + design checks
swift test --disable-sandbox --package-path swift --filter ServerProtocolTests
scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'
uv run python scripts/test.py ios  # runs SessionTerminalTests & captures PNGs

# Wire schema & repo rules
cargo test -p loopflow --lib server::schema::
cargo test -p loopflow --test integration dto_fixtures::
uv run python scripts/check_repo_rules.py
```

## Noun inventory

Earlier Task `dad2c0` (#2540) introduced `take_over` on `session.open` and
explicitly left this follow-up (`f1`, choice `1a`). The model is sound — this
reuses the existing refusal and rule rather than adding a new protocol shape.

| Noun | Disposition | Role / collapses into |
|---|---|---|
| `session.attach` (`ServerOperation::SessionAttach`) | survives | Existing read-only ticket fetch; on `(None, None, None)` miss, now returns `conflict take_over_required` for a live/unknown unshared interactive client |
| `conflict take_over_required` (`error_take_over_required.json`) | survives | Reused verbatim (same `code`, `sentence`, `session_id`, `summary`, `cost`) on both `session.attach` and `session.open`; no new wire reason or DTO |
| `ops::session::resume_intent` | survives | Single rule deciding `TakeOver` from `SessionSummary` (shared with `admit_resume`) |
| `ops::session::unshared_client_refusal` | survives (new helper) | Thin read-only wrapper over `session_projection::session_summary` + `summary.interactive` + `resume_intent`; cannot drift from `prepare_held_input` / `admit_resume` |
| `routed_terminal` fallthrough (`conversation.rs`) | survives | Existing `not_found {session}` fallback to `session.open`; adds `\|\| is_take_over_required(&error)` so CLI `--take-over` and Desktop panes stay on one admission path |
| `SessionNotRunning` / `TerminalLink.State.notRunning` | survives | Still represents a saved Session with no running client (**Start it**) |
| `TerminalLink.TakeOver` / `.takeOverRequired` | survives | Existing offer state and `TerminalView` overlay; adds private `offer(in:)` helper shared by `open()` and `begin()` |
| `HeldServer.refuseSessionAttaches` (test helper) | survives (test-only) | Mirrors `refuseSessionOpens` in `WorkFeedTests.swift`, sharing one error-delivery helper |
| Protocol revision `83` (`REVISION`/`MIN_REVISION` + release note) | migration-only | Lockstep bump (82 → 83) because an older CLI would lose `--take-over` at attach and an older phone would render the refusal as **Disconnected** |

## Source of truth & affected surfaces

**Canonical rule.** `agent_sessions` + `processes` read via
`session_projection::session_summary` (`rust/loopflow-execution/src/store/session_projection.rs`),
evaluated with:

```rust
/// The refusal `session.open` gives without `take_over`, as a reading:
/// nothing is admitted, settled or started.
pub fn unshared_client_refusal(
    store: &SqliteStore,
    id: &str,
) -> Result<Option<crate::engine::Error>> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let Some(summary) = session_projection::session_summary(store, id, now)? else {
        return Ok(None);
    };
    Ok((summary.interactive && resume_intent(&summary) == SessionResumeIntent::TakeOver)
        .then(|| take_over_required(&summary.id)))
}
```

**Probes settled in code (no guesswork left):**
1. **Non-interactive (headless) guard.** `resume_intent` does not inspect
   `summary.interactive`. In `session.open` (`prepare_held_input`), `run_refusal`
   rejects headless workers/batches before `admit_resume` runs. Guarding on
   `summary.interactive` prevents `session.attach` from offering **Take over…**
   on a running `lf -b` or Graph worker.
2. **Store read reuses `with_machine_store`.** `attach_here` (now `async`,
   taking `reservation: Arc<Reservation>`) reads through
   `with_machine_store(reservation, open_read_only_validated, …)`
   (`service.rs:3157`), as `session.image.save` and its neighbours do. That
   helper already does `spawn_blocking` + `journal::request::isolate` and
   answers `unavailable` when the store is absent or unreadable. No bespoke
   `path.exists()` branch: no test pins `not_found` on an empty home
   (`server::remote` only asserts an error with the request ID), and a server
   without a store holds no Session to open. The read stays outside
   `observe::Cache::read_once`, like `admit_resume`, so attach and open probe
   the client's liveness the same way.
3. **Launcher admitted, no provider PID yet.** `session_agent_evidence`
   (`os_process.rs:484`) returns `ProcessIdentityEvidence::Unknown` when
   `agent.pid.is_none()` and the launcher `processes` row is unended (and `Dead`
   if the launcher is dead). `resume_intent` treats `Unknown` as `TakeOver` and
   `Dead` as `Resume`/`Start`, matching `admit_resume`.
4. **Peer forwarding.** `Forward::attach` (`service.rs:2480`) -> `Forward::send`
   -> `PeerPool::operate` (`peers.rs:84`) -> `RequestError::into_error` ->
   `unavailable` -> `Error::refused` -> `Error::named` (`engine/mod.rs:207`)
   downcasts and clones the peer's `engine::Error` (`code`, `sentence`, `data`)
   verbatim. Zero changes needed in `Forward` or `PeerPool`; pinned by test.

**`attach_here` answer table (`rust/loopflow/src/server/service.rs`):**

| Registry `(terminal_id, held, pending)` | Store state | Answer |
|---|---|---|
| Held match, pending holder, or explicit `terminal_id` | not read | unchanged |
| `(None, None, None)` | interactive Session, live or unknown-liveness unshared client | `conflict take_over_required` |
| `(None, None, None)` | interactive Session, dead client (`Dead`), held (`session.held`), or no client | `not_found {session}` (unchanged) |
| `(None, None, None)` | headless/non-interactive Session (`!interactive`) or unknown Session | `not_found {session}` (unchanged) |
| `(None, None, None)` | store absent, or open/read fails | `unavailable` (failed read is unknown, never "not running") |

**Affected surfaces & sibling parity:**
- **All harnesses** (`claude`, `codex`, `pi`, `opencode`, `gemini`, `agy`):
  `session_projection` reads harness-agnostic `agent_sessions` attachment rows,
  so every interactive harness behaves identically.
- **Chat vs work session launches:** Both interactive chats (`lf -i`) and
  interactive work sessions (`lf resume --work …` unshared) set
  `interactive = true` and trigger `take_over_required`. Headless batches
  (`lf -b`) and Graph workers set `interactive = false` and stay `not_found`.
- **Loopflow Mobile (`TerminalLink.swift`):** `RemoteMobileClient.ticket` stays
  unchanged (only maps `.notFound && !notStarted` to `SessionNotRunning`;
  `.conflict` passes through as `ServerError`, including on expired-ticket
  retry). `TerminalLink` adds `private func offer(in refusal: ServerError) -> TakeOver?`
  (`case .session(let session) = target`, then
  `refusal.takeOverRefusal(for: session)`, which already requires `conflict`
  and so excludes `outcome_unknown`). `open()` catches
  `let refusal as ServerError` and sets
  `.takeOverRequired(offer)` when `offer(in:)` matches, else
  `fail(machineConnectionMessage(refusal))` (preserving existing error
  formatting for all other `ServerError`s). `begin()` shares `offer(in:)` and
  keeps its arm for races and repeated refusals. Reconnect from `.disconnected`
  and expired-ticket retries go through `open()` and land directly on the offer.
  `TerminalView` already renders `.takeOverRequired`; no view changes.
- **CLI & Loopflow Desktop (`conversation.rs`):** `routed_terminal` adds
  `|| loopflow_execution::ops::session::is_take_over_required(&error)` to its
  `session_ticket` fallthrough guard. `session.open` under the launch lock
  remains the single admission path for `lf resume --take-over`, `lf open --here`,
  and Desktop's `LF_SERVER_STATUS` pane. `RoutedTerminal::relay` reconnect
  passes `Some(owner)` (skips the `(None, None, None)` arm) and `follow()`
  ignores errors via `.ok()?`.
- **Wake/recovery (`server/wake.rs`) & Workspace shells (`workspace.shell.attach`):**
  Untouched (neither uses `session.attach`).

## Visual Intent

- **Chrome budget.** None added or removed; `TerminalView`'s notice overlay
  keeps its single `StateView` with one accent button (`LoopflowButtonStyle(.accent)`).
- **Hierarchy.** Unchanged: summary sentence (`Atkinson` `lede`) over one
  action button, with the confirmation dialog presenting the cost sentence.
  The change eliminates the wrong intermediate **Start it** screen.
- **Surfaces and themes.** Reuses `StateView`, `LoopflowButtonStyle(.accent)`,
  `TakeOverConfirmation`, and the system `confirmationDialog` on `.background`;
  no new primitive, string, or color token.
- **Visual verification.** `testTakeOverConfirmationAcrossThemes` continues
  capturing `terminal-take-over-*` and `terminal-confirm-take-over-*` for
  `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (6 PNGs total), now
  reached directly on open without tapping **Start it**. Inspect all 6 PNGs
  directly and run `DesignDisciplineTests|DesignRatchetTests`.

## Boundaries & security

- **Latency & blocking.** Store read runs only on the `(None, None, None)` miss
  and moves off the Tokio connection executor inside `with_machine_store`
  (bounded by the existing `READ_TIME` peer budget).
- **Side effects & races.** `attach_here` is strictly read-only: never acquires
  the Session launch lock, never starts a provider, never settles a dead
  attachment (`unsettled_session_agent` stays `session.open`'s business). Races
  between `attach` and `open` are benign: attach misses while an unshared
  client appears → falls back to today's two-step via `begin()`; attach offers
  take-over while the client exits → confirmed `session.open take_over: true`
  opens cleanly.
- **Security and privacy (Mobile & Tailscale server auth).** `session.attach`
  already requires an authenticated control connection (same-user Unix socket,
  paired Mobile TLS/Tailscale token, or SSH resident peer; peer routing never
  forwards onward). The conflict payload carries only `session_id` and the two
  static strings (`RUNNING_ELSEWHERE`, `TAKE_OVER_COST`) that `session.open`
  already returns to the same caller — no PID, path, secret, or credential
  forwarding changes. `lf security-review` is not needed.

## What goes

- **Deleted test preamble:** `try await Self.until { link.state == .notRunning }; await link.start()`
  in `SessionTerminalTests.testTakeOverConfirmationAcrossThemes` (the offer now
  arrives on open).
- **Deleted stale doc prose:** the two-step `"then **Start it**"` wording in
  `docs/sessions.md` and `"If **Start it** reports…"` / reconnect `"tap **Start it** again"`
  in `docs/surfaces.md`.
- **Exclusions:** `.notRunning`, `SessionNotRunning`, and **Start it** survive
  for saved Sessions with no live client; no new wire error reason or DTO; no
  Desktop Swift or `LF_SERVER_STATUS` changes; no `workspace.shell.attach`
  changes.

## Passes

1. **Server refusal, CLI fallthrough & peer proof (riskiest).**
   - Add `ops::session::unshared_client_refusal` (with `summary.interactive`
     check) and unit tests in `rust/loopflow-execution/src/ops/session/tests.rs`
     covering live, launcher-only unknown, dead, held, headless/non-interactive,
     and unknown Sessions.
   - Make `attach_here` async in `rust/loopflow/src/server/service.rs` (taking
     `reservation: Arc<Reservation>`): on `(None, None, None)`, read
     `unshared_client_refusal` through
     `with_machine_store(reservation, open_read_only_validated, …)` and map
     outcomes per the table above.
   - Add `|| loopflow_execution::ops::session::is_take_over_required(&error)` in
     `routed_terminal` (`rust/loopflow/src/lf/commands/open/conversation.rs`).
   - Extend `transport_tests::confirm_unshared_pty` (assert `session_ticket`
     returns identical `conflict` data before `session.open`, attachment
     unchanged, original PID alive, `--take-over` still works) and
     `machine_commands::remote_pane_waits_for_take_over_and_reports_a_failed_stop`
     (assert `session_ticket` through the peer returns `conflict take_over_required`
     for the launcher-without-PID Session while pane behavior stays identical).
   - Run focused Rust tests including `server::remote::` (its empty-home
     attach now answers `unavailable`; the test asserts only the request ID).

2. **Mobile `TerminalLink` arm, Simulator tests & screenshot inspection.**
   - Add `offer(in:)` and the `ServerError` catch arm to `TerminalLink.open()`
     in `swift/LoopflowMobile/TerminalLink.swift` (and reuse `offer(in:)` in
     `begin()`).
   - Add `refuseSessionAttaches` (sharing an error-delivery helper with
     `refuseSessionOpens`) to `HeldServer` in `swift/LoopflowiOSTests/WorkFeedTests.swift`.
   - Update `SessionTerminalTests.testTakeOverConfirmationAcrossThemes` to feed
     `refuseSessionAttaches(["error_take_over_required"])`, verify
     `sessionOpens == []` before confirm and `[.bool(true)]` after confirm.
     Keep `testTakeOverIsConsumedEvenOnRefusalOrUnknownOutcome` covering the
     `session.open` refusal + `outcome_unknown` path and assert reconnect after
     `outcome_unknown` lands directly on `.takeOverRequired` when attach refuses.
   - Run iOS Simulator tests (`SessionTerminalTests`), inspect all 6 rendered
     PNGs across Light, Dark, and Terracotta, and run
     `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'`.

3. **Protocol revision 83, schema, fixtures, docs & release note.**
   - Bump `REVISION`/`MIN_REVISION` 82 → 83 in
     `rust/loopflow-execution/src/machine/wire.rs` (replace the revision 82
     comment with 83's reason; update the `SessionAttach` doc comment, which
     says a Session no terminal runs is `not_found`) and `swift/Loopflow/Services/ServerProtocol.swift`.
   - Regenerate `tests/fixtures/dto/server_schema.json` and update handshake
     fixtures (`hello.json`, `welcome.json`, `status.json`, `readiness.json`).
   - Docs & release note (drafted in `write-docs`; verify against final code):
     - `docs/server.md` (revision 83 + `session.attach` conflict case)
     - `docs/sessions.md` (direct Mobile **Take over…** flow)
     - `docs/surfaces.md` (Mobile raw terminal + reconnect flow)
     - `rust/loopflow/src/server/README.md` (revision 83 + `session.attach` invariant)
     - `release/unreleased/protocol-83-session-attach-take-over.md`
   - Run `server::schema::`, `dto_fixtures::`, `ServerProtocolTests`, and
     `uv run python scripts/check_repo_rules.py`.

## Deferred findings

For `ship-review`; none blocks this outcome.

- **Unknown liveness reads as "is running".** A launcher admitted without a
  provider PID (`ProcessIdentityEvidence::Unknown`) gets `"This Session is
  running in another terminal."` on attach, as it already does on
  `session.open`. Taking over a client that is in fact gone is harmless and
  confirmation-gated, so the two operations stay on one rule here. A separate
  sentence for "may still be running" would be its own outcome, touching
  `take_over_required`, `opening` and both clients.
- **Running headless Session on the phone.** `session.attach` keeps
  `not_found {session}` for a running `lf -b` or Graph worker, so a phone that
  opened one would read "saved, but not running" until **Start it** is refused
  by `run_refusal`. No path to that from Mobile was found during review; note
  only.
- **Two readings of one rule on the wire.** `SessionRecord.action` already
  carries `"Take over"` from `resume_intent` on listings; the terminal now
  gets the same verdict fresh from attach. They can disagree only by
  staleness. No change wanted.
- **Non-take-over CLI makes two round trips.** `routed_terminal` falls through
  to `session.open` on the attach conflict even without `--take-over`, and
  open refuses with the same error. Kept: open under the launch lock is the
  single admission path.

