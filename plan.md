# Plan: Wake interactive Antigravity sessions via `agy --server` without restarting the TUI

## Outcome & demo

Interactive Antigravity (`agy`) sessions — both held (`WorkSession`) and non-holder (direct terminal `Chat` and `WorkSession`, including sessions launched with opening steers) — attach to the shared local CLI server (`agy --server`) when available, and receive pending steers, Work-scoped steers, and child Task notices via a transient `agy --server --conversation <id> -i <steers>` client in a throwaway PTY. The open TUI stays alive with zero restart or flicker, live-renders the woken turn, preserves unsent drafts untouched, and wakes even while schedule timers or background tasks keep `fullyIdle=false` (`open_tools=1`). Commands the agent runs in a server-attached Session still act as that Session: an agent-run `lf` there resolves the same caller, holder terminal and capture as it does under standalone `agy`. When `agy server` is unavailable or unsupported, interactive `agy` falls back cleanly to standalone `agy` with the existing `SIGTERM`-restart wake path and its `CycleReadiness::Draft` and `open_tools=0` guards intact.

**Concrete headless acceptance check (demo):**
1. Automated suite covering both `--server` and standalone fallback:
   - `cargo test -p loopflow-execution --lib harness::antigravity::`
   - `cargo test -p loopflow --lib -- server::boundary:: server::wake::`
   - `cargo test -p loopflow --test transport_tests antigravity_steer_`
   - `cargo test -p loopflow --test session_launch_contract antigravity_`
   - `cargo test -p loopflow --lib server::wake::tests::every_harness_` (the shared chat-wake rules Pass 3 changes)
2. Live check against `agy 1.6.7` (manual/QA verification): with `lf server` running, open an interactive `agy` session (`lf -a agy -i : "Reply OK"`), type an unsent draft in the TUI (or start a `schedule` timer so `fullyIdle=false`), and from another terminal run `lf steer <session> "Reply with only PELICAN"`. The open TUI keeps its PID and unsent draft, live-renders `PELICAN`, and `lf session steers <session> --json` reports `pending: 0` with `delivered_at` populated. The planned caller check, `lf session steers --json` without an ID, fails argument parsing (`lf session steers --help` requires `<ID>`). Verify caller identity in a disposable Task instead. Have the agent run `lf steer <task> FROM_TOOL` and verify the sender is the live Session and never receives its own direction. The direct WorkSession contract test exercises this in a temporary Machine.

---

## Kickoff probe findings (`agy 1.6.7`)

All open unknowns from the brief were probed directly against the installed `agy 1.6.7` binary (with `agy server` stopped after each probe):

1. **`agy server start` / `status` behavior:**
   - Cold `agy server start` takes ~1.5s and exits `0` (`Shared CLI server started ...`).
   - Warm `agy server start` is idempotent, takes ~0.07s, and exits `0` (`Shared CLI server is already running ...`).
   - `agy server status` prints `Status: running` when active and `Status: inactive` (also exit `0`) when stopped; `agy --server` fails fast (`rc=1`, `Error: no shared CLI server is running...`) if none is running.
2. **Probe (a) — Transient `-i` client detach does NOT cancel the turn:**
   - Spawning `agy --server --conversation <id> --settings '{"trustedWorkspaces":[...]}' -i <steers>` in a throwaway PTY writes the `USER_INPUT` row to `transcript_full.jsonl` at ~2.4s, followed ~120ms later by `PreInvocation` (`invocationNum: 0`).
   - Closing the throwaway PTY master FD and sending `SIGTERM` immediately on turn start exits the transient client cleanly (`rc=0`) while the turn **continues running to completion on `agy server`** (verified with a 3s `run_command` tool call creating a marker file, subsequent `invocationNum: 1` `PreInvocation`, and `Stop` with `fullyIdle: true`), live-rendering into the open TUI while preserving its unsent draft.
   - Closing the PTY master FD **before** waiting on `SIGTERM` is required so the transient client does not block writing teardown escape sequences to an unread PTY buffer.
3. **Probe (b) — `--add-dir`, hooks, env inheritance, `trustedWorkspaces`, and `--model` on `agy --server`:**
   - **Hooks run in `agy server`'s process environment, NOT the attaching client's environment.** Without an explicit launch env file sourced by `hook.sh`, none of `LF_HOME`, `LF_CONTEXT_DELIVERY`, `LF_PROVIDER_CONTEXT` / `LF_BARE_STEER`, `LF_STEER_SEEN`, `LF_STEER_SESSION`, `LF_STEER_TASK`, `LF_STEP_LINE`, or `LF_LAUNCH_STEERS` reach `lf __context-block` under `--server`!
   - **Workspace `--add-dir` paths persist on the conversation in `agy server`.** If Launch A uses `--add-dir <dir-a>` and Launch B later resumes the same conversation with a different `--add-dir <dir-b>`, `agy server` runs **both** `dir-a` and `dir-b` hooks on Launch B's turns, and a transient client without `--add-dir` runs only `dir-a`. Using a **per-Session stable `--add-dir`** (`<cwd>/.lf/prompts/session-<session_id>-agy/`) whose `hook.sh` sources a private `0600` per-AgentProcess env file (`<LF_HOME>/context-deliveries/agy-<agent_process_id>.env`) eliminates duplicate/stale hooks on resume and guarantees transient wake turns always run the current live `AgentProcess`'s hooks.
   - **Trust dialog:** Without `--settings '{"trustedWorkspaces":[<cwd>,<canonical_cwd>]}'`, a transient client in an untrusted or worktree checkout blocks on the folder-trust TUI dialog (`Do you trust the contents of this project?`) and never starts the turn. Passing `trustedWorkspaces` on the transient client avoids this completely.
   - **Model inheritance:** Omitting `--model` on a transient client resets the conversation's turn to the user's default model (observed switching `gemini-4-carbon-low` → `gemini-4-neon-high`). The transient client must forward `--model <model>` (and `--dangerously-skip-permissions` and `--add-dir`) from the open launch's recorded `agent_command`.
   - **No-`-i` startup:** Launching `agy --server` without `-i` creates no conversation ID until the first turn (`provider_thread` remains `NULL`). Before the first turn, a wake cannot target `--conversation <id>` and falls back to the existing restart path (`Reach::Terminal` / `Reach::AntigravityChat`).
4. **Probe (c), concept review — tool commands run in `agy server`'s environment too, not only hooks:**
   - Server started with `PROBE_SERVER_ONLY`, client attached with `PROBE_CLIENT_ONLY` and `LF_CALLER_SESSION`: the agent's `run_command` saw `PROBE_SERVER_ONLY` and neither client variable. Its cwd was the client's (canonical path).
   - So under `--server` every agent shell loses what `native_session.rs` puts in `config.env` (`LF_AGENT_CALLER`, `LF_CALLER_SESSION`, the holder's `WITHIN_ENV`, `CAPTURE_KEY_ENV`, `USER_NAME_ENV`, trace and process IDs) and the launching terminal's own environment (Doppler-injected secrets, venv, direnv). It inherits whatever shell first started the daemon.
   - The tool env does carry `ANTIGRAVITY_CONVERSATION_ID` and `ANTIGRAVITY_ROOT_CONVERSATION_ID` (a subagent's root is the conversation the person is in). That is an exact key to `agent_sessions.provider_thread`.
5. **Probe (d), concept review — plain `agy` stays embedded while a shared server runs:** with the server up, `agy -i …` without `--server` gave its tool the client's environment. The standalone fallback is standalone in 1.6.7 without `--no-server`.

---

## Noun inventory

No SQLite schema changes or migrations. All server-mode state derives from existing `agent_sessions.agent_command` (already persisted by `record_agent_process_launch` for both held and non-holder launches).

| Noun | Disposition | Rationale / distinct behavior |
|---|---|---|
| `Reach::AntigravityServer(Vec<String>)` | **survives (new variant)** | Distinct delivery transport: transient `agy --server --conversation <id> -i <steers>` in throwaway PTY, bypassing TUI restart and `CycleReadiness::Draft`. Carries the open launch's recorded argv. |
| `Reach::Terminal` / `Reach::AntigravityChat` | **survives** | Still required for standalone `agy` fallback (when `agy server` is unavailable) and for `--server` sessions before their first turn (`provider_thread IS NULL`). |
| `AntigravityServerWake` | **deleted (concept review)** | A struct of four fields parsed back out of argv has to learn every flag the launch later gains. The transient client replays the recorded argv instead: drop the `-i`, `--conversation` and `--settings` pairs, then append `--conversation <thread>`, the trust `--settings`, and `-i <steers>`. Model, add-dirs, permissions and any future flag follow the launch. |
| `agent_sessions.agent_command` | **collapsed (reused)** | Canonical record of whether the live `agy` process is server-attached and of its argv. The test is one SQL constant, `AGY_SERVER_ATTACHED` (`s.provider='agy' AND s.provider_thread IS NOT NULL AND json_valid(s.agent_command) AND json_extract(s.agent_command,'$[1]')='--server'`), used by `IDLE_ACTIVITY` and by the candidate query, which returns the argv only when it holds. Rust never re-tests the argv. `agy` has no title args, so nothing is spliced ahead of `$[1]`; a launch test pins that position. |
| Per-Session hook folder `<cwd>/.lf/prompts/session-<id>-agy/` | **collapsed (replaces random per-launch interactive folder)** | Interactive `agy` launches use a deterministic per-Session folder under git-excluded `.lf/prompts/` so `agy server`'s persistent conversation `workspacePaths` never accumulate duplicate stale hooks across resumes. Headless `Driver` keeps per-launch temp folders. |
| Session launch env file `<LF_HOME>/context-deliveries/agy-<agent_process_id>.env` | **survives (new file, widened by concept review)** | `0600` owner-only shell file written atomically during `Prepared::configure_context`. It is the Session's launch env for everything the shared server runs on its behalf, because the server runs hooks **and tools** in its own environment: every variable lf sets on the launch (`config.env` and the `client.launch.env` additions, so `LF_AGENT_CALLER`, `WITHIN_ENV`, `CAPTURE_KEY_ENV`, `USER_NAME_ENV` and the hook variables), plus `unset` for the `caller_session_env()` names the launch does not set. Two readers: `hook.sh` sources it; an `lf` process that starts with `ANTIGRAVITY_ROOT_CONVERSATION_ID` set and no `LF_AGENT_CALLER` loads the file of the live `agy` Session whose `provider_thread` is that conversation, before it reads its identity. Removed when the Session's agent process ends. |
| `IDLE_ACTIVITY` (`sqlite/steers.rs`) | **collapsed (updated predicate)** | Keeps `act.open_tools = 0` for standalone `agy` only; lifts it when `s.provider_thread IS NOT NULL AND json_valid(s.agent_command) AND json_extract(s.agent_command,'$[1]')='--server'`, matching Claude/Codex/OpenCode/Pi. |
| `ADDRESSES_SESSION` (`sqlite/steers.rs`) | **collapsed (widened predicate; shared by every harness)** | The rule "direction to a Wave or Repository addresses that Work's live primary conversation", on every harness, not Antigravity routing. Widened here instead of `TASK_CONVERSATION` so the receipt prints the Session title without the "Task conversation" label. Matches a live primary by `primary_scope='repository'` and `p.repo`, or `primary_scope='wave'` and either Work key. A steer has one owner column, so `p.repo` matches repository steers only. `TASK_CONVERSATION`, `NAMED_SESSIONS` and `can_start()` are unchanged: a stopped Wave or Repository primary is still not started by a broadcast. |
| `ChatWake` (`harness/antigravity.rs`) | **survives** | Still used for standalone non-holder `agy` sessions, pre-first-turn `--server` non-holder sessions, and standalone reader-floor upgrade handoff; widened to all interactive reporting non-holder `agy` launches (`Chat` and `WorkSession`, with or without opening steers). |
| `CycleReadiness::Draft` (`transport/hosted.rs`) | **survives (unchanged)** | Still guards `Reach::Terminal` (standalone fallback and cold-thread rollover); automatically bypassed by `Reach::AntigravityServer` since `session_runtime::wake` only cycles when `restarts_to_wake || cold.is_some()`. |
| `session_activity.open_tools` (`server/boundary.rs`) | **survives (unchanged)** | Still records `usize::from(!fullyIdle)` accurately for `agy` (matching Claude's background/cron count) so idle-parking (`session_idle.rs`), recovery, and standalone fallback keep exact evidence. |
| `Hosted.draft: Option<(Instant, PromptEdit)>` (`transport/hosted.rs`, `input.rs`) | **survives (widened, Pass 5)** | Still "the prompt may hold unsent text". Remembers whether the last edit was Enter, outside a bracketed paste, because on a shared conversation a turn boundary no longer proves the viewer submitted. |
| `DraftBoundary::{Turn, SharedPrompt}` (`transport/registry.rs`) | **survives (new, Pass 5)** | `Turn` is the old rule: any boundary consumes earlier edits. `SharedPrompt` clears only when the last edit was Enter. Gates only the cold rollover on a server-attached Session. Wrong guesses keep the draft. Delete with `PromptEdit` if `agy` ever reports who submitted a prompt. |
| `NativeTurn { agy_server, was_active }` (`storage/steer.rs`) | **survives (new, Pass 5; rename deferred)** | What `record_native_turn` saw just before the hook: whether other clients can start turns here, and whether lf had already reserved this one (`record_woken`). The field name carries a harness into a shared type. |
| `LIVE_TERMINAL` join (`sqlite/steers.rs`) | **collapsed (one definition, Pass 4)** | Receipts and delivery now ask the same question, "is the recorded holder still open", instead of `held_terminal_id IS NOT NULL` in one and a join in the other. |

**Migration-only pieces:** None (zero SQLite migrations).

---

## Source of truth & affected surfaces

### Canonical records & consumers

1. **`agent_sessions.agent_command` + `agent_sessions.provider_thread`:**
   - Written by `record_agent_process_launch` (`transport/registry.rs` for held, `harness/agent_process.rs` for direct) and `with_provider_context` (`sqlite/steers.rs`). Cleared automatically on every new `AgentProcess`.
   - Consumers:
     - `sqlite/steers.rs::IDLE_ACTIVITY` & `conversation_candidates()` — decides whether an `agy` session is idle when `open_tools > 0` and populates `Endpoints.agy_server` (only when `provider_thread IS NOT NULL` and `argv[1] == "--server"`).
     - `harness/antigravity.rs::Antigravity::reach()` — prefers `Reach::AntigravityServer` (when `endpoints.agy_server` is `Some`), otherwise falls back to `Reach::Terminal` (held) or `Reach::AntigravityChat` (non-holder socket).
     - `server/wake.rs::wake()` — checks `agy server status` before claiming steers; claims, marks woken (`record_woken`), spawns transient client in throwaway PTY, waits for turn admission (`transcript_full.jsonl` growth or `Stop`/yielded flip), closes PTY master + `SIGTERM`s transient client, stamps `delivered`. On failure before admission, releases the steer claim and restores `yielded=1` + records `wake_failure`.
     - `server/session_runtime.rs::wake()` — `restarts_to_wake = matches!(reach, Reach::Terminal(_))` is `false` for `Reach::AntigravityServer`, so held `--server` sessions stay alive in place unless cold-thread rollover is due AND `CycleReadiness::Ready`.
     - `engine/steer.rs::idle_delivery()` — `Reach::AntigravityServer` skips `CycleReadiness::Draft` and reports `Delivery::Wake` (held) or `Delivery::ChatWake` (non-holder).
     - `server/boundary.rs::answer_with()` — on a server-attached Session, a turn lf reserved (`was_active`) and every Stop leave the held draft alone; any other prompt clears it only after a viewer Enter (`DraftBoundary::SharedPrompt`).
2. **`<LF_HOME>/context-deliveries/agy-<agent_process_id>.env` (mode `0600`):**
   - Written atomically in `native_session.rs::Prepared::configure_context()` for interactive Antigravity launches (after `context_environment` computes `SteerAdapter`, markers, and `LF_LAUNCH_STEERS`).
   - Consumed by `<cwd>/.lf/prompts/session-<session_id>-agy/hook.sh` before evaluating the steer gate and invoking `lf __context-block`.
   - Absent/error state: if the env file is absent, `hook.sh` falls back to inherited env (preserving unit tests and standalone behavior); if `lf __context-block` fails, `hook.sh` still prints `{}` and exits `0` so `agy` is never broken.
3. **Non-holder wake routing (`sqlite/steers.rs`, `server/wake.rs`, `harness/native_session.rs`, `harness/antigravity.rs`):**
   - `native_session.rs::run_client()` creates `ChatWake` for every interactive reporting non-holder `agy` launch (`launch.kind.mode() == Mode::Interactive && launch.kind.reports_turns() && launch.config.conversation_context.is_some()`), dropping both the `LaunchKind::Chat`-only and `context.steers.is_none()` exclusions.
   - `wake.rs::wake()` calls `task_updates::write(store, session)?` unconditionally (not gated on `!chat`) so idle non-holder Task and Wave conductors generate child Task `notice:` steers before `has_steers_to_wake`. `ChatWake::poll()` likewise calls `task_updates::write` before claiming.
   - `sqlite/steers.rs::ADDRESSES_SESSION` includes a live Wave primary and a live Repository primary so `has_steers_to_wake`, `claim_chat_wake`, `recipient_can_wake`, and `SteerRecipient::named()` all agree. Non-primary chats still ignore broad Wave/Repository steers, and passive `update:` steers still wait for the next manual turn on non-holder chats.

### Cross-harness comparison (chat vs work session launches)

| Harness | Live in-place wake mechanism | `open_tools > 0` blocks wake? | `CycleReadiness::Draft` blocks wake? | Non-holder `WorkSession` / chat wake |
|---|---|---|---|---|
| **Claude** | Peer inbox (`Inbox::Claude`, `<pid>.<hash>.key` + Unix socket) | No | No (only cold rollover checks Draft) | Same peer inbox for held & non-holder; `chat=true` skips passive `update:` |
| **Codex** | Private app-server (`Reach::Codex`, `turn/start` RPC) | No | No (only cold rollover checks Draft) | Same app-server socket for held & non-holder |
| **OpenCode / Pi** | Plugin/extension socket (`Inbox::Socket`) | No | No (only cold rollover checks Draft) | Same extension socket for held & non-holder |
| **Antigravity (`--server`, after this change)** | Transient `agy --server --conversation <id> -i <steers>` in throwaway PTY (`Reach::AntigravityServer`) | **No** (timers stay alive on `agy server`) | **No** (open TUI untouched; only cold rollover or pre-first-turn fallback checks Draft) | Same `Reach::AntigravityServer` once `provider_thread` exists; `ChatWake` fallback before first turn; `task_updates::write` + widened widened `ADDRESSES_SESSION` and unchanged `TASK_CONVERSATION` cover Work steers & Task notices |
| **Antigravity (standalone fallback)** | SIGTERM-restart child in same terminal (`Reach::Terminal` / `Reach::AntigravityChat`) | **Yes** (`open_tools=0` required so timers aren't killed) | **Yes** (held `WorkSession` waits for draft submit) | `ChatWake` socket for both `Chat` and `WorkSession`, with or without opening steers |

---

## Boundaries & security

- **Timeouts & recovery:**
  - `ensure_agy_server` (`agy server start`): 5s timeout; any failure/timeout falls back silently (logged) to standalone `agy`.
  - `agy server status` pre-check in `wake.rs`: 2s timeout; if inactive or unreachable, returns without claiming steers so steers stay unread for the next boundary.
  - Transient client turn-start wait: `TURN_START_DEADLINE` (15s) polling every 20ms while continuously draining the throwaway PTY master FD; on turn admission (`transcript_full.jsonl` grows past `before_len` or `session_activity.yielded` already returned to `1`), close PTY master FD → `SIGTERM` child process group → wait up to 2s → `SIGKILL` fallback + reap. Zero zombie processes; zero stuck PTY writers.
  - Failure before turn admission: release steer claim (`release_launch_steers`), restore `yielded=1` if still on the same `agent_process_id`, record `wake_failure`.
  - **SQLite query plans:** `json_valid(s.agent_command) AND json_extract(s.agent_command,'$[1]')='--server'` reads a scalar column on the already-selected `agent_sessions` row; `ADDRESSES_SESSION` and `TASK_CONVERSATION` subqueries hit PK/indexed columns only. Verify `query_plans::growing_scans` stays empty.
- **Security & isolation:**
  - **Capability isolation:** `SteerAdapter.capability` is written ONLY to `<LF_HOME>/context-deliveries/agy-<agent_process_id>.env` with mode `0600` (never inside `<cwd>/.lf/prompts/`). All values are single-quote escaped via `os_process::shell_escape`, and unused env vars (`LF_LAUNCH_STEERS`, `LF_STEER_TASK`, opposite capability var) are explicitly `unset` in the file.
  - **Shared daemon hygiene:** `ensure_agy_server()` strips all `LF_*`, `caller_session_env()`, and `LOOPFLOW_DIRECTIVE_FILE` before spawning `agy server start` so no single Session's `LF_HOME` or capability ever pollutes the shared `agy server` daemon's environment.
  - **Workspace trust scoping:** `--settings '{"trustedWorkspaces":[<cwd>,<canonical_cwd>]}'` is passed on the transient wake client ONLY for a live Session that already has a recorded `provider_thread` (proving the person already trusted and ran a turn in that checkout).
  - **Checkout path hygiene:** Interactive `agy` continues writing only inside `<cwd>/.lf/prompts/`, already excluded via `.git/info/exclude` (`PROMPTS_EXCLUDE_ENTRY`); no new checkout path is claimed.
  - No changes to Modal/Daytona credential forwarding, telemetry/outbound data, mobile/Tailscale server auth, or install/release publishing; a dedicated `lf security-review` is not required.

---

## What goes

- Random per-launch `.lf/prompts/<stamp>-<rand>-agy/` naming for **interactive** `agy` launches in `antigravity.rs::open()` (replaced by deterministic per-Session `<cwd>/.lf/prompts/session-<session_id>-agy/`; headless `Driver` retains per-launch temp folders).
- Artificial `launch.kind == LaunchKind::Chat` and `context.steers.is_none()` guards on `ChatWake` creation in `native_session.rs::run_client()`.
- `if !chat` guard skipping `task_updates::write(store, session)` in `server/wake.rs::wake()`.
- **Exclusions (out of scope):**
  - Headless `agy` (`Driver`, `--output-format stream-json`) stays standalone embedded (as `--server` is unsupported for print/headless mode).
  - No undocumented HTTP calls to `agy server`'s internal port; only documented `agy server start|status` and `agy --server --conversation <id> -i <steers>` CLI interfaces.
  - No `swift/` UI changes (Desktop consumes existing `SteerDelivery` sentences on the wire).

---

## Passes

Pass 1 built in bc810ee399. Interactive startup, standalone fallback, stable hooks, per-AgentProcess private environment and tool caller lookup passed focused tests. See questions.md for custom LF_HOME. Reach moves with its consumer in Pass 2.

Pass 2 built in 514a669b75. Server reach, timer eligibility, PTY submission and failure recovery passed focused checks. A timer can grow the transcript, so admission matches the submitted USER_INPUT or an early Stop before rows arrive. The fixture handles status, stripped env and PTY pressure, but Pass 4 still needs a turn that outlives the transient client. Test hosted drafts via a viewer (registry_tests.rs), since direct holder writes bypass the relay.

Pass 3 built in 0b4f395ab0. Non-holder agy listeners, Work direction and child notice discovery passed 10 focused checks including all five harnesses and the standalone CLI. ADDRESSES_SESSION keeps Wave and repository receipts free of the Task label. Test a real pending WorkSession opening steer in Pass 4, since Antigravity::open claims it internally (questions.md).

Pass 4 built in c8c1ce7578 and 0636353432. The fixture finishes turns after client exit. Held drafts and timers, cold rollover, direct Chat and WorkSession after opening steers, Task notices, and tool sender identity passed. A resumed Session can retain an ended holder ID, so receipts now join the same live terminal as delivery. 74 focused tests passed plus fmt. Live verification deferred. A separate second-cold-wake probe failed (Pass 5).

Pass 5 built in 20bf04b938. Reproduced second-wake draft loss on 0636353432. Shared-server hooks now preserve drafts through reserved turns and Stop, with viewer Enter evidence for unreserved prompts. PELICAN and HERON preserved the PID, thread, timer and exact draft. EGRET rolled over after submission. All 23 focused tests passed (transport run serially after parallel startup timeouts), plus fmt and Ruff. Live agy 1.6.7 verification remains with QA per the demo above.

---

## Deferred findings

For `ship-review`. None blocks the passes above.

- **`NativeTurn.agy_server` names a harness in a shared storage type.** The domain fact is "other clients can start turns in this conversation". A rename, no behaviour change.
- **An inactive daemon leaves the receipt at "is set to wake".** `server::wake` returns before claiming when `agy server status` is not `running`, which keeps the steer unread, but records no wake failure. Not probed: whether an attached TUI survives its daemon. QA: stop the daemon under an open TUI and read `lf steer` output.
- **`agy server start` succeeding does not prove the attach will.** If `agy --server` then exits 1, the terminal shows agy's error and lf does not retry standalone. Rare by the probe timings; note only.
- **`configure_context` tests `argv[1]` at launch** to decide whether to write the env file, against the inventory's "Rust never re-tests". It reads the launch it is about to start, not the stored record. Goes away with the `Launcher` method below.
- **Draft inference is keystroke evidence.** See the `DraftBoundary` row. The transcript already tags `SYSTEM_SDK` input; a provider-reported submitter would replace the Enter heuristic.
- **The launching terminal's own environment does not reach tool shells under `--server`.** Doppler-injected secrets, a venv, direnv: gone for every interactive `agy` Session once lf attaches it to the shared server. The env file restores only what lf set. Recorded as question 1 in `.lf/scratch/questions.md`; this plan takes server mode as the default, as the brief asks, and the change needs a line under `release/unreleased/` and in `docs/sessions.md` saying so.
- **A daemon somebody started from inside an lf Session carries that Session's `LF_AGENT_CALLER`.** Every conversation's tool shells then inherit it, and an inherited caller wins over the conversation lookup. lf strips its own `agy server start`; it cannot vouch for a daemon it found running. Cheapest check if it shows up: `hook.sh` sees the daemon's env before it sources the file and can report a foreign `LF_AGENT_CALLER` through `lf __context-block`.
- **A Wave or Repository steer wakes a live idle primary chat but does not start a stopped one**, while a Task steer does both. Deliberate for now (a broadcast should not start agents nobody opened, per #2155). If it reads as inconsistent in `lf steer` output, the fix is in `NAMED_SESSIONS` and `can_start()`, as its own Task.
- **Conversations that began before this change keep their per-launch `--add-dir` folders.** If `agy server` already knows those folders for a resumed conversation, their old `hook.sh` runs in the daemon's env with no Session variables. Read of the script: it prints `{}` and exits 0. Worth one live resume of an old conversation during QA.
- **Turn admission is read from `transcript_full.jsonl`.** The hook's own `PreInvocation` 0 boundary is the evidence lf already records for every other turn. The transcript was chosen because `record_woken` has already cleared `yielded`, and it still proves admission when a hook fails. A second evidence source for one fact; collapse if the transcript path or format moves.
- **`native_session.rs` gains an Antigravity branch in `configure_context`.** `run_client` already has one for `ChatWake`. A `Launcher` method that takes the computed env would keep it in the harness.
- **`--no-server` is not passed on the fallback.** Not needed on 1.6.7 (probe d). If a later `agy` attaches by default, argv `$[1]` should be `--server` or `--no-server` on every interactive launch so the mode is always recorded.
- **Alternative not taken: a private server per Session**, the shape Codex has (`Reach::Codex`, "the Session's private app-server"), which would give hooks and tools the Session's env with no file. `agy server run` takes no flags; relocating it would mean `ANTIGRAVITY_APP_DATA_DIR`, which also relocates sign-in and conversations. Not probed.

---

## Docs written

- `docs/sessions.md` — interactive Antigravity `--server` wake behavior, standalone fallback, tool-shell env inheritance caveat, cold-cache rollover with drafts, and widened primary idle-chat wake rules (Wave/repository steers and child Task notices).
- `docs/config.md` — Antigravity section updated with `--server` wake example, standalone fallback, and daemon-env caveat.
- `release/unreleased/antigravity-server-wake.md` — upgrade note for reopening existing Antigravity sessions and the per-shell env loss under `agy --server`.
