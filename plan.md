# LOO-1095: Report a failed Codex resume as a failure to the calling terminal

## Outcome & demo

When `lf session resume <id>` resumes a held Session whose provider (or Codex `--remote` client) exits non-zero, the calling terminal always receives that non-zero exit code and `{provider} exited with {code}.`, `agent_sessions.agent_exit_code` records the failure code, and no background reaper race can silently turn the failure into exit 0 with empty stderr.

**Headless acceptance checks:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib \
  harness::exit::tests:: harness::agent_process::tests:: transport::lifetime::tests:: < /dev/null

env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test context_launch_tests \
  codex_terminal_delivers_large_input_and_approvals_then_reconnects_without_replay < /dev/null
```

## Root cause & history

Earlier PRs checked:
- **PR #1968 (`35ca0fb07`, LOO-957)** removed the `fail-terminal` resume sub-case from `codex_terminal_delivers_large_input_and_approvals_then_reconnects_without_replay` after merge-group run 45471744258 observed exit 0 with empty stderr.
- **PR #2100 (`3ba7c6859`, LOO-1259)** replaced held-terminal CLI re-exec with direct provider launch in the terminal holder (`prepare_held_provider` → `Registry::start_session` → `Hosted` → `exit::settle_exit`), and **PR #2395 (`3b24652c5`, LOO-1265)** unified exit receipts (`ProviderReceipt { request, exit }`). Neither changed the underlying race or exit-observation semantics.
- Startup adoption in `rust/loopflow-execution/src/transport/registry.rs` already documents this exact failure mode (`"the recovery pass would otherwise reap the dead agent first, and its end would read as a move, not a death"`), settling adopted exits before recovery starts, but runtime exits have no equivalent guard.

### Causal chain (verified on HEAD)

1. For every held terminal, `record_child` (`rust/loopflow-execution/src/transport/registry.rs`) writes `attached_pid = child.pid` (`codex --remote` for Codex; the provider binary itself for Claude, Pi, OpenCode, Antigravity).
2. When `codex --remote` exits 24 (`fail-terminal`), `attached_pid` dies immediately, closing the last writer FD on `attachment.lifeline`; the `lf-agent-lifeline` watchdog kills `codex app-server` (`agent_pid`) within milliseconds. For the other four harnesses, `agent_pid` and `attached_pid` are the same PID and die simultaneously.
3. Launch writes bump `store_revisions`, waking `recovery-wake` (`rust/loopflow/src/server/recovery.rs`). Whenever `SETTLE_EVERY` (10 s) has elapsed, `ops::recovery::settle()` runs `agent_process::reap_in`, sees both `agent_pid` and `attached_pid` (`holder_dead`) dead, marks `agent_ended_at`, and calls `finish_session_attachment(..., "interrupted", None, || Ok(false))` — clearing `attached_lf_process_id` and rotating `attachment_token` with `departure = None`.
4. Milliseconds later, `Hosted::pass` receives `Frame::Exit(24)` and spawns `exit::settle_exit` → `exit::observe_exit` (`rust/loopflow-execution/src/harness/exit.rs`):
   - `attachment_lost(owner)` is `true` and `departure(owner)` is `None`.
   - `observe_exit` still sets `interrupted: interrupted || lost` (`true`), making `NativeOutcome::failed()` return `false`.
   - `settle_exit` returns `Settled { code: 0, moved: false, lines: [] }` and writes `agent_exit_code = 0`. The calling terminal exits 0 with empty stderr.
5. `transport::lifetime::Client::check` (`rust/loopflow-execution/src/transport/lifetime.rs`) shares the same conflation: when `session_attachment != Some(expected)` and `attachment_departure` is `None`, it synthesizes `Settled { code: 0, moved: false, lines: [] }`, waking `Hosted` to `SIGTERM` the child and supplying `code: 0` as `Settling`'s 800 ms fallback.
6. Separately, in `transport::relay::attach_with_terminal` (`rust/loopflow-execution/src/transport/relay.rs`), if a fast-exiting held terminal finishes its 2 s replay window before initial `registry::connect(id)`, initial attach does not handle `ended_exit` or `Answered::Waiting` (unlike `relay::view`'s reconnect path), turning a 0 exit into an error and a 24 exit into exit 1.

### Sibling harnesses & launch modes

| Harness | Launch mode | `exit.client` | `agent_pid` | `attached_pid` | Exposure on HEAD |
|---|---|---|---|---|---|
| Codex | WorkSession (held) | `true` | `codex app-server` | `codex --remote` | **High**: `--remote` exit closes lifeline → kills `app-server` → `reap_in` steals attachment with `departure = None`; `lifetime::Client::check` also watches it. |
| Claude, Pi, OpenCode, Antigravity | WorkSession (held) | `false` | provider child | provider child (same PID) | **High**: any non-zero exit makes both `agent_pid` and `attached_pid` dead immediately → same `reap_in` vs `settle_exit` race masks non-zero exit as 0. |
| Codex, Claude, Pi, OpenCode, Antigravity | Chat (`native_session::run`) | `true` (Codex) / `false` (others) | provider / app-server | launching `lf` PID | `holder_dead` is `false` while `lf` waits on the child, so `reap_in` does not release the attachment. Fixing `observe_exit` still protects Chat against any non-departure attachment loss. |
| All five | Headless (`Batch`, `Worker`) | `false` | provider child | launching `lf` PID | Immune: `reap_in` skips `!agent.interactive && !holder_dead`, and headless does not use `observe_exit` / `NativeOutcome`. |

## Noun inventory

| Noun | Disposition | Reason / behavior |
|---|---|---|
| `exit::attachment_lost` | **deleted** | False proxy for `Departure` with zero callers left once `observe_exit` and Chat's `run_provider` poll read `departure(owner)` directly. |
| `NativeOutcome` (`status`, `interrupted`, `moved`) | **survives** (behavior tightened) | Distinctly models exit status, caller/signal interrupt (`interrupted`), and recorded takeover (`moved`). `interrupted` no longer absorbs non-departure attachment loss; `capture_outcome()` collapses to `if self.failed() { "failed" } else { "completed" }`. |
| `Departure` (`Terminal`, `Machine`) | **survives** | Single canonical, token-fenced proof that a mover took over an attachment; every live takeover via `stop_session_agent` writes it (including `Terminal { to: None }`, which formats to a non-empty notice). |
| `ExitSettlement` / `Settled` | **survives** | Unchanged wire/file receipt and settlement output; no schema or receipt format change. |
| `lifetime::Client` | **survives** (behavior tightened) | Watches Codex `--remote` attachment for genuine moves (`notice.is_some()`); stops polling on non-departure detachment without manufacturing `Settled { code: 0, moved: false, lines: [] }` or waking/SIGTERMing `Hosted`. |
| `reap_in` / `ops::recovery::settle` | **survives** (parameter reshaped) | Takes `held: impl Fn(&LfSessionId) -> bool` directly (matching `AgentProcessState.session_id`, `Registry::held_terminal`, and `recover_conversations`)—no wrapper functions or string conversions—so `reap_in` skips agents whose held terminal `Registry` currently owns. |
| `registry::Waiting` | **survives** (new internal error beside `OtherRevision`) | Lets `relay::attach_with_terminal` distinguish server-answered `Answered::Waiting` (retry via `reconnect_held`) from "Loopflow server is not running" (fail immediately), while remaining a non-`engine::Error` for existing `registry_tests`. |
| `relay::finish_ended_exit` & `reconnect_held` | **collapsed / tightened** | Unifies the ended-terminal exit handling already in `relay::view` so initial `attach_with_terminal` and reconnect behave identically, and aligns `reconnect_held`'s stdin-EOF handling with `view()` so non-TTY/piped callers wait out `Answered::Waiting` instead of returning `Ok(None)` (exit 0). |

No SQLite migrations, no wire DTO changes, no new persistent state.

## Source of truth & affected surfaces

- **Canonical records:**
  - `agent_sessions` (`attachment_token`, `attached_lf_process_id`, `attached_pid`, `departed_attachment`, `departure`, `agent_ended_at`, `agent_exit_code`).
  - `Registry::live` and `Registry::pending` (in-memory ownership of active held terminals on the running Machine server).
  - `held_terminals` (`ended_at`, `exit_code`) for post-exit `registry::ended` responses.
- **Affected code:**
  - `rust/loopflow-execution/src/harness/exit.rs`: delete `attachment_lost`; `observe_exit` keeps `interrupted` strictly as caller-interrupted and reads `moved: owner.and_then(departure)` directly (1 indexed lookup instead of 2).
  - `rust/loopflow-execution/src/harness/native_session.rs`: `NativeOutcome::capture_outcome` returns `"failed"` iff `self.failed()`, keeping moved takeovers `"completed"` and unmoved failures `"failed"`; Chat-mode Codex `--remote` polling in `run_provider` (`CLIENT_ATTACHMENT_CHECK`) checks `exit::departure(attachment).is_some()` instead of `attachment_lost` so non-departure attachment loss cannot SIGTERM a live client into a spurious exit 143.
  - `rust/loopflow-execution/src/transport/lifetime.rs`: `Client::check` clears `state.attached` and returns `Ok(false)` (no `state.departure`, no wake/SIGTERM) when `attachment_departure` is `None`.
  - `rust/loopflow-execution/src/harness/agent_process.rs`: `reap_agent_processes` and `reap_in` accept `held: impl Fn(&LfSessionId) -> bool` and skip agents at the top of the loop when `held(&agent.session_id)` is `true` (covering both reservations and live/just-exited children).
  - `rust/loopflow-execution/src/ops/recovery.rs` & `rust/loopflow/src/server/recovery.rs`: define one `let held = |session: &LfSessionId| terminals.held_terminal(session).is_some();` closure in `server/recovery.rs` and pass `&held` into both `ops::recovery::settle(&held)` and `recover_conversations` (and update the two `wake.rs` test callers to pass `|_| false`).
  - `rust/loopflow-execution/src/transport/registry.rs`: insert `(terminal, session)` into `self.live` before `record_opened` writes `attached_pid = child.pid` (rolling back `self.live` if `Entry::new` or `send` fails), closing the launch-to-`live` race window; return `registry::Waiting` on `Answered::Waiting`.
  - `rust/loopflow-execution/src/transport/relay.rs`: share ended-exit handling (`finish_ended_exit`) between `attach_with_terminal` and `view` reconnect, retry `registry::Waiting` via `reconnect_held`, and fix `reconnect_held` so stdin EOF (`Ok(0)` on `/dev/null` or a closed pipe) stops polling `fd 0` and sleeps `left` instead of returning `Ok(None)` (exit 0 with empty stderr); only interactive TTY `Ctrl+]` detaches.
  - `rust/loopflow/tests/context_launch_tests.rs`: restore the `fail-terminal` resume sub-case in `codex_terminal_delivers_large_input_and_approvals_then_reconnects_without_replay` asserting exit code 24 and `"codex exited with 24."`.
- **Absent / error states:**
  - Store unavailable in `settle_exit`: `owner` is `None`, provider's own exit code stands.
  - `attachment_departure` read error: logged and treated as `None`, provider's own exit code stands.
  - Attachment changed/released with `departure == None`: treated as unmoved (`failed() == !status.success()`), provider's own exit code stands, `finish_attachment` ignores `InvalidAuthority`, and `record_agent_exit_code` still stamps the real exit code on `attachment.agent_process_id`.
  - Attachment released with `departure == Some(notice)`: treated as moved (`code = 0`, `moved = true`, capture `"completed"`, `agent_exit_code` untouched).

## Boundaries & security

- **Recovery limits:** Inserting into `Registry::live` before `record_opened` removes the window where `reap_in` can see a dead held child unguarded. If SQLite contention ever pushes `settle_exit` past `SETTLE_WAIT` (800 ms) so `Pass::Ended` removes `terminal` from `live` while `settling.linger()` is still running, Layer 1 (`observe_exit` + `lifetime::Client`) guarantees the real non-zero exit code still wins.
- **Security:** No changes to auth, secrets, credentials, outbound traffic, or untrusted input handling; `lf security-review` is not required.

## What goes & passed-over approaches

- **Removed:** `exit::attachment_lost` (deleted — replaced everywhere by `departure(owner)`); the single-marker simplification from PR #1968 in `context_launch_tests.rs` is replaced by the restored `["close-terminal", "fail-terminal"]` loop.
- **Passed over:**
  - *Recording the Machine server PID in `attached_pid` instead of `child.pid`:* rejected because `held_task_conversations`, `can_retire_held_task`, `end_for_idle`, and `prepare_resume` rely on `attached_pid` identifying the foreground child.
  - *Fixing only `observe_exit` without guarding `reap_in`:* rejected because `reap_in` would still race `finish_attachment` and prematurely stamp `completed_at` on failed unbound interactive sessions hosted in held terminals.
  - *Fixing only `reap_in` without fixing `observe_exit` and `lifetime::Client`:* rejected because any non-departure attachment change (post-death `lf resume`, >800 ms `SETTLE_WAIT` linger) would still mask a provider crash as exit 0.
  - *Checking `held_terminals.ended_at IS NULL` in SQL inside `reap_in`:* rejected because orphaned `held_terminals` rows without a live `Registry` (and standalone unit tests) must remain reapable.

## Passes

**Pass 1 (single end-to-end pass):**
1. Delete `exit::attachment_lost` and update `observe_exit` (`exit.rs`), `NativeOutcome::capture_outcome` and Chat `--remote` polling (`native_session.rs`), and `lifetime::Client::check` (`lifetime.rs`) so only a recorded `Departure` triggers takeover semantics.
2. Thread `held: impl Fn(&LfSessionId) -> bool` through `server/recovery.rs` → `ops::recovery::settle` → `reap_agent_processes` / `reap_in` (sharing one `held` closure across `settle` and `recover_conversations`), and register `self.live` before `record_opened` in `registry::launch_terminal`.
3. Handle `ended_exit` and `registry::Waiting` on initial `attach_with_terminal` in `relay.rs` identically to reconnect, and fix `reconnect_held` so non-TTY/closed stdin does not detach as `Ok(None)` (exit 0).
4. Add deterministic unit tests covering:
   - `exit::tests`: `reap_in` racing before `settle_exit` (both `client: true` Codex and `client: false` direct provider) still returns exit 24, `"{provider} exited with 24."`, `agent_exit_code = 24`, failed step, and `"failed"` capture.
   - `agent_process::tests`: `reap_in` skips a dead held-terminal agent while `held` is `true`, and reaps it once `held` is `false`.
   - `lifetime::tests`: attachment loss without `Departure` returns `Ok(false)` with `take_departure() == None`.
   - `registry_tests` / `relay::tests`: initial attach hitting `Answered::Waiting` (during in-flight exit settlement) with non-TTY/EOF stdin waits until settlement commits and returns `CommandExit(code)` instead of `Ok(())`.
5. Restore the `fail-terminal` resume sub-case in `codex_terminal_delivers_large_input_and_approvals_then_reconnects_without_replay` (`context_launch_tests.rs`) and run the focused unit and integration test suites.

## Deferred findings

- **Overloaded `attached_pid` column on held terminals (separate outcome, not filed):** `attached_pid` stores the launching `lf` PID for direct launches and `child.pid` for held terminals (read by `held_task_conversations`, `can_retire_held_task`, `resident_sessions`, `idle_conversations`, `recorded_lfs`, and `prepare_resume`). Threading `Registry::held_terminal` into `reap_in` cleanly separates live server ownership from crashed-server orphans without a staged SQLite migration.
- **`Pass::Ended` (>800 ms `SETTLE_WAIT`) and `Command::Resolved` settlement window (speculative note):** When SQLite contention exceeds `SETTLE_WAIT` (800 ms) so `Pass::Ended` removes the terminal from `live` while `settling.linger()` runs, or when a slow pending holder resolves via `Command::Resolved` before `StoreWork::Settle` finishes `Unsettled::record`, `held_terminal` is briefly `None`. Layer 1 (`Departure`-only takeover) already guarantees the real exit code and `agent_exit_code` survive; only a rare unbound interactive session could receive premature `completed_at`.
- **`registry::Waiting` vs. broader `ConnectError` enum (minor note):** Adding internal `registry::Waiting` beside `registry::OtherRevision` preserves `registry_tests`'s `!err.is::<engine::Error>()` assertion without refactoring every `registry::connect` error path.
