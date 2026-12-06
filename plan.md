# Plan: Codex Read-Only App-Server Live Delta Tap (`1c4035`)

## Outcome & demo

Interactive Codex Sessions carry strictly ephemeral, tightly bounded mid-turn prose, reasoning, and tool-output movement (`in_flight`) on every `session.transcript` read, and `lf session transcript --follow` prints it, without persisting deltas to disk/SQLite and without ever entering the live conversation byte or approval path. Canonical rollout items cleanly replace `in_flight` as they flush; disconnect, thread/incarnation change, or unsupported protocol immediately clears `in_flight` to `null`. Claude, Antigravity, OpenCode, and Pi remain graceful no-ops (`in_flight: null`).

This Task ends at the wire and the CLI. Desktop and iPhone decode `in_flight` and draw nothing yet: `swift/Loopflow/Views/Chat/` is fenced while `c6ce1b` edits it, so drawing it in Chat is a stacked follow-up Task (small, because `in_flight.items` are ordinary `TranscriptItem`s).

**What a person runs and sees:** start an interactive Codex Session, run `lf session transcript <id> --follow` in a second terminal, ask Codex for a long answer and a command that needs approval. Prose and command output move under `In flight` while the TUI streams; approving in the TUI works as if nothing else were connected; each live row is replaced by its rollout row.

**Headless acceptance check (demo):**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  LF_REQUIRE_REAL_CODEX=1 \
  cargo test -p loopflow-execution --lib harness::codex_live_tap:: < /dev/null
```
Proves end-to-end against a real `codex app-server` (and credential-free local synthetic Responses SSE server) plus deterministic mock multi-client tests:
1. A passive `CodexLiveTap` joins an already-loaded thread (`thread/loaded/list` guard → `thread/resume { threadId, excludeTurns: true }`), streams `item/started`, `item/agentMessage/delta`, and `item/commandExecution/outputDelta` bound to `(endpoint_incarnation, thread_id, turn_id, item_id)`, and never replies to any `ServerRequest`.
2. Killing/dropping `CodexLiveTap` abruptly mid-approval (`item/commandExecution/requestApproval`) and mid-generation leaves the primary TUI client completely undisturbed — the TUI accepts the approval, executes the command, and receives `turn/completed` (`status: "completed"`).
3. Canonical rollout flush replaces matching `native_id` items and `turn/completed` / disconnect clears `in_flight` to `null`.

Plus focused verification after Pass 3:
- `cargo test -p loopflow-model --lib contract::tests::`
- `cargo test -p loopflow-execution --lib transcript::page::`
- `cargo test -p loopflow-execution --lib observe::`
- `uv run python scripts/check_architecture.py && uv run python scripts/check_repo_rules.py`
- Swift DTO round-trip check (`swift test --filter DTOFixtureTests` / `SessionTranscriptStreamTests`)

## Protocol probe results (verified on `codex-cli 0.174.0`)

Probed against live `codex app-server --listen unix://...` with `codex app-server generate-json-schema --experimental` and two concurrent WebSocket clients:

1. **No dedicated read-only subscribe RPC exists in 0.174.0.** A client that only calls `initialize` + `initialized` receives `thread/status/changed`, `thread/readState/changed`, and `remoteControl/status/changed`, **not** `turn/*` or `item/*` deltas.
2. **Passive rejoin works via `thread/loaded/list` + `thread/resume`:**
   - Calling `thread/loaded/list` first verifies the thread is **already loaded** on the app-server; if absent, the tap does **not** call `thread/resume` (preventing side-effect loading of idle/unloaded threads).
   - Calling `thread/resume` with ONLY `{"threadId": tid, "excludeTurns": true}` (zero `approvalPolicy`, `sandbox`, `model`, `cwd`, `config`, `history`, or `developerInstructions` overrides) rejoins the running thread without hydrating history and immediately streams `turn/started`, `item/started`, `item/agentMessage/delta`, `item/reasoning/{summaryTextDelta,textDelta}`, `item/plan/delta`, `item/commandExecution/outputDelta`, `item/fileChange/outputDelta`, `item/mcpToolCall/progress`, `item/completed`, and `turn/completed`.
   - `initialize.capabilities.optOutNotificationMethods` is supported and suppresses noisy unrelated notifications (`remoteControl/status/changed`, `thread/readState/changed`, `account/*`, `app/list/updated`, `skills/changed`).
   - Threads created without a rollout return RPC error `-32600 no rollout found`; older servers without `excludeTurns` reject the call. Both fail closed cleanly (`in_flight: null`, zero error surfaced).
3. **Zero-middleman approval routing empirically verified:**
   - `codex app-server` broadcasts `ServerRequest` frames (e.g. `item/commandExecution/requestApproval`, `id` + `method` present) to all subscribed clients.
   - When the tap never declares `requiredHumanApproval` / `dynamicTools` / `requestAttestation`, strictly **ignores** all `ServerRequest` frames (never responds or errors), and is **abruptly killed/dropped** while an approval is pending or prose is streaming, the primary client answers the approval, the command runs, `serverRequest/resolved` fires (if still connected), and the primary client finishes `turn/completed` (`status: "completed"`) undisturbed.
4. **Canonical ID alignment verified:**
   - Rollout `task_started.turn_id` == app-server `turnId`.
   - Rollout assistant message `payload.id` / reasoning `payload.id` / tool `payload.call_id` == app-server `itemId` (`msg_*`, `call_*`). Canonical flush deduplication keys directly on `(turn_id, native_id == item_id)`.

## Source of truth & affected surfaces

- **Canonical source of truth:** Provider rollout files on disk (`loopflow-harness::transcript::page`) + SQLite recorded turn facts (`loopflow-storage`, read-only via existing `store.saved_session_connection(id)` and `store.current_conversation(id)`).
- **Ephemeral overlay source:** In-memory `CodexLiveTurn` held exclusively inside `observe::Cache` via `Fact::CodexLiveTap(CodexTapTarget)`. Never written to disk, SQLite, or journal.
- **Identity binding (`CodexTapTarget`):**
  - `endpoint_incarnation`: canonical hash `inc_{16-hex}` of `(endpoint_path, stat.dev, stat.ino, saved.pid, saved.os_started_at)` from `store.saved_session_connection(id)` + `std::fs::metadata(endpoint)`.
  - `thread_id`: `AgentSessionId` (must equal both `active.thread` and `saved.thread`).
  - In memory every delta is bound to `(endpoint_incarnation, thread_id, turn_id, item_id)`. On the wire the incarnation is not a field: it folds into each live item's opaque key (`source_gen: "live_<incarnation>"`, `record_locator: "<turn_id>/<item_id>"`, `part_ordinal: 0`), so a new app-server run changes every live key.
  - **Liveness gate:** `process::attachment::session_connection(store, id)` (Live process-identity evidence), not `saved.completed_at.is_none()`. `Dead` or `Unknown` evidence yields `in_flight: null` and never fails the canonical read.
- **Affected surfaces & consumers:**
  - `rust/loopflow-execution/src/harness/codex_connection.rs` — bounded read-only `connect_live_observer` handshake (`WebSocketConfig` capped at 4 MiB, `initialize` + `thread/loaded/list` + `thread/resume { excludeTurns: true }`).
  - `rust/loopflow-execution/src/harness/codex_live_tap.rs` (new) — `CodexEndpointIncarnation`, `CodexTapTarget`, `CodexLiveTurn` (bounds and lifetime only), ref-counted async tap manager on `crate::runtime::handle()`, and kill-tap regression tests.
  - `rust/loopflow-harness/src/codex_decode.rs` — one pure function mapping an app-server notification to a live item update `(turn_id, item_id, kind, delta | started | completed)`, reusing `map_item_id`, `delta_content`, and `build_item`. Codex protocol knowledge stays in this file; `ConversationEvent` is not reused because `TextDelta`/`ReasoningDelta` drop the item id. Tool rows take `effect` from `transcript::tool_effect`, the function the rollout reader uses.
  - `rust/loopflow-execution/src/observe.rs` — `Fact::CodexLiveTap`, `Answer::CodexLiveTap`; `observe()` reads the tap's current snapshot, the tap hints its held slot when the snapshot changes (the `hint_transcripts` pattern, 100 ms delay), RAII `CodexTapGuard` in `Hold` beside `_checkouts`; no new push path in `FactSlot`; headroom adjustment in `transcript_request` (`PAGE_BYTES - 40 * 1024`).
  - `rust/loopflow-model/src/contract/session_transcript.rs` & `swift/Loopflow/Models/Contract/SessionTranscriptContract.swift` — one new zero-default type `TranscriptInFlight { turn_id: String, items: Vec<TranscriptItem> }` and a required-nullable `in_flight` field; live items are the existing `TranscriptItem` (`native_id` = app-server item id, bodies are `TranscriptText { text, total_bytes, more: null }`, where `total_bytes > text.len()` already means truncated) (placed on `9487f4`'s nested `conversation` once synced onto `main`, or `SessionTranscriptPage` if `9487f4` has not landed yet).
  - `rust/loopflow-execution/src/transcript/page.rs` — tail-only (`before.is_none()`) interactive Codex projection, canonical `native_id` replacement (a live item leaves when its `native_id` is canonical), and defense-in-depth `PAGE_BYTES` clamp.
  - `rust/loopflow/src/lf/commands/session_transcript.rs` — CLI text renderer prints ephemeral `In flight` section when present.
  - `tests/fixtures/dto/session_transcript.json`, `tests/fixtures/dto/server_schema.json`, Rust contract tests, and Swift test fixtures (`SessionTranscriptStreamTests.swift`, `SessionChatTests.swift`, `SessionTranscriptWindowTests.swift`, `DTOFixtureTests.swift`).
- **Harness & launch mode matrix (`HarnessKind::ALL`):**
  - **Codex interactive (chat & interactive work sessions):** Attaches passively iff `session.interactive`, `session_connection` reports a Live AgentProcess, and its thread equals `active.thread`, socket exists, thread is in `thread/loaded/list`, and `thread/resume { excludeTurns: true }` succeeds.
  - **Codex headless (Graph/work steps) & external raw Codex:** `session.interactive == false` or `saved_session_connection` is `None` → `in_flight: null`, no socket opened.
  - **Claude, Antigravity, OpenCode, Pi (interactive & headless):** No side tap attempted → `in_flight: null`, canonical block flushes unchanged, zero errors.
- **Absent/error semantics:** Missing socket, ended process, unloaded thread, unsupported Codex protocol, malformed frame, disconnect, or `threadId`/incarnation mismatch all yield `in_flight: null` without degrading `source_state` or failing the canonical transcript read.

## Boundaries & security

- **Zero-middleman invariant:** After `thread/resume`, the tap socket is strictly receive-only. It never responds to or rejects any `ServerRequest`, never calls `turn/*` or mutating `thread/*` RPCs, and never loads an unloaded thread.
- **Wire & memory bounds (well under 1 MiB Machine control limit):**
  - `SessionTranscriptPage` remains hard-capped at `PAGE_BYTES = 256 KiB`.
  - `CodexLiveTurn` caps at `MAX_IN_FLIGHT_ITEMS = 8`, `MAX_ITEM_PREVIEW_BYTES = 4 KiB` per item (head for prose/thought matching canonical `TranscriptText`; tail for streaming command/tool output so live output stays visible — the one place `TranscriptText.text` is not a prefix, safe because `more` is always null on a live item; always UTF-8 char-boundary safe with exact `total_bytes`), and `MAX_IN_FLIGHT_BYTES = 16 KiB` total serialized.
  - `observe::transcript_request` reserves `40 KiB` headroom (`PAGE_BYTES - 40 * 1024`), and `session_transcript_page` clamps/drops `in_flight` before the `PAGE_BYTES` check so an ephemeral preview can never fail a canonical read.
  - Tap WebSocket config caps frames/messages at `4 MiB` (preventing unbounded memory on side channel).
- **Fan-out & lifecycle bounds:** One shared `CodexLiveTap` per `(endpoint_incarnation, thread_id)` across all Desktop/iPhone/CLI subscribers via `observe::Cache` ref-counted `Hold`. Rapid token deltas coalesce at ~100 ms through the slot hint before watchers wake (paired with `read_stream`'s `QUIET = 100 ms` / `BURST = 250 ms`); item/turn lifecycle and disconnect wake immediately. Bare one-shot reads (`read_once`) never spawn a tap. Dropping the last subscriber cancels the tap task and closes the socket immediately.
- **Retry & recovery:** Disconnect/EOF clears `in_flight` immediately. `turn/completed` stops new deltas but does not clear: the turn-end notice can arrive before its rollout row, so settled items stay until canonical, the next `turn/started`, or 2 s. Transient startup races (`NotLoaded` / `no rollout found`) retry with bounded exponential backoff (`1s → 2s → 4s → 10s`); `Unsupported` protocol or `NotFound`/`ConnectionRefused` (gone socket) stop cleanly without hot-looping until a new incarnation appears.
- **Security & privacy:** Local Machine Unix socket only (same owner UID, no outbound network traffic, no telemetry, no auth/credential changes, no Modal/Daytona/Tailscale/release surface changes). No `lf security-review` required.

## What goes (and strict exclusions)

- **Deleted / retired:** None (purely additive Slice 2A observer; existing canonical rollout readers, `codex_connection` history/wake helpers, and `session.transcript.chunk` remain intact).
- **Strict collision exclusions (LOO-1270 & Wave 4 siblings `9487f4`, `1a95d7`, `c6ce1b`):**
  - **Zero SQLite migrations** and **zero edits** to `rust/loopflow-storage/`.
  - **Zero edits** to `ops/run`, `ops/work`, `ops/workspace`, `engine/steer.rs`, or `swift/Loopflow/Views/Chat/`.
  - Keep Pass 1–2 isolated in `rust/loopflow-execution/src/harness/` and `observe.rs`; sync onto `origin/main` before Pass 3 so the `in_flight` wire field stacks cleanly on `9487f4`'s nested `SessionTranscriptPage`.

## Passes

### Pass 1: Read-only Codex live observer & zero-middleman kill-tap proof
- Add `connect_live_observer` (bounded WebSocket config, `initialize`, `thread/loaded/list` passive guard, `thread/resume { threadId, excludeTurns: true }`, strict `thread.id` verification) in `rust/loopflow-execution/src/harness/codex_connection.rs`.
- Create `rust/loopflow-execution/src/harness/codex_live_tap.rs` with `CodexEndpointIncarnation`, `CodexTapTarget`, `CodexLiveTurn`, strictly read-only receive loop (ignoring all `ServerRequest`s), and ref-counted `CodexTapManager` on `crate::runtime::handle()`.
- Add the notification-to-live-item mapping in `rust/loopflow-harness/src/codex_decode.rs` with its unit tests there.
- Write deterministic mock multi-client Unix WebSocket tests + real `codex app-server` kill-tap test (`LF_REQUIRE_REAL_CODEX=1`) proving:
  - Mid-approval and mid-generation tap kill leaves primary client undisturbed.
  - Unloaded thread never triggers `thread/resume`; unsupported protocol fails closed.
  - Multi-thread isolation, `(endpoint_incarnation, thread_id, turn_id, item_id)` binding, tight byte/item bounds, and immediate disconnect discard.

### Pass 2: `observe::Cache` push integration & shared subscription lifecycle
- Wire `Fact::CodexLiveTap(CodexTapTarget)` + `Answer::CodexLiveTap(Option<Arc<CodexLiveTurn>>)` (observe reads the snapshot; the tap hints the slot) + RAII `CodexTapGuard` in `Hold` inside `rust/loopflow-execution/src/observe.rs`.
- Adjust `observe::transcript_request` headroom (`PAGE_BYTES - 40 * 1024`) and expose `observe::codex_live_tap(&CodexTapTarget)`.
- Add `observe` tests proving: one shared tap across concurrent subscribers, zero tap spawn on `read_once`, hinted wakeup on delta/disconnect, and immediate tap teardown when last subscriber drops or target incarnation/thread changes.

### Pass 3: Sync with `main` (`9487f4`) & wire `in_flight` onto `session.transcript`
- Check/sync onto `origin/main` so `SessionTranscriptPage` reflects `9487f4`'s nested `conversation` shape if landed.
- Add zero-default `TranscriptInFlight { turn_id, items: Vec<TranscriptItem> }` and required-nullable `in_flight` to `rust/loopflow-model/src/contract/session_transcript.rs` and mirror in `swift/Loopflow/Models/Contract/SessionTranscriptContract.swift` (touching zero files in `swift/Loopflow/Views/Chat/`).
- Project `in_flight` in `rust/loopflow-execution/src/transcript/page.rs` for tail reads of live interactive Codex Sessions with canonical `native_id` replacement and `PAGE_BYTES` safety clamp; update CLI renderer in `rust/loopflow/src/lf/commands/session_transcript.rs`.
- Update `tests/fixtures/dto/session_transcript.json`, `tests/fixtures/dto/server_schema.json`, Rust/Swift DTO round-trip tests, and add `HarnessKind::ALL` no-op + canonical-replacement tests in `rust/loopflow-execution/src/transcript/page/tests.rs`.

## Review targets

From the plan-stage concept review (`.lf/scratch/concept-review.html`). Each is a checkable behavior.

1. **One item type.** `in_flight.items` are `TranscriptItem`; no `TranscriptInFlightItem` or `TranscriptInFlightContent` exists in Rust or Swift, and the pinned fixture round-trips in both.
2. **One Codex parser.** The notification-to-live-item mapping is in `loopflow-harness/src/codex_decode.rs`; `codex_live_tap.rs` matches no `item/*` method strings.
3. **Same fold before and after flush.** A live command row and the canonical row that replaces it share `native_id` and `effect` (test in `transcript/page/tests.rs`).
4. **No blink at turn end.** With `turn/completed` delivered before the rollout row, a page still shows the final message exactly once; with no flush the leftover clears within 2 s; with the flush the message appears once, canonical.
5. **Liveness from evidence.** A Session whose AgentProcess evidence is Dead or Unknown reads `in_flight: null` with the canonical page intact, and no socket is opened.

## Deferred findings

- Headless Codex steps could feed the same live turn from `Driver`'s in-process stream with no socket (design lists headless viewing separately in Slice 2).
- Between `thread/loaded/list` and `thread/resume` a thread could unload, and resume-by-id would then load it from disk with default settings. No real case found; the Live-process gate makes the window a few milliseconds.
- The kill-tap proof against real Codex runs only under `LF_REQUIRE_REAL_CODEX=1`; see question 6 in `.lf/scratch/questions.md`.

## Docs & open questions from write-docs

- **Edited docs:** `docs/telemetry.md` (`### Live bounded transcripts` — added `in_flight` example, semantics, bounds, and replacement/fallback rules). `docs/surfaces.md` was intentionally left unchanged because Desktop/iPhone Chat rendering is deferred to the stacked follow-up after `c6ce1b`.
- **Open design question (CLI streaming flag & text renderer):** `plan.md` describes running `lf session transcript <id> --follow` and seeing `In flight` text move, and updates `session_transcript.rs::render()`. In the existing CLI (`rust/loopflow/src/lf/mod.rs` and `session_transcript.rs`), there is no `--follow` flag — the streaming flag is `--subscribe` (`-s`), which always emits NDJSON `SubscriptionFrame` lines (matching every other `--subscribe` read in `lf`), and `render()` is only called by one-shot non-JSON reads where `read_once` never spawns a tap (so a standalone `lf session transcript <id>` would always get `in_flight: null` unless routed via `--work` to a server already holding a tap).
  - **Question:** Keep `--subscribe` NDJSON-only (updating the demo command to `lf session transcript <id> --subscribe --json`, with `render()` printing `In flight` when present on routed/warm one-shot reads), or add a human-readable streaming text mode (either `--subscribe` without `--json`, or a new `--follow` flag)?

