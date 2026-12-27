# Show which agent is running on each Agents row

Task 285706. Indivisible change, one PR, `desktop` flow. About 250 lines.

## What to build

Each row in the Desktop **Agents** drawer says which harness and model is
running that Work, beside the status sentence and the remote Machine:

```
○  Carry running harness…      Running design on desktop.   Claude · claude-fable-5-2
●  Release notes               Waiting for your reply at Publish?   Codex · gpt-5.2-codex · Studio Mac
●  Build Desktop               Stopped: tests failed.
```

A row with nothing evidently running shows no agent. Nothing is guessed from
config or from the last process that ran.

The answer is one fact per Work per Machine, chosen in Rust and carried on
`WorkExecution`, so the CLI (`lf work show --json`, `lf machine state --json`),
Desktop and Mobile read the same pick.

## Demo

Start a Run on a child Task, open its parent's conversation in Loopflow Dev,
expand **Agents**. The child's row reads `… · Claude · claude-fable-5-2`. Switch
the child's Session to Codex (`lf session switch`, or the composer switcher);
the row changes on the next state push. Stop the Run; the agent fact disappears.

Headless, from this very checkout while a step runs:

```bash
lf work show 285706 --json | jq .execution.agent
# {"session_id":"session_…","harness":"claude","model":"claude-fable-5-2","label":"Claude · claude-fable-5-2"}
```

## Observations

- `agent_sessions.provider` and `.model` already hold what the Session's
  current AgentProcess runs on. `record_session_agent`
  (`rust/loopflow-storage/src/sqlite/processes.rs:1208`) rewrites them when a
  retry or switch moves the conversation. No migration.
- `machine_sessions` (`rust/loopflow-storage/src/sqlite/sessions.rs:497`) is the
  one query behind every `WorkExecution.sessions`; it already selects process
  identity, and `ops/machine_state.rs::sessions` already turns that into Live /
  Dead / Unknown evidence. It does not select `provider` or `model`.
- `work_facts_in` (`rust/loopflow-storage/src/sqlite/machine_state.rs:255`)
  already joins the primary Run's newest unended `run_steps` row; that row has
  `session_id`, not yet read.
- Model display labels come only from `harness.catalog`, which spawns each
  harness CLI with a 5 s probe. Harness display names are static
  (`HarnessKind::display_name`).
- `TranscriptSession.agentTitle(in:)` in Swift joins harness and model with
  ` · ` using the catalog. The drawer spans Machines, each with its own catalog.
- `AgentRow` (`swift/LoopflowDesign/Data/AgentsDrawer.swift:55`) takes title,
  mark, sentence, optional machine. Two catalog/test call sites, one product
  call site (`WorkAgentsDrawer`).

## Data structures

`rust/loopflow-model/src/contract/machine_state.rs`:

```rust
/// The agent evidently running for a Work on the answering Machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkAgent {
    /// The Session whose AgentProcess this is.
    pub session_id: LfSessionId,
    /// Harness id as recorded, e.g. `claude`.
    pub harness: String,
    /// Recorded model id; `null` when the harness chose its own default.
    #[serde(deserialize_with = "Option::deserialize")]
    pub model: Option<String>,
    /// `Claude · claude-fable-5-2`, or `Claude` with no recorded model.
    pub label: String,
}

pub struct WorkExecution {
    …
    #[serde(deserialize_with = "Option::deserialize")]
    pub agent: Option<WorkAgent>,   // new, required-nullable
    pub sentence: String,
}
```

Swift mirror in `swift/Loopflow/Models/Contract/MachineState.swift`:
`public let agent: WorkAgent?` decoded with `decode(WorkAgent?.self, forKey:)`.

`label` is composed once in Rust: harness display name (raw id when the string
is not a known `HarnessKind`), then ` · ` and the model id when recorded. Model
ids are shown as recorded; a catalog label would need a probe per Machine
inside a state read.

## The pick

One rule, in `project_execution`, over the Sessions already listed for the Work
(those are already filtered to Live or Unknown evidence):

1. the Session of the primary Run's newest unended step, when its evidence is
   **Live** and a harness is recorded;
2. otherwise the Work's primary Session, on the same condition;
3. otherwise `null`.

Unknown evidence is not running. A Session still launching has no recorded
harness and yields `null`. A queued switch on a stopped Session
(`project_pending_agent`) is a plan for the next open, not a running agent, and
is not consulted. Other live Sessions under the Work (a second conversation, a
side Session) are never picked: a row names one agent, and those two are the
ones the status sentence is about.

## Key functions

- `MachineSession` gains `provider: Option<String>`, `model: Option<String>`;
  the live arm of the `machine_sessions` UNION selects `s.provider,s.model`, the
  dormant arm `NULL,NULL`. Keep the `query_plans` test passing unchanged.
- `WorkFacts.current_step` becomes a small struct
  `{ id: RunStepId, stop: bool, session: Option<LfSessionId> }` reading
  `s.session_id`.
- `ops/machine_state.rs::sessions` returns, beside each `SessionStatus`, an
  internal `Option<WorkAgent>` built only when evidence is Live and `provider`
  is set. `project_execution(facts, sessions)` applies the pick and drops the
  rest. `title_standing` passes none.
- `AgentRow` gains `agent: String? = nil`. Trailing facts become one line,
  `agent · machine`, after the sentence. When the row is tight the sentence
  truncates first, then the agent fact drops whole; the Machine name and title
  stay. Tooltip and VoiceOver value always carry all facts.
- `WorkAgentsDrawer` passes `execution.agent?.label`.

## Constraints

- Wire rule: no defaults. Every Rust constructor of `WorkExecution` (1 product,
  3 in `rust/loopflow/tests/step4_single_writer_e2e.rs`) and every Swift
  fixture builder (`WorkFixtureTransport`, `SessionOverviewTests`,
  `WorkPortfolioTests`, `TaskFeedTests`) states `agent`.
- A peer Machine on an older `lf` omits `agent`, so its reading fails to decode
  until it is upgraded. Machines move together; no fallback.
- No process spawn, catalog read or extra query round in the state read. Two
  more columns on an existing query, one on another.
- Evidence boundary: recorded `provider` on an unterminated row is not a
  running agent. Only Live process evidence produces `agent`.
- Mobile decodes the new key through the shared mirror and shows nothing new.

## Visual Intent

- **Chrome budget.** No new chrome. One more metadata fact inside an existing
  `AgentRow`; row height, drawer header and five-row cap unchanged
  (`WindowFrameInvariantTests` heights must not move).
- **Hierarchy.** Title dominates, then the status sentence; agent and Machine
  recede as `Typography.meta` in `textSecondary`. Under width pressure the
  agent fact is the first thing to drop whole.
- **Surfaces and themes.** `AgentRow`, `MetaText`/`MetaLine`, `RowChrome`,
  `StatusDot` only. No new tone: the agent fact is neutral in every theme, no
  monospace, no capsule or badge around harness names, no harness icons.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots
  --catalog` and `… screenshots`; inspect the Agents drawer PNGs in Loopflow
  Dark, Loopflow Light and Terracotta, including a 400 pt wide drawer with a
  long sentence, a long model id and a remote Machine on the same row.

## How to verify

```bash
cargo test -p loopflow-model --lib contract::
cargo test -p loopflow-execution --lib ops::machine_state::
cargo test -p loopflow-storage --lib query_plans::
cargo test -p loopflow --test integration dto_fixtures::
swift test --disable-sandbox --package-path swift --filter ContractFixtureTests
```

(Run cargo with `LF_*` unset and `< /dev/null`.)

New Rust test in `ops/machine_state.rs`, one store, four readings of
`execution(&store, &work).agent`:

- running step Session with a live agent on `codex` / `gpt-x` → that Session,
  label `Codex · gpt-x`;
- same step, agent process dead → falls to a live primary Session on `claude`
  with no model → label `Claude`;
- primary Session live but `provider` NULL → `None`;
- a third live Session on the Work that is neither → never picked.

Fixtures: `contract_machine_state.json` and `contract_work_attendance.json`
gain `agent` (one populated, the rest `null`); the existing remove-one-key
tests then prove both decoders require it. Regenerate `server_schema.json` with
`lf server describe --json` from the branch build.

## Delete — do not maintain

- Nothing retires. Do not add a `HarnessCatalogStore` lookup to the drawer, a
  per-Session `harness`/`model` on `SessionStatus`, or a Swift-side pick among
  `sessions`; each would be a second answer to the same question.
- `AgentRow`'s separate trailing `MetaText(machine)` folds into the one
  trailing fact line.

## Slices

1. **Store and pick** (riskiest: the rule against real rows). `MachineSession`
   columns, `current_step.session`, `WorkAgent`, `WorkExecution.agent`,
   projection, the four-reading test, Rust fixtures and schema.
2. **Swift mirror.** `WorkAgent`, `WorkExecution.agent`, fixture builders,
   `ContractFixtureTests`.
3. **Row.** `AgentRow(agent:)`, `WorkAgentsDrawer`, catalog entry showing an
   agent with and without a Machine, screenshots, one sentence each in
   `docs/surfaces.md` (Agents drawer: "status sentence, running agent and
   remote Machine") and `DESIGN.md` (`AgentsDrawer` line).

## Follow-ups, not in this PR

- Mobile **Agents** tiles could show the same `label`.
- `lf machine state` plain output could print it.

Placement: already under LOO-1270 in Wave `flow`.
