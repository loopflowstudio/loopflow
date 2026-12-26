# LOO-653 Plan: Deliver an open PR at `end` when Auto is on (and verify multi-option checkpoints)

## Historical context & what survives at HEAD (`ed5e4ad3c`)

LOO-653 was filed on 2026-10-27 for two failures from the same morning after LOO-642 (PR #1736) was reverted in LOO-648 (PR #1741):

1. **Multi-route stage refusal (`lf ship LOO-633 --graph code` at `demo` with routes `pursue` and `deliver`) — superseded and deleted.**
   - PR #1976 (`LOO-968`) removed `lf ship` and made `auto` a Task setting (`task_auto`, `work.auto`, `lf work update <WORK> --auto on|off`).
   - PR #2042 (`LOO-1096`) replaced stage-and-route workflows with compiled Flows using standalone checkpoints (`- checkpoint`) and loop verdicts (`advance | iterate | blocked`), plus `xor` branches routed by `xor-route`.
   - PR #2049 (`LOO-1108`) removed `verify` so `code` ends directly at `deliver`.
   - Today, `code.yaml` is `flow: plan` → `loop: [flow: build, step: ship-review, checkpoint]` → `flow: deliver`. At `checkpoint`, `ship-review` already records a `GraphVerdict`; `work.auto(auto: true)` and `lf work update <ID> --auto on` + `lf run <ID>` follow `advance` into `deliver` and `iterate` back into `build` (continuing automatically via `continue_at_breakpoint` while `auto == On`), while `blocked` rightly holds for an explicit `--decision` (`an_auto_run_blocked_at_verification_waits_there_without_building_again`).
2. **Task at `end` with an open PR retrying completion instead of delivering it (LOO-604) — still broken at HEAD.**
   - Finishing a named non-landing Flow that publishes a PR (`pursue`, `redesign`, `deep-clean`, or a custom Flow without `land`) puts the Task at `step = "end"` and writes `work_local.completion_request` (`arrive_in` → `complete_work_at_end`), which fails immediately with `"Task <ID> cannot complete: its pull request has not merged; merge it or abandon the Task"`.
   - Calling `work.auto` (`auto: true` → `engine::task::auto_on` → `ops::task::auto::on_before_run`) hits `row.step == END` (`rust/loopflow-execution/src/ops/task/auto.rs:150-155`), calls `settle_pending_completion`, and fails with the same unmerged-PR refusal instead of taking up `deliver`.
   - Calling `lf work update <ID> --auto on` followed by `lf run <ID>` hits `select_task_run_at`'s `step == END` arm (`rust/loopflow-execution/src/ops/task.rs:1154`) and refuses with `"Task <ID> is at the end of graph <name>..."` instead of taking up `deliver`.
   - Replacing an ended primary Run with a new Flow (`admit_in(..., replace: true)`) leaves the stale `work_local.completion_request` from the replaced Run intact, so `lf work show` still reports `"Completion pending: its pull request has not merged"` while `deliver` runs.

## Outcome & demo

When a Task with `auto: on` stands at `end` of a Flow other than `deliver` and has an active PR in `PrPhase::Open`:
- `work.auto` (`auto: true`, Desktop/Mobile Auto toggle) and `lf work update <ID> --auto on` + `lf run <ID>` both take up the `deliver` Flow once (`reflect` → `cmd: land`) instead of retrying completion or refusing at `end`.
- Replacing the ended Run clears any stale pending completion from the replaced Run, so status reflects the active `deliver` Run until `deliver` reaches `end` and settles completion on the merged PR.
- If the PR already merged on GitHub before `work.auto(auto: true)` runs, cached PR reconciliation sees `PrPhase::Merged` and settles completion directly without launching `deliver`.
- If `deliver` itself reaches `end` with the PR still open, neither path loops: `work.auto(auto: true)` reports the unmerged-PR completion refusal and `lf run <ID>` refuses at `end`.
- When `auto` is `off` or unset, or the Task has no published open PR (`None`, `Working`, `Publishing`, `Merged`, `Abandoned`), existing `end` behavior is unchanged.
- A loop-checkpoint regression test also pins `work.auto(auto: true)` and `lf work update --auto on` + `lf run` moving a Task parked at a loop checkpoint (both `iterate` and `advance` verdicts) through to `deliver` and `end`.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test integration work::task_graph_launch_tests::auto_on_at_end_delivers_open_pr_once_and_does_not_loop < /dev/null
```
Proves end-to-end with fixture `gh` and agent stand-ins:
1. A Task finishes a PR-publishing Flow without `land` (`pursue`-shaped) at `end` with an open PR and `completion_pending` set.
2. `lf run <ID>` without `auto: on` still refuses at `end`.
3. `work.auto(auto: true)` (and, in a sibling case, `lf work update <ID> --auto on` + `lf run <ID>`) clears the stale pending completion, takes up `deliver`, lands the PR, reaches `end`, and completes the Task (`state == "done"`).
4. If `deliver` finishes at `end` with the PR still open, a second `work.auto(auto: true)` or `lf run <ID>` refuses without starting `deliver` again.
5. A loop-checkpoint test (`auto_on_at_loop_checkpoint_iterates_and_advances_to_deliver`) proves a Task parked at a loop breakpoint advances cleanly into `deliver` on both `work.auto(auto: true)` and CLI `--auto on` + `lf run`.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `lf ship` command & ship carrier loop | `deleted` (already gone in PR #1976) | Replaced by `task_auto` + `work.auto` + `lf work update --auto on\|off` |
| Multi-route stage selector (`demo` → `pursue` \| `deliver`) | `deleted` (already gone in PR #2042) | Replaced by compiled Flows, standalone `checkpoint` stops, loop `GraphVerdict`, and `xor` routers |
| Two-tier ship approval (`tasks.ship_lands`, `lf ship --recover`) | `deleted` (reverted in PR #1741; not reintroduced) | Single `AutoState::{On, Off}` in `task_auto` remains the only automation approval |
| `AutoState` (`task_auto` row) | `survives` | Single source of truth for whether a Task crosses checkpoints and lands automatically; also gates `deliver` at `end` |
| `TaskPr` / `PrPhase::Open` (`pull_requests`) | `survives` | Canonical proof that a published, unmerged PR exists and needs `deliver` |
| `DELIVER_GRAPH = "deliver"` / `deliver_at_end` predicate | `collapsed` into `ops::task` selection | Shared pure check called by both `auto::on_before_run` and `select_task_run_at`; no new table, column, flag, or RPC |
| Flow chosen for an unnamed run (`lf run <WORK>` with no Flow) | `collapsed` into one chooser | The `(None, None)` arm of `select_task_run_at` is the only place a Flow is picked without a name: no primary Run → configured default (`load_default`); ended Run with an open PR under Auto → `deliver`. No second selector elsewhere |
| `work_local.completion_request` | `survives` | Tracks pending completion from `end` arrival; cleared in `admit_in` when `replace == true` starts a fresh primary Run |
| `Settled::Ended` (`ops::task::auto`) | `survives` | Still returned when a Task at `end` has nothing left to deliver (no open PR, merged PR, or `deliver` already ended) |

Migration-only pieces: **none** (zero schema, migration, or wire DTO changes).

## Source of truth & affected surfaces

- **Canonical state:**
  - `runs` (`primary_runs` view): current Flow (`graph`), position (`step`), live carrier (`lf_process_id`).
  - `task_auto`: Task's `AutoState` (`On` | `Off` | absent).
  - `pull_requests` (`SqliteStore::active_task_pr`): active PR and `TaskPr::phase()`.
  - `work_local`: `completion_request` / `completion_error`.
- **Single decision point:**
  - `pub(super) fn deliver_at_end(sqlite: &SqliteStore, task: &Task, row: &TaskGraphRow) -> OpsResult<bool>` in `rust/loopflow-execution/src/ops/task.rs`.
  - Returns `true` iff `row.run.is_none()`, `row.step == END`, `row.graph.name != "deliver"`, `sqlite.task_auto(&task.id)?` has `AutoState::On`, and `sqlite.active_task_pr(&task.id)?` has `PrPhase::Open`.
- **Consumers (all share the same predicate):**
  1. `ops::task::auto::on_before_run` (`rust/loopflow-execution/src/ops/task/auto.rs`): when `primary` is at `END` (not running, not paused), first calls `reconcile_task_pr_observation(&store, &mut task, PrReadFreshness::Cached).await?` so a PR already merged on GitHub transitions to `PrPhase::Merged`. Then checks `deliver_at_end`: if `true`, returns `Ok(Some(None))` so `engine::task::auto_on` falls through to `engine::task::run`; otherwise settles pending completion and returns `Settled::Ended`.
  2. `ops::task::select_task_run_at` (`rust/loopflow-execution/src/ops/task.rs`): the ended row is dropped by the existing `current.filter(...)` and the choice lands in the existing unnamed `(None, None)` arm beside `load_default` — one chooser, not a new branch ahead of the match. Concretely, when `options.flow.is_none() && requested.is_none() && from.is_none() && options.at_arrival.is_none() && options.decision.is_none()` and `current` satisfies `deliver_at_end`, loads `definitions.load("deliver", "")?` as `SelectedGraph::TakeUp` instead of continuing the ended row. This simultaneously serves `lf run <WORK>`, `engine::task::auto_on`, and read-only `ops::task::explain::explain_task_run` (which predicts `deliver` and `merges: true`).
  3. `SqliteStore::admit_in` (`rust/loopflow-storage/src/sqlite/runs.rs`): when `replace == true`, calls `super::work_local::clear_completion_in(tx, task)?` in the same transaction that replaces the primary Run, so stale pending-completion errors from the replaced Run clear atomically when `deliver` (or any replacement Flow) starts.
     - **Why this is required, not cosmetic:** a pending request is what completes a Task when a merge is observed (`settle_task_landing` → `apply_merged_task_landing` → `reconcile_task_completion`). Left in place, the request from the ended `pursue` Run would complete the Task the moment `land` merges, while the `deliver` Run is still live at `land`. Cleared, completion comes from `deliver`'s own arrival at `end`, the same as `code`. The rule being applied: a completion request belongs to the primary Run standing at `end`.
     - **Known cost:** if `deliver` fails at `land` and the PR is then merged by hand, nothing is pending, so the Task stays open until `lf run <ID>` or `lf task complete <ID>` — the same as a `code` Run that failed at `land` today.
  4. Docs (updated in place):
     - `docs/orchestration.md` (`### Auto`): example and rules for taking up `deliver` once at `end` with an open PR under Auto, clearing stale pending completion, settling already-merged PRs directly on `work.auto`, and stopping without looping.
     - `docs/work.md` (`### Pause a Task`): clarifies that turning Auto on + `lf run` also lands an open PR at `end` of a non-landing Flow, while `lf work complete` is for `end` with no open PR or once merged.
     - `docs/server.md` (`work.auto`): notes that turning Auto on at `end` of a Flow other than `deliver` with an open PR takes up `deliver` once (or settles completion if already merged).
- **Absent / error states:**
  - No PR (`None`) or unpublished PR (`Working`/`Publishing`) or `Abandoned` or `Merged` → `deliver_at_end` returns `false`; `auto::on_before_run` settles completion (or surfaces the existing refusal), `select_task_run_at` refuses at `end`.
  - GitHub observation degraded during `reconcile_task_pr_observation(..., Cached)` → cached `PrPhase::Open` stays intact and `deliver` runs `cmd: land` (which owns live GitHub convergence).
  - Concurrent `--auto off` between `select_task_run_at` and `admit_workspace_and_run` → rejected atomically by `expected_auto` CAS (`StoreError::Stale`), never launching `deliver` after auto was turned off.
  - Repository shadows `deliver` with invalid YAML → `definitions.load("deliver", "")` returns the standard load error before writing anything.
  - `deliver` itself ends with PR still open → `row.graph.name == "deliver"` makes `deliver_at_end` return `false`, stopping cleanly with no retry loop.

## Boundaries & security

- **Latency & I/O:** `select_task_run_at` remains pure local SQLite (no network calls, preserving `explain_task_run` speed and determinism). `auto::on_before_run` uses `PrReadFreshness::Cached`, which is a zero-network read when warm and at most one `gh` lookup when cold — identical to `settle_completion` right below it.
- **Concurrency & recovery:** `admit_workspace_and_run` already fences both `expected` primary row and `expected_auto` in an `IMMEDIATE` transaction; `clear_completion_in` joins that same transaction.
- **Security:** No auth, secrets, outbound data, network surface, or untrusted input changes. `lf security-review` is not required.

## What goes

- Nothing deleted from the codebase (`lf ship`, `tasks.shipped_at`, and multi-route stage graphs were already removed in PRs #1976/#2042; remaining historical schema drops belong to LOO-971 / LOO-1100).
- **Exclusions (do not change here):**
  - Do not change `lf work update <WORK> --auto on` to start runs from CLI (documented CLI separation in `docs/orchestration.md:789`; `work.auto` starts runs, CLI separates setting `--auto on` from `lf run`).
  - Do not override `GraphDecision::Blocked` at checkpoints when `auto: on` (`an_auto_run_blocked_at_verification_waits_there_without_building_again`).
  - Do not reintroduce two-tier approvals (`ship_lands`), `--recover`, or new CLI flags.
  - Do not touch `auto::off` semantics (tracked separately in LOO-1010).

## Passes

Single end-to-end pass (small, self-contained change across 4 code files + docs + tests):

1. **Core selection & atomic completion clearing:**
   - Add `deliver_at_end` in `rust/loopflow-execution/src/ops/task.rs` and wire it into `select_task_run_at` (loading `"deliver"` via `definitions.load("deliver", "")?` as `SelectedGraph::TakeUp`).
   - Update `ops::task::auto::on_before_run` in `rust/loopflow-execution/src/ops/task/auto.rs` to refresh cached PR observation at `END` and return `Ok(Some(None))` when `deliver_at_end` holds.
   - Clear stale pending completion via `super::work_local::clear_completion_in(tx, task)?` in `admit_in` (`rust/loopflow-storage/src/sqlite/runs.rs`) when `replace == true`.
2. **Unit & integration tests + docs:**
   - Unit tests in `rust/loopflow-execution/src/ops/task/tests.rs` covering `select_task_run_at` / `deliver_at_end` (open PR + auto on → `TakeUp("deliver")`; auto off/unset → error; `deliver` already at `end` → error; merged/no/working PR → error; explicit `--from` / `<graph>` overrides `deliver`).
   - Storage unit test verifying `admit_in(..., replace: true)` clears `task_completion_pending`.
   - Integration tests in `rust/loopflow/tests/work/task_graph_launch_tests.rs`:
     - `auto_on_at_end_delivers_open_pr_once_and_does_not_loop` (covers both `work.auto(auto: true)` and CLI `--auto on` + `lf run`, cached merged PR completing without `deliver`, and `deliver` ending with PR still open not looping).
     - Loop checkpoint under Auto: `auto_on_runs_workers_through_their_breakpoints`, `a_waited_auto_on_accepts_the_last_review_without_replaying_its_worker`, and `an_auto_run_blocked_at_verification_waits_there_without_building_again` already pin Auto crossing breakpoints and holding on `blocked`. Read them first and add `auto_on_at_loop_checkpoint_iterates_and_advances_to_deliver` only for the arm they leave unpinned (an `iterate` verdict returning to `build`, then `advance` into `deliver`); do not restate what they cover.
   - Docs updated in place: `docs/orchestration.md`, `docs/work.md`, `docs/server.md` (verify against final behavior after implementation).
   - Run focused Cargo tests (`loopflow-storage`, `loopflow-execution`, and the new/existing `task_graph_launch_tests`) plus `cargo fmt --check`.

## Deferred findings

For `ship-review`; none blocks this pass.

- **Auto already on when a non-landing Flow arrives at `end`** (for example `auto: on` in configuration with `pursue`): arrival still stops at the published PR and reports the unmerged-PR refusal; `deliver` starts only on the next `lf run <ID>` or `work.auto`. Kept deliberately — `pursue` means "stop at a published PR" — but the Desktop Auto control is already on in that state, so the only way forward there is the CLI or off-then-on. Separate outcome if it bites: either arrival continues into `deliver` in the same carrier (as `continue_at_breakpoint` does), or Desktop offers "Deliver" at `end`. Cost: small in Rust, plus a Desktop pass.
- **Configuration-set Auto counts as on for `deliver_at_end`** (`Starter::Config`): in a repository with `auto: on`, a plain `lf run <ID>` on a Task that ended `pursue` merges a PR nobody reviewed, where today it refuses with a hint. Consistent with `code` under the same configuration, and `lf run` prints its `merges:` line first. Recorded in `questions.md` (5) because an individual merge cannot be undone.
- **`row.graph.name != "deliver"` guards a state `land` should not produce** (`deliver` at `end` with the PR still open; `land` stays until the merge). It is a name comparison standing in for "this Flow already tried to land"; `graph.reaches_landing(start, true, merges)` is the structural form if a custom landing Flow ever needs the same stop. Demo step 4 needs a fixture to reach that state at all. Note only.
- **`lf run <ID> --from <step>` from `end` keeps the old completion request** (it continues the row; `admit_in(replace: true)` is not on that path), so a hand merge mid-run completes the Task under a live Run. Same rule as consumer 3, different door. Separate outcome, small: clear where a Run starts from an ended row.
- **The Task title names deleted nouns** (`lf ship`, "a stage with more than one route"). The PR title should describe what ships: turning Auto on at `end` delivers the open PR.
