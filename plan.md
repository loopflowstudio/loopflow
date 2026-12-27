# Plan: Carry running harness and model on `WorkExecution` for Desktop `AgentRow`

Task 285706 (`desktop` flow, one PR, no SQLite migration).

## Outcome & demo

Each row in Desktop's **Agents** drawer shows which harness and model are running the Work's current Run step on the reporting Machine, beside the status sentence and remote Machine:

```
○  Carry running harness…      Running design on desktop.   Claude · sonnet
○  Release notes               Running implement on code.   Codex · gpt-6.2-sol · Studio Mac
●  Publish docs                Waiting for your reply at Publish?
●  Build Desktop               Stopped: tests failed.
```

A row with no running step shows no agent fact — waiting, stopped and between-steps rows end at the sentence. Nothing is inferred from config, queued switches, exited processes, or the Work's primary conversation. Rust computes one canonical `WorkAgent` per `WorkExecution` per Machine; CLI JSON (`lf work show --json`, `lf machine state --json`), Desktop, and Mobile all consume the same wire field.

**Headless acceptance check** (from this checkout while a step runs, or against a fixture store in `ops::machine_state` tests):

```bash
lf work show 285706 --json | jq .execution.agent
# {"session_id":"session_…","harness":"agy","model":"gemini-4-neon-high","label":"Antigravity · gemini-4-neon-high"}
```

**Interactive Desktop demo:** Start a Run on a child Task, open its parent's conversation in Loopflow Dev, expand **Agents** — the child row shows `… · <Harness> · <model>` (or `<Harness>` when the harness chose its own default). When the Flow moves to a step on another harness (`-a` or a per-step agent), the row updates on the next state push. At a checkpoint or after the Run stops, the agent fact disappears.

## Noun inventory

No new tables, columns, migrations, commands, flags, or modes.

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `WorkAgent` (`rust/loopflow-model`, Swift mirror) | **survives** | Canonical wire fact on `WorkExecution`: `{ session_id, harness, model, label }`. The live agent of the primary Run's running step. Keeps structured `harness`/`model` for JSON callers, `session_id` as the fact's key (the step's Session, which `RunStatus` does not carry), and Rust-formatted `label` so CLI/Desktop/Mobile share one display string. |
| `WorkExecution.agent: Option<WorkAgent>` | **survives** | Required-nullable wire key (`Option::deserialize` / `decode(WorkAgent?.self, forKey:)`). One Machine's answer to "what agent is running this Work's current step." Doc-comment it as such on the field. |
| `CurrentStepFacts` (`loopflow-storage`) | **collapsed** (reshapes `WorkFacts.current_step` tuple `(RunStepId, bool)`) | Replaces positional 2-tuple with `{ id: RunStepId, stop: bool, session: Option<LfSessionId> }` reading `run_steps.session_id` already joined in `work_facts_in`. |
| `MachineSession.provider`, `MachineSession.model` | **collapsed** (columns on existing `MachineSession` query) | Selects `s.provider, s.model` in the live arm of `machine_sessions` (`NULL, NULL` in the dormant arm). |
| `ObservedSession` (private in `ops/machine_state.rs`) | **deleted** (concept review) | With one candidate Session, `sessions()` hands `project_execution()` the live `WorkAgent`s keyed by Session ID beside the `SessionStatus` lists; no per-Session wrapper type. |
| Primary-conversation fallback (old pick rule 2) | **deleted** (concept review) | 0 of 13,006 step Sessions in the last 30 days ran in a primary Session; the fallback could only name a harness that did not do the Run's work. The conversation's harness stays on `TranscriptSession` and the composer switcher. |
| `AgentRow(harness:)` (`LoopflowDesign`) | **collapsed** (optional parameter on existing `AgentRow`) | Named `harness`, not `agent`: an `AgentRow` is a Work, and the composer already calls this fact **Harness & Model**. Folds trailing `machine` and optional `harness` label into one trailing fact cluster (`harness · machine`) behind `sentence`. |
| Per-Session `harness`/`model` on `SessionStatus` | **deleted** (rejected) | Would duplicate `WorkExecution.agent` and force Swift to re-implement the pick rule. |
| Drawer `HarnessCatalogStore` lookup | **deleted** (rejected) | Catalog requires per-Machine CLI probes; drawer spans Machines. |
| Separate trailing `MetaText(machine)` in `AgentRow` | **deleted** (folded) | Replaced by the single trailing `harness · machine` cluster. |

Migration-only pieces: none.

## Source of truth & affected surfaces

### Canonical records & probe findings

All five harnesses in `HarnessKind::ALL` (`claude`, `codex`, `opencode`, `pi`, `agy`) write `agent_sessions.provider` and `agent_sessions.model` via `owner.record_agent(...)` (`record_session_agent`, `rust/loopflow-storage/src/sqlite/processes.rs:1209`) **strictly before** spawning the OS process (`agent_process::spawn` / `spawn_native`), across every `LaunchKind`:

- **Worker / Batch (headless Run steps & background):** `LfProcessRuntime::continue_with_context` (`process/runtime.rs:76-102`) sets `provider`/`model` and calls `claim_session_input`, inserting into `session_inputs` with `lf_process_id`. The SQLite trigger `run_step_register_session` (`pre_5c_run_session_history_hygiene.sql:112`) sets `run_steps.session_id` in that same transaction — strictly before `agent_process::spawn` records PID/start time. Each harness (`claude.rs:172`, `codex.rs:770`, `opencode.rs:225`, `pi.rs:262`, `antigravity.rs:299`) then calls `owner.record_agent(...)` before spawn. Retries rewrite `provider`/`model` via `retry_agent_process` (`process/runtime.rs:355`).
- **WorkSession (interactive TUI / managed):** `native_session.rs:322` (held terminal) and `native_session.rs:856` (foreground) call `owner.record_agent(...)` before `spawn_native`. Remote connections (`remote == true` / `codex` reusing an existing `connection`) leave recording to the host Machine running the provider; `WorkExecution` is per-Machine, so each Machine reports its own live process.
- **Interactive Sessions (WorkSession, Chat, live model switch):** Never the source of `WorkExecution.agent`. Their harness and model already reach Desktop through `TranscriptSession` and the composer switcher.
- **Default model rows (real `~/.lf/loopflow.db` probe, last 30 days):** `model` is SQL `NULL` (never `""`) when no model was explicitly chosen (`claude`: 117, `codex`: 145, `agy`: 14), alongside recorded model IDs (`gpt-6.2-sol`, `gemini-4-neon-high`, `sonnet`, `opus`, `haiku`, `fable`, `claude-opus-5-6`, `gpt-6.3-astra`). Trim/filter empty strings defensively when building `WorkAgent` so `label` never ends with `" · "`.

### The pick rule (`ops/machine_state.rs::project_execution`)

Over the `MachineSession` rows already read for the Work, construct an internal `Option<WorkAgent>` only when:
- `!session.dormant`,
- `evidence == ProcessIdentityEvidence::Live`, and
- `session.provider` is non-empty.

`WorkAgent.label` is formatted once in Rust: `HarnessKind::parse(&harness).map(HarnessKind::display_name).unwrap_or(&harness)`, followed by `" · "` and `model` when `model` is non-empty.

One candidate, no ordering. `agent` is the `WorkAgent` of `facts.current_step.session` when:
- the step is not a stop (`!step.stop`),
- `primary_run` state is `RunState::Running` (the same gate that already filters `RunStatus.current_step_id`), and
- that Session has a Live `WorkAgent`.

Otherwise `None` (`null` on wire). The Work's primary conversation is never consulted: step Sessions and primary Sessions are disjoint in the real store, so a fallback would put a conversation's harness beside a Run's sentence.

### Absent & error states

- **Dormant / Dead / Unknown process evidence:** Never produces `WorkAgent` (`null`). An unterminated row or unknown PID is not a live agent.
- **Launching Session (before `provider` or PID recorded):** Yields `null`.
- **Queued switch on a stopped Session (`project_pending_agent`):** Ignored — that is a plan for next open, not a running agent.
- **Any live Session that is not the running step's (primary conversation, side Session):** Never picked.
- **Between steps, at a checkpoint, or on a stopped Run:** `null`, even with an unended step row or an open conversation.
- **Unknown harness string:** Keeps raw `harness` id as display name prefix in `label`.
- **Null `model`:** `model: null`, `label` is harness display name alone (e.g. `"Claude"`).
- **Version skew (older peer Machine):** Omits `agent`, so decoding fails until the peer upgrades (`Machines move together`; no fallback or `#[serde(default)]`).

### Every consumer & affected file

- **Rust model & schema:** `rust/loopflow-model/src/contract/machine_state.rs` (`WorkAgent`, `WorkExecution.agent`), `rust/loopflow-model/src/contract/mod.rs` (export `WorkAgent`), `rust/loopflow-model/README.md`.
- **Rust storage:** `rust/loopflow-storage/src/sqlite/sessions.rs` (`MachineSession` + `machine_sessions` UNION), `rust/loopflow-storage/src/sqlite/machine_state.rs` (`CurrentStepFacts` + `work_facts_in` selecting `s.session_id`).
- **Rust projection & tests:** `rust/loopflow-execution/src/ops/machine_state.rs` (`sessions`, `project_execution`, `title_standing`, new 4-case test), `rust/loopflow/tests/step4_single_writer_e2e.rs` (3 `WorkExecution` literals).
- **Wire fixtures & schema (all 6 files):**
  - `tests/fixtures/dto/contract_machine_state.json` (populated `WorkAgent`)
  - `tests/fixtures/dto/contract_work_attendance.json` (`agent: null`)
  - `tests/fixtures/dto/server_schema.json` (regenerated via `lf server describe --json`)
  - `rust/loopflow-execution/tests/fixtures/dto/server/machine_stated.json`
  - `rust/loopflow-execution/tests/fixtures/dto/server/work_attended.json`
  - `rust/loopflow-execution/tests/fixtures/dto/server/work_auto_answered.json`
- **Swift contract mirror & test builders:**
  - `swift/Loopflow/Models/Contract/MachineState.swift` (`WorkAgent`, `WorkExecution.agent`)
  - `swift/LoopflowTests/WorkFixtureTransport.swift` (2 dict builders + `removeSessions` clearing `agent`)
  - `swift/LoopflowTests/WorkPortfolioTests.swift` (`execution(_:_:)` clearing `agent`)
  - `swift/LoopflowTests/SessionOverviewTests.swift` (JSON literal)
  - `swift/LoopflowiOSTests/TaskFeedTests.swift` (`HeldServer.execution`, also shared by `MobileTaskCreationTests.swift`)
- **Swift UI, catalog & docs:**
  - `swift/LoopflowDesign/Data/AgentsDrawer.swift` (`AgentRow(harness:)`)
  - `swift/LoopflowMac/Work/WorkAgentsDrawer.swift` (pass `harness: execution.agent?.label`)
  - `swift/LoopflowTests/DesignCatalog/DesignCatalogView.swift` (catalog rows with harness alone, harness + Machine, and neither)
  - Docs updated in `write-docs`: `docs/surfaces.md`, `docs/server.md`, `DESIGN.md`, `rust/loopflow-model/README.md`
- **Mobile:** Decodes `WorkExecution.agent` via shared `Loopflow` contract mirror; displays nothing new in this PR.

## Boundaries & security

- **Latency & query plans:** Zero extra queries, zero process spawns, zero catalog probes on state reads. Only two existing columns (`s.provider`, `s.model`) added to `machine_sessions` and one (`s.session_id`) to `work_facts_in`; `query_plans::machine_sessions_plan_over_candidates_and_seek_by_work` must remain green with zero growing scans.
- **Recovery & staleness:** Live process evidence comes from the existing OS PID + birth-time check (`ProcessIdentityEvidence::Live`), so crashed processes clear `agent` immediately on the next read without waiting for cleanup.
- **Security and privacy:** `lf security-review` is **not** required. This change reads already-persisted local `provider`/`model`/`session_id` fields on an existing authenticated Machine-state wire payload; no auth, secrets, credentials, Modal/Daytona forwarding, outbound telemetry, or untrusted input paths change.

## Visual Intent

- **Chrome budget.** Zero new chrome. One metadata fact folds into existing `AgentRow`; row height, drawer header, and five-row scroll cap do not change (`WindowFrameInvariantTests` heights stay exact).
- **Hierarchy.** Title dominates (`Typography.text`, `palette.text`), then status sentence (`Typography.meta`, `palette.textSecondary`), then trailing `harness · machine` (`Typography.meta`, `palette.textSecondary`, with `·` in `palette.textTertiary`). Under width pressure: `machine` keeps `.layoutPriority(1)` so it never truncates or drops; `harness` (wrapped in `ViewThatFits(in: .horizontal)` with `EmptyView`/zero-size fallback beside `machine`) drops whole before crushing the row, while `sentence` truncates with `…`. Tooltip (`.help`) and `.accessibilityValue` always include all present facts (`[title, sentence, harness, machine]` / `[sentence, harness, machine]`).
- **Surfaces and themes.** Reuse `AgentRow`, `MetaText`, `MetaLine.plainText`, `RowChrome`, `StatusDot` only. Neutral `textSecondary` in every theme — no monospace, no badges/capsules, no harness icons, no tones on agent names.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots`; directly inspect the Agents drawer PNGs in **Loopflow Dark**, **Loopflow Light**, and **Terracotta**, including a 400 pt drawer row carrying a long sentence, a long model ID (`Antigravity · gemini-4-neon-high`), and a remote Machine (`Studio Mac`) to verify crisp truncation/drop and spacing.

## What goes

- `AgentRow`'s standalone `if let machine { MetaText(machine).layoutPriority(1) }` folds into the unified trailing `harness · machine` cluster.
- Positional `Option<(RunStepId, bool)>` on `WorkFacts.current_step` is replaced by `Option<CurrentStepFacts>`.
- **Exclusions (follow-ups, not in this PR):** Mobile **Agents** tile display, `lf machine state` plain-text output, cached harness display-label catalog per Machine, and showing the last-exited agent on Stopped rows.

## Passes

### Pass 1: Storage, pick rule, Rust contract & wire fixtures (riskiest)
- Add `provider`/`model` to `MachineSession` (`sessions.rs`), `CurrentStepFacts` with `session` to `WorkFacts` (`machine_state.rs`).
- Add `WorkAgent` and `WorkExecution.agent` in `loopflow-model` (`#[serde(deserialize_with = "Option::deserialize")]`, `deny_unknown_fields`).
- Implement `WorkAgent` construction + pick rule in `ops/machine_state.rs`, update `title_standing` and the 3 `WorkExecution` literals in `step4_single_writer_e2e.rs`.
- Add the four-reading test in `ops/machine_state.rs`: live running step on `codex`/`gpt-6.2-sol` → that agent with its `session_id`; same step on `claude` with NULL model → label `Claude`; step process dead with a live primary conversation → `None`; unended step on a stopped or checkpoint-waiting Run with its process still live → `None`.
- Update all 5 JSON DTO fixtures (`contract_machine_state.json`, `contract_work_attendance.json`, `machine_stated.json`, `work_attended.json`, `work_auto_answered.json`) and regenerate `tests/fixtures/dto/server_schema.json` via `lf server describe --json`.
- Verify:
  ```bash
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model --lib contract:: < /dev/null
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::machine_state:: < /dev/null
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib query_plans:: < /dev/null
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::schema:: < /dev/null
  ```

### Pass 2: Swift contract mirror & test fixtures
- Add `WorkAgent` and `WorkExecution.agent` (`decode(WorkAgent?.self, forKey:)`, `encode(agent, forKey:)`) in `swift/Loopflow/Models/Contract/MachineState.swift`.
- Update all Swift fixture builders (`WorkFixtureTransport.swift`, `WorkPortfolioTests.swift`, `SessionOverviewTests.swift`, `TaskFeedTests.swift`).
- Verify:
  ```bash
  swift test --disable-sandbox --package-path swift --filter "ContractFixtureTests|ServerProtocolTests|DTOFixtureTests"
  ```

### Pass 3: Desktop `AgentRow`, catalog, screenshots & docs
- Add `harness: String? = nil` to `AgentRow` (`swift/LoopflowDesign/Data/AgentsDrawer.swift`) with trailing `harness · machine` layout (`ViewThatFits` dropping `harness` whole under pressure, `machine` at `.layoutPriority(1)`, tooltip and VoiceOver carrying all facts).
- Pass `harness: execution.agent?.label` in `swift/LoopflowMac/Work/WorkAgentsDrawer.swift`.
- Update `DesignCatalogView.swift` (and `WorkFixtureTransport` if needed for realistic Desktop Agents screenshots) so catalog and app screenshots exercise harness-only, harness + remote Machine, no-harness, and tight 400 pt overflow rows.
- Verify `docs/surfaces.md`, `docs/server.md`, `DESIGN.md`, and `rust/loopflow-model/README.md` still match the final implementation after screenshots.
- Verify `WindowFrameInvariantTests`, render screenshots (`uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots`), and inspect the Agents drawer PNGs across Loopflow Dark, Loopflow Light, and Terracotta.

## Deferred findings

For `ship-review`. None block this PR.

- **Two formatters for "Harness · model".** Swift `TranscriptSession.agentTitle(in:)` uses per-Machine catalog labels for interactive Sessions; Rust `WorkAgent.label` uses the harness display name and recorded model ID for step Sessions. They never describe the same Session, so no one sees both strings for one agent. Unify behind the Rust label when Mobile or `lf machine state` text adopts the fact (small, separate outcome).
- **`RunStatus` as owner.** The agent is a fact of the Run's current step, so `RunStatus.agent` is the tighter home. Not taken: `RunStatus` is also built in `ops/run/read.rs` without Sessions, and the Task names `WorkExecution`.
- **Waiting and stopped rows.** They show no harness. If wanted, the choices are the last step's recorded agent or the open conversation's harness, each as its own named field, never a fallback inside `agent`.
- **`WorkAgent.session_id` has no reader in this PR.** Kept as the fact's key; a later row action can open the step's Session with it.
