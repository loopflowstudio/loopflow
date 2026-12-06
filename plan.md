# Plan: Codex Read-Only App-Server Live Delta Tap (`1c4035`)

## Outcome & demo

Interactive Codex Sessions project strictly ephemeral, tightly bounded mid-turn prose, reasoning, and tool-output movement (`in_flight`) onto `session.transcript` reads on Desktop, iPhone, and `lf session transcript --follow`, without persisting deltas to disk/SQLite and without ever entering the live conversation byte or approval path. Canonical rollout items cleanly replace `in_flight` as they flush; disconnect, thread/incarnation change, or unsupported protocol immediately clears `in_flight` to `null`. Claude, Antigravity, OpenCode, and Pi remain graceful no-ops (`in_flight: null`).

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
  - Every ephemeral delta carries `(endpoint_incarnation, thread_id, turn_id, item_id)`.
- **Affected surfaces & consumers:**
  - `rust/loopflow-execution/src/harness/codex_connection.rs` — bounded read-only `connect_live_observer` handshake (`WebSocketConfig` capped at 4 MiB, `initialize` + `thread/loaded/list` + `thread/resume { excludeTurns: true }`).
  - `rust/loopflow-execution/src/harness/codex_live_tap.rs` (new) — `CodexEndpointIncarnation`, `CodexTapTarget`, `CodexLiveTurn`, bounded delta reducer, ref-counted async tap manager on `crate::runtime::handle()`, and kill-tap regression tests.
  - `rust/loopflow-execution/src/observe.rs` — `Fact::CodexLiveTap`, `Answer::CodexLiveTap`, push-driven `FactSlot` updates, RAII `CodexTapGuard` in `Hold`, headroom adjustment in `transcript_request` (`PAGE_BYTES - 40 * 1024`).
  - `rust/loopflow-model/src/contract/session_transcript.rs` & `swift/Loopflow/Models/Contract/SessionTranscriptContract.swift` — zero-default `TranscriptInFlight`, `TranscriptInFlightItem`, `TranscriptInFlightContent`, and required-nullable `in_flight` field (placed on `9487f4`'s nested `conversation` once synced onto `main`, or `SessionTranscriptPage` if `9487f4` has not landed yet).
  - `rust/loopflow-execution/src/transcript/page.rs` — tail-only (`before.is_none()`) interactive Codex projection, canonical `native_id` deduplication/replacement, `Ended`/`Interrupted` suppression, and defense-in-depth `PAGE_BYTES` clamp.
  - `rust/loopflow/src/lf/commands/session_transcript.rs` — CLI text renderer prints ephemeral `In flight` section when present.
  - `tests/fixtures/dto/session_transcript.json`, `tests/fixtures/dto/server_schema.json`, Rust contract tests, and Swift test fixtures (`SessionTranscriptStreamTests.swift`, `SessionChatTests.swift`, `SessionTranscriptWindowTests.swift`, `DTOFixtureTests.swift`).
- **Harness & launch mode matrix (`HarnessKind::ALL`):**
  - **Codex interactive (chat & interactive work sessions):** Attaches passively iff `session.interactive && saved.completed_at.is_none() && saved.thread == active.thread`, socket exists, thread is in `thread/loaded/list`, and `thread/resume { excludeTurns: true }` succeeds.
  - **Codex headless (Graph/work steps) & external raw Codex:** `session.interactive == false` or `saved_session_connection` is `None` → `in_flight: null`, no socket opened.
  - **Claude, Antigravity, OpenCode, Pi (interactive & headless):** No side tap attempted → `in_flight: null`, canonical block flushes unchanged, zero errors.
- **Absent/error semantics:** Missing socket, ended process, unloaded thread, unsupported Codex protocol, malformed frame, disconnect, or `threadId`/incarnation mismatch all yield `in_flight: null` without degrading `source_state` or failing the canonical transcript read.

## Boundaries & security

- **Zero-middleman invariant:** After `thread/resume`, the tap socket is strictly receive-only. It never responds to or rejects any `ServerRequest`, never calls `turn/*` or mutating `thread/*` RPCs, and never loads an unloaded thread.
- **Wire & memory bounds (well under 1 MiB Machine control limit):**
  - `SessionTranscriptPage` remains hard-capped at `PAGE_BYTES = 256 KiB`.
  - `CodexLiveTurn` caps at `MAX_IN_FLIGHT_ITEMS = 8`, `MAX_ITEM_PREVIEW_BYTES = 4 KiB` per item (head for prose/thought matching canonical `TranscriptText`; tail for streaming command/tool output so live output stays visible, always UTF-8 char-boundary safe with exact `total_bytes` + `truncated`), and `MAX_IN_FLIGHT_BYTES = 16 KiB` total serialized.
  - `observe::transcript_request` reserves `40 KiB` headroom (`PAGE_BYTES - 40 * 1024`), and `session_transcript_page` clamps/drops `in_flight` before the `PAGE_BYTES` check so an ephemeral preview can never fail a canonical read.
  - Tap WebSocket config caps frames/messages at `4 MiB` (preventing unbounded memory on side channel).
- **Fan-out & lifecycle bounds:** One shared `CodexLiveTap` per `(endpoint_incarnation, thread_id)` across all Desktop/iPhone/CLI subscribers via `observe::Cache` ref-counted `Hold`. Rapid token deltas coalesce at ~100 ms before waking `FactSlot` watchers (paired with `read_stream`'s `QUIET = 100 ms` / `BURST = 250 ms`); item/turn lifecycle and disconnect wake immediately. Bare one-shot reads (`read_once`) never spawn a tap. Dropping the last subscriber cancels the tap task and closes the socket immediately.
- **Retry & recovery:** Disconnect/EOF clears `in_flight` immediately. Transient startup races (`NotLoaded` / `no rollout found`) retry with bounded exponential backoff (`1s → 2s → 4s → 10s`); `Unsupported` protocol or `NotFound`/`ConnectionRefused` (gone socket) stop cleanly without hot-looping until a new incarnation appears.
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
- Create `rust/loopflow-execution/src/harness/codex_live_tap.rs` with `CodexEndpointIncarnation`, `CodexTapTarget`, `CodexLiveTurn`, bounded delta reducer, strictly read-only receive loop (ignoring all `ServerRequest`s), and ref-counted `CodexTapManager` on `crate::runtime::handle()`.
- Write deterministic mock multi-client Unix WebSocket tests + real `codex app-server` kill-tap test (`LF_REQUIRE_REAL_CODEX=1`) proving:
  - Mid-approval and mid-generation tap kill leaves primary client undisturbed.
  - Unloaded thread never triggers `thread/resume`; unsupported protocol fails closed.
  - Multi-thread isolation, `(endpoint_incarnation, thread_id, turn_id, item_id)` binding, tight byte/item bounds, and immediate disconnect discard.

### Pass 2: `observe::Cache` push integration & shared subscription lifecycle
- Wire `Fact::CodexLiveTap(CodexTapTarget)` + `Answer::CodexLiveTap(Option<Arc<CodexLiveTurn>>)` + RAII `CodexTapGuard` in `Hold` inside `rust/loopflow-execution/src/observe.rs`.
- Adjust `observe::transcript_request` headroom (`PAGE_BYTES - 40 * 1024`) and expose `observe::codex_live_tap(&CodexTapTarget)`.
- Add `observe` tests proving: one shared tap across concurrent subscribers, zero tap spawn on `read_once`, push wakeup on delta/disconnect, and immediate tap teardown when last subscriber drops or target incarnation/thread changes.

### Pass 3: Sync with `main` (`9487f4`) & wire `in_flight` onto `session.transcript`
- Check/sync onto `origin/main` so `SessionTranscriptPage` reflects `9487f4`'s nested `conversation` shape if landed.
- Add zero-default `TranscriptInFlight` / `TranscriptInFlightItem` / `TranscriptInFlightContent` and required-nullable `in_flight` to `rust/loopflow-model/src/contract/session_transcript.rs` and mirror in `swift/Loopflow/Models/Contract/SessionTranscriptContract.swift` (touching zero files in `swift/Loopflow/Views/Chat/`).
- Project `in_flight` in `rust/loopflow-execution/src/transcript/page.rs` for tail reads of live interactive Codex Sessions with canonical `native_id` deduplication, `Ended`/`Interrupted` suppression, and `PAGE_BYTES` safety clamp; update CLI renderer in `rust/loopflow/src/lf/commands/session_transcript.rs`.
- Update `tests/fixtures/dto/session_transcript.json`, `tests/fixtures/dto/server_schema.json`, Rust/Swift DTO round-trip tests, and add `HarnessKind::ALL` no-op + canonical-replacement tests in `rust/loopflow-execution/src/transcript/page/tests.rs`.
