# Separate prose guidance from diagnostic bytes in ServerError

Task `f2adba`. Follow-up to `d16c01` (PR #2423) and `fb58a7` (PR #2455).

## Outcome & demo

Every server `error` message declares which words Loopflow wrote for a person (`sentence`) and which are bytes Loopflow did not write for this reader (`machine`): verbatim text from SQLite, Git, the OS or a peer, or the echoed command that failed. A command the person should run is authored guidance and stays bare in `sentence`. Swift decodes that split straight into `FailureText` without inspecting text or branching on error codes, so Desktop and Mobile render server-authored guidance in Atkinson (`Typography.meta`) and diagnostics beneath it in selectable mono (`Typography.mono`). CLI stderr still prints one line.

**Headless acceptance check (first end-to-end proof):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib engine:: < /dev/null \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib machine::wire:: < /dev/null \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::schema:: < /dev/null \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test integration dto_fixtures:: < /dev/null \
  && swift test --disable-sandbox --package-path swift --filter 'ServerProtocolTests|FailureTextTests|DTOFixtureTests|ServerClientTests|LaunchRefusalsTests' \
  && uv run python scripts/check_repo_rules.py && uv run python scripts/check_migrations.py
```

**Live demo (Desktop + CLI):**

1. Run a Task whose repository checkout was moved. The `MissingCheckoutCallout` shows the whole refusal, bare `lf repo --relocate <repo_id>` included, in selectable Atkinson and nothing in mono. Make the path unreadable instead: the OS error appears beneath in mono.
2. Point Desktop at a server one protocol revision apart. The upgrade instruction renders as prose, not mono.
3. Make the store unwritable and rename a Task. Desktop shows `"The request may have gone through. Inspect the affected work before retrying."` in prose and the SQLite diagnostic in mono.
4. Run the equivalent `lf` CLI commands: stderr still prints one joined line (`sentence: machine`, or `sentence machine` after `.!?`). Every `sentence` reads complete on its own, since no sentence points at a command "below".
5. From a revision-64 `lf`, reach a peer Machine still on revision 63. stderr names the peer's build and the repair commands (`ssh … lf install`), not a serde error about a missing `sentence`.

## Noun inventory

| Noun | Disposition | Notes |
|---|---|---|
| `engine::Error` | survives | Canonical Rust operation error (`code`, `sentence`, `machine`, `data`). `Deserialize` stays derived (required-nullable keys); its only reader is the answer cache this binary wrote. `Error::from_wire` is the one place a peer's both-null frame is rejected. `Display` joins with `" "` after `.!?` else `": "`, matching Swift `FailureText.line`. |
| `Error::new` / `Error::machine` / `Error::because` | survives | Distinct constructors so callers commit at creation time: `new` = authored plain-text sentence, `machine` = verbatim raw bytes, `because` = attach a diagnostic to a sentence. Restating another `Error` has one rule and no new method: the new words are `sentence`, the old error's `Display` line is `machine`, `code` and `data` carry over (`Error::new(code, words).because(inner.to_string())`). |
| `machine` as a command slot | deleted | Concept review: a slot that held either foreign bytes or an authored command needed a contention rule ("command goes to `machine` unless something rawer needs it"), rendered the same command two ways, had no home for the two- and three-command lines (`checkout_refusal_in`, `repair_commands`, stopped server), and made the one-line CLI join read "…run it from the checkout. lf repo --relocate …". Commands stay in `sentence`. The echoed command that failed (`engine/launch.rs:224`, Swift `RegistryQuery`) is evidence and stays in `machine`. |
| `machine` as a field name | survives, challenged | Collides with the Machine noun (`CheckoutRefusal.machine` is a Machine ID beside `CheckoutRefusal.failure.machine`; the frame carries `machine` beside `data.machine_id`). Kept because `FailureText`, `InlineCallout` and `StateView` already say `machine`; see `## Deferred findings`. |
| `Error.message` | deleted | Replaced by required-nullable `sentence: Option<String>` and `machine: Option<String>`. |
| `ServerMessage::Error` wire `sentence` & `machine` | survives | Strict zero-default wire fields (`#[serde(deserialize_with = "Option::deserialize")]`) on revision 64 (`REVISION = MIN_REVISION = 64`). Wire `message` is deleted. |
| `Swift FailureText` | survives | Existing canonical UI error type (`.sentence(String, machine: String?)` / `.machine(String)`). Wire `sentence`/`machine` decode directly into it. |
| `Swift ServerError` | survives | Stores `failure: FailureText` directly from the wire; keeps `code`, `data`, `revisions`, `mayHaveHappened`, `isDefiniteRefusal`. |
| `ServerError.message` & `ServerError.uncertainOutcome` | deleted | Removed along with the `mayHaveHappened` heuristic inside `ServerError.failure`. |
| `CheckoutRefusal.failure` | collapsed | Replaces `CheckoutRefusal.message: String` with `FailureText` so `MissingCheckoutCallout` renders sentence and machine separately. |
| `LaunchRefusals.Entry.failure` | collapsed | Replaces `String?` with `FailureText?` so reconnect errors in `MissingCheckoutCallout` render via `failure.inlineText` instead of mono-only `Text`. |
| `data.reason == "cursor_expired"` (`ServerError.cursorExpired`) | collapsed | Replaces the `"cursor_expired"` magic message token with the existing `data["reason"]` predicate pattern used by `draft_sent`, `idempotency_conflict`, `not_started`, `checkout_missing`, `agent_selection`, and `ticket_expired`. |
| `ServerLink.answered` decode-mismatch rewrite | survives | Matches `refused_operation`'s `invalid` + `data.kind` + `.machine("<kind>: …")` and wraps it in `.sentence("The server (…) can't read what this Loopflow (…) asked. Update the older one.", machine: detail)` so both the build-mismatch guidance and serde diagnostic survive. |

**Migration-only pieces:**
- `rust/loopflow-storage/src/migrations/drop_cached_error_answers.sql`: one-time `DELETE FROM command_answers WHERE error IS NOT NULL;` so pre-64 cached `Error` JSON (`{"code":…,"message":…}`) is cleared rather than kept under dual-shape deserialization. No schema change; passes `check_migrations.py` as additive.

## Source of truth & affected surfaces

**Canonical wire & schema:**
- `rust/loopflow-execution/src/engine/mod.rs`: `Error` (`code`, `sentence`, `machine`, `data`), `Error::new`, `Error::machine`, `Error::because`, `Error::outcome_unknown`, `Error::refused`, `Error::written`, `Error::from_wire` (rejects `(None, None)`), `Display`, derived `Deserialize` (`deny_unknown_fields`, required-nullable `sentence`/`machine`).
- `rust/loopflow-execution/src/machine/wire.rs`: `REVISION = 64`, `MIN_REVISION = 64`, `ServerMessage::Error { id, code, sentence, machine, data, revisions }` (all nullable fields use `#[serde(deserialize_with = "Option::deserialize")]`), `ServerMessage::written_error`.
- `tests/fixtures/dto/server_schema.json`: regenerated via `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json`.
- Fixtures in `rust/loopflow-execution/tests/fixtures/dto/server/`:
  - Revision bump (`63` → `64`): `hello.json`, `welcome.json`, `status.json`, `readiness.json`.
  - Error shape update: `error.json`, `error_written.json`, `error_agent_selection.json`, `error_checkout_missing.json`, `not_found.json`.
  - New fixture with both `sentence` and `machine` set: `error_outcome_unknown.json`.

**Rust producers & relays:**
- Raw/fallback sites → `Error::machine`: `Error::refused` fallback, `Error::written` typed-error fallback, `launch_refusal` fallback, `service.rs` JSON parse errors (lines 839, 1112, 2102) and `refused_operation` serde decode error (line 2185), `engine/creation.rs:286`, `engine/checkout.rs:160,186`, `lf/commands/write.rs:1631`, `bin/lf.rs:3053`, `server/loopback.rs:87`.
- Mixed sites → `Error::new(…).because(…)`:
  - `Error::outcome_unknown`: sentence `"The request may have gone through. Inspect the affected work before retrying."`, machine `format!("{error:#}")`.
  - `engine/launch.rs:224`: `outcome_unknown` sentence + machine `format!("lf {} {reason}", args.join(" "))`.
  - `work_route.rs:88` (`creation_outcome_unknown`): sentence `"Cannot confirm creation on its origin Machine {id}."`, machine `format!("{error:#}")`.
  - `machine/client.rs:156` (`readiness_error`): sentence `"Loopflow server is reachable, but Work is {cause}."`, machine `work.error` when present (`Status::from_readiness` uses `error.to_string()`).
  - `server/loopback.rs:203`: sentence `"Cannot read {path}."`, machine `error.to_string()`.
  - `repository/location.rs:281` (`checkout_refusal_in`): unreadable path puts OS `error` in `machine` and the plain-text fix in `sentence`; missing/removed path is `sentence` only, with `lf repo --relocate <id>` / `lf repo --bind <id>` and `git clone …` bare in it. One text shape for every branch.
- Rewriting sites in `machine/client.rs` (stop editing `.message` in place):
  - `launch_refusal`: restates. Stopped-server guidance with bare commands in `sentence`, the prior error's `Display` line in `machine`.
  - `incompatible_on`: all authored, so `sentence` only: version prefix, the refusal's sentence, then `repair_commands(…)` on their own lines as today. Its labels ("Update studio:") are prose and must not land in mono.
  - `unavailable_on`: restates. `"{name} is unavailable. Check {check}."` in `sentence`, the prior line in `machine`. Delete both `message.contains(…)` tests: one matches a backtick this change strips (`` "`ssh " ``), and both are text inspection. The sites that already name the Machine and its check (`unanswered`, the SSH failures in `machine/ssh.rs`) attach `machine_error_data(machine)` themselves, so the existing `refusal.data.is_some()` return skips them.
- Authored lines with Markdown backticks: strip backticks across touched `Error::new`/`Error::conflict` sites (including `LoadError::AgentSelection`, `screens.rs:282`, `work_route.rs:78`, `rental.rs:542`, `ops/task.rs:1439`, `ops/task/pause.rs:179`, `machine/ssh.rs:242`, `machine/client.rs:1178,1201`, `service.rs:2170,2188`); commands stay bare in `sentence`.
- Variable-argument `Error::new` sites (~20): audit each individually (`receipt.explanation`, refusal text, `StoreError::InvalidData` vs raw `error`).
- `lf/commands/session_transcript.rs:83`: `cursor_expired` → `Error::new(ErrorCode::Invalid, "Transcript cursor expired. Reload the transcript.").with(json!({"reason": "cursor_expired"}))`.
- Wire-to-`Error` relays (use `Error::from_wire` so peer splits survive unchanged and both-null is rejected): `machine/client.rs` (`request_reporting`, `subscribe`, `reading`, `accepted`), `server/peers.rs` (`PeerSubscription::receive`), `server/service.rs` (peer terminal bridge at line 1938). `server/plan_sync.rs` and `server/outbox.rs` only inspect `id`/`code`.
- `server/answers.rs`: caches serialized `Error` JSON in `command_answers.error`; migration clears pre-64 cached error rows.
- `server/service.rs:913` (`refuse_revision_one`): legacy rev-1 framing shim; untouched.

**Swift consumers:**
- `swift/Loopflow/Services/ServerProtocol.swift`: `revision = 64`, `minRevision = 64`, `ServerMessage.error(id:code:failure:data:revisions:)`, strict decoder requiring both `"sentence"` and `"machine"` keys (null allowed, non-string throws `"Update the client. This server field must be a string"`, both null throws `"Update the client. The server omitted this field"` with machine `"sentence"`), `ServerError.failure: FailureText` stored property, `ServerProtocol.incompatible` using `.sentence(…)`, `CheckoutRefusal.failure: FailureText`, `ServerError.cursorExpired`, `ServerError.chatSteerRejection` using `failure.line`.
- `swift/Loopflow/Services/ServerLink.swift` & `swift/LoopflowMobile/MachineConnection.swift`: propagate `failure: FailureText`; `ServerLink.answered` wraps `refused_operation` decode failures in `.sentence(…, machine: detail)`.
- `swift/Loopflow/Services/LaunchRefusals.swift` & `swift/Loopflow/Views/MissingCheckoutCallout.swift`: `Entry.failure: FailureText?`; callout passes `refusal.failure.sentence` as `detail` and `refusal.failure.machine` as `machine` to `InlineCallout` (both only when no moved checkout was found, as today) and renders reconnect failures via `failure.inlineText`.
- One-string readers switching to `failure.line`: `CheckpointReply.swift`, `PendingChanges.swift`, `MobileSubmissions.swift`, `MobileWorkCreation.swift`. Local `ServerError` constructors in `CheckpointReply.swift:224`, `PendingChanges.swift:172`, `LiveWorkTransport.swift:324` pass `.sentence(…)`. (`TerminalLink.swift:147` reads `SessionUnavailable.message`, not `ServerError`.)
- `SessionTranscriptStream.swift:287` & `SessionTranscriptStore.swift:346`: switch to `error.cursorExpired`.
- `swift/LoopflowTests/DesignCatalog/DesignCatalogView.swift`: add a sentence-plus-machine `InlineCallout` specimen.

**Docs & Python:**
- Edited in `write-docs`:
  - `docs/server.md`: revision 63 → 64, added `### Error frames` section, updated inline `"type": "error"` examples (`invalid`, `draft_sent`, `agent_selection`), and updated checkout-missing / teammate-held refusal prose.
  - `rust/loopflow/src/server/README.md`: revision 63 → 64 and `error` frame (`sentence`/`machine`) + `cursor_expired` wire contract invariant.
  - `docs/telemetry.md`: clarified stale transcript cursors return `invalid` with `data.reason` set to `"cursor_expired"`.
  - `docs/troubleshooting.md`: removed Markdown backticks from the CLI `lf run LOO-12` missing-checkout output example.
- Python scripts (`scripts/benchmarks/desktop_latency.py`, `scripts/benchmarks/server_idle.py`) only check `message.get("type") == "error"` and do not read `.message`; no changes needed.

**Absent & error states:**
- Missing `sentence` or `machine` key on wire JSON → decode error on both Rust (`serde`) and Swift (`ServerMessage(line:)`).
- Both `sentence` and `machine` `null` → rejected where foreign input enters: Rust `Error::from_wire` and Swift `ServerMessage(line:)`.
- Pre-64 client meeting a rev-64 server → cannot read the refusal; Swift 63 says "Update the client." (see `.lf/scratch/questions.md` #2; no dual-shape shim).
- Rev-64 `lf` meeting a rev-63 peer over SSH (laptop upgraded before the always-on Machine) → the peer's hello refusal is the only carrier of `incompatible` on this path (`Connection::start`, `machine/client.rs:408`; no `status` probe, no `welcome`), and it arrives in the old shape. `start` treats a hello answer that fails to parse (`serde_json::Error` in the chain) as `Error::new(Incompatible, …)` and hands it to `incompatible_on`, which probes the peer's version and writes the repair commands. This is the durable rule (an unreadable hello answer means the builds disagree), not a rev-63 shape reader, and it covers the next `error` shape change too. The local socket path already detects the mismatch from `status` in `open_for_work`.
- `command_answers` row with old error shape → deleted by migration; retrying the same idempotency key re-executes the previously refused request safely (`outcome_unknown` was never cached).

## Boundaries & security

- **Latency / size:** No additional round trips or allocations beyond one extra `Option<String>` on error frames; error frames remain well within `MAX_MESSAGE` (1 MiB).
- **Recovery:** Deleting `command_answers` rows where `error IS NOT NULL` is safe because only definite refusals were cached (`answers.rs:285` skips `OutcomeUnknown`); replaying a refused write either refuses again or succeeds if the precondition is now met.
- **Security / privacy:** No auth, credential forwarding, Tailscale/mobile access control, telemetry, or release-publishing paths change. Untrusted raw diagnostics (OS errors, SQLite strings, Git stderr, peer replies) stay isolated in `machine` and are rendered verbatim (`Text(verbatim:)`, never parsed as Markdown). `lf security-review` is not required.

## What goes

**Deleted in this change:**
- `engine::Error.message` field and every `error.message = format!(…)` / `refusal.message = format!(…)` mutation.
- The `"; inspect the affected work before retrying"` suffix in `Error::outcome_unknown` and `engine/launch.rs`.
- `ServerMessage::Error.message` wire field.
- Swift `ServerError.message`, `ServerError.uncertainOutcome`, and the `mayHaveHappened` heuristic inside `ServerError.failure`.
- String matching on `"cursor_expired"` in `SessionTranscriptStream.swift`, `SessionTranscriptStore.swift`, `served_reads.rs`, and their Swift test doubles.
- `FailureTextTests.uncertainWriteKeepsItsDiagnosticVerbatim`'s Swift-generated guidance assertion (replaced by fixture-backed `ServerProtocolTests` and `FailureTextTests` verifying stored `FailureText`).
- No dual-shape decoder and no `message` field kept alongside `sentence`/`machine`.

**Exclusions (out of scope):**
- Other string-typed failure fields on the wire: `launch_error`, `WorkReadiness.error`, `MachineMobileStatus.error`, `SubscriptionFrame.unavailable`, `RunStep.error`. Same pattern, separate Tasks.
- Legacy rev-1 shim `refuse_revision_one` in `service.rs`.
- Static lint rejecting backticks inside Rust `Error::new` literals.

## Passes

Land as one indivisible PR (Rust type, wire revision 64, schema, fixtures, migration, and Swift decoder move together).

1–2. **Built in `0207c21a74`.** Rust, protocol 64, shared fixtures/schema, migration, upgrade note and both JavaScript readers moved together. 126 focused Rust tests passed including SSH revision skew, checkout relocation, and transcript expiry. Isolated CLI/server and JS checks passed. Use `uv run --no-project --python /opt/homebrew/bin/python3.14 python scripts/check_migrations.py` here (SQLite 3.54.1).
3. **Built in `45ce8820d0`.** Swift speaks 64 and preserves sentence/diagnostic provenance through pairing, terminal startup, checkout and reconnect, using only typed fields for request decode failures and cursor recovery. 132 focused Swift tests passed in 11 suites (including callout fonts), repo rules passed, iOS sources syntax-checked. Simulator verification follows.
4. **Verified in `6bbd7c332e` and `c6fc8bc4fb`.** Restored Controls spacing and corrected the pairing capture’s dark palette. Inspected all three Desktop themes, live server frames, CLI revision skew, and iPhone Waiting and pairing captures. See Demo observations for coverage limits.

5. **CI repair in `01f8314884`.** Both theme conflicts and the two-Machine SSH refusal now check `sentence`. All three and the graph validation diagnostic passed locally. Desktop QA should run the requested full local Swift suite with `scripts/test_desktop.sh` before review-and-publish republishes PR #2463. Keep `machine` and defer the `outcome_unknown` / `PendingChanges` follow-up until CI is green.

## Visual Intent

- **Chrome budget.** Zero chrome added or removed. Failures stay inside their existing `StateView`, `InlineCallout`, and `MissingCheckoutCallout` slots.
- **Hierarchy.** In a failed pane or callout, the title leads, Loopflow's plain-text `sentence` follows in `Typography.meta`, and verbatim `machine` bytes or copyable commands recede beneath in `Typography.mono` with `.textSelection(.enabled)`. Server refusals that were all-mono now lead with prose; machine-only failures stay mono.
- **Surfaces and themes.** Reuses `StateView`, `InlineCallout`, and `FailureText.inlineText` (now public for the iPhone pairing form). No new colors, tones, or controls.
- **Visual verification.** Add a sentence-plus-machine `InlineCallout` specimen to `DesignCatalogView.swift`, run `uv run python scripts/loopflow-dev.py screenshots --catalog` and `screenshots`, and inspect failure callouts (catalog specimen, missing checkout, routing unavailable, session transcript refusal) in Loopflow Dark, Loopflow Light, and Terracotta, plus Simulator capture of the iPhone connection failure.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Uncertain-write guidance has no single owner** (built concept review, `ee3eef6c3a`). Swift used to lead every `outcome_unknown` with one warning by code; that is deleted and `Error::outcome_unknown` now writes it. Nine producers set the code with `Error::new` and skip the warning: `answers.rs` `unconfirmed`, `ops/task.rs:3266`, `ops/run/admission.rs:81,312,340`, `engine/creation.rs:361`, `desktop/shells.rs:108`, `machine/ssh.rs:276` (went through `outcome_unknown` on main), and `server/service.rs:2317`, which also puts a raw delivery failure in `sentence`. Exposure is narrow: `PendingChanges` writes its own notice by code and never shows the server's sentence or diagnostic, and `TerminalLink` prepends its own guidance, so only surfaces rendering `FailureText(error)` directly lose the warning. Demo step 3 therefore holds for the frame and for panes that render it, not for the notice after an ordinary Desktop edit. Separate outcome, no wire change: no `Error::new(ErrorCode::OutcomeUnknown, …)` outside `engine/mod.rs`, a constructor form that takes authored words and appends the inspect instruction, and `PendingChanges` showing the server diagnostic under its notice. About ten Rust sites and two Swift readers.
- **The join rule now lives in four places**, not two: the JavaScript readers (`page/runtime.js` `serverErrorLine`, `harness/server_connection.js`) repeat it and the both-null check, unpinned by the shared fixture.
- **`check_migrations.py` under SQLite 3.50.4** fails at main's `nullable_issue_identifier.sql` (see `.lf/scratch/qa-accept.log`); it passes with the Python 3.14 invocation in Passes. Left to CI.
- **`machine` names two things in one frame.** Built evidence for the open question: `docs/server.md` needed "The Machine ID belongs in `data.machine_id`", and `machine/ssh.rs:276-278` reads `Error::new(code, sentence).because(detail).with(machine_error_data(&self.machine))`. Recommendation unchanged: keep. The field and the Machine noun share a word (`CheckoutRefusal.machine` vs `.failure.machine`; `"machine"` beside `data.machine_id`; `Error::machine(…)` inside `machine/client.rs`). Writing `docs/server.md` surfaced this directly: on every request and `FleetState` example `"machine"` is a Machine ID, while on `error` frames `"machine"` holds diagnostic bytes right beside `data.machine_id`. Open question before rev 64 ships: keep `"machine"` (matching Swift `FailureText`) or rename to `"verbatim"` across wire, Rust, and Swift before the revision bump? Cost: a Swift rename across ~26 `.machine(` constructions plus design-system parameters and tests; renaming after revision 64 ships costs another revision bump.
- **Most refusals still arrive as `machine`.** Of ~170 `Error::new` sites about 33 pass a literal; 31 `Error::refused` and 18 `Error::written` fallbacks carry `anyhow` text that Loopflow mostly wrote itself (`bail!`). They classify as `machine`, so `machine` in practice means "not vouched for as prose", and those refusals stay mono as they are today. The change is monotone. Moving a `bail!` to a typed `Error::new` is per-site follow-up, not this Task.
- **Commands have no structure.** With backticks stripped, CLI stderr loses the delimiters a terminal reader uses to see where a command ends, and Desktop offers no one-click copy. A `commands` list on the frame would serve both. Separate outcome: new wire field, third `FailureText` part, new `InlineCallout` slot.
- **The one-line join lives twice.** Rust `Display` and Swift `FailureText.line` both implement the `.!?` rule. Pin them to the same expected line from `error_outcome_unknown.json` in each language's fixture test rather than adding a `line` field to the wire.
- **The unreadable hello answer is discarded** (built concept review, `a598804ff3`). `client::decode_welcome` is now the one owner of "an unreadable hello answer means the builds disagree" on both SSH paths, and it keeps neither the line nor the parse error. Right for a rev-63 peer; for any other first line (a login script printing to stdout on the peer) the person is told to update with no evidence shown. No observed case. If one appears: `.because(parse error)` in `decode_welcome`, and `older_hello_refusal_names_the_peer_build_and_repairs_on_both_ssh_paths` stops asserting `machine.is_none()`.
- **PR #2463 `task-installation` at `a598804ff3`** failed on HTTP 502 while `tests/e2e/repository_upgrade.py --fetch-prior` downloaded the prior release; rerun, not a code finding. Swift suites were still queued.
- **Swift 64 meeting a rev-63 server** says "Update the client." when the server is the stale side. Same class as question 2; Desktop ships with its server, Mobile can lag only the other way.

## Demo observations

- The Task rename assumption in the live demo fails on this branch. The CLI's `lf work update <ID> --title …` uses a direct planning edit and prints SQLite's error chain for a lock. Server `work.update` accepts notes/rank, not title. A notes edit while a second connection holds `BEGIN IMMEDIATE` produced `outcome_unknown` with the planned guidance and `sqlite error: database is locked`. Keep the direct editor out of the ServerError contract.
- The pinned `run.continue` Desktop sends returned both checkout_missing shapes. On the same unsearchable checkout, unpinned `run.admit` first reads the placement config and can fail there with an untyped diagnostic. This is before the checkout check. Do not bypass placement to test the callout.
- A live registration with a match supplies the short sentence and Reconnect action. The full server sentence with `lf repo --relocate` is shown without a matching registration. CLI `lf run` printed the entire sentence, and the permission error after it when the checkout was unreadable.
- The revision 64 CLI reached a separate, installed revision 63 server through a local SSH stand-in with two temporary homes. The CLI printed the peer's version, `lf machine update studio` and `lf install --revision 8f36c8f97`. These are the commands produced by `repair_commands` for a revision-pinned build. No installation ran. Repro in `.lf/scratch/peer.py`.
- Inspected Desktop captures of the four actual replies in `.lf/scratch/live/demo-*.png` (from `live.py` and `frames.sh`), plus the offscreen routing, Session and checkout scenes in `.lf/scratch/view/`. The first full Desktop capture timed out on an unrelated Work window AX label while iOS compiled. The same Work scene isolated with its original deadline passed at both widths in all three themes (`.lf/scratch/screenshots/work/`). This does not establish full-suite reliability.
- Nine focused iOS Simulator tests passed. Inspected the three themed Waiting failures and the Brief diagnostic. The supplemental pairing run seeded the upgrade frame and passed with the shared theme helper. See `.lf/scratch/screenshots/failed-pairing/`. Light and dark show the full instruction. At accessibility3 the rest is below the fold and the still image does not exercise scrolling. All temporary capture edits were removed.
