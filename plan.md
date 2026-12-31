# Route non-open PR observations in `pr_resync` through `reconcile_task_pr`

## Outcome & demo

When an idle Task with an unarmed open PR and a local checkout is merged or closed by hand on GitHub, the next 5-minute `lf server` `pr-resync` tick (or an immediate `lf machine resync <id> --json`) reconciles the PR state in SQLite instead of discarding it as `not_actionable`. For a hand-merged PR with a queued `lf work complete`, reconciliation marks the PR `Merged`, retains review evidence, appends `PrMerged`, completes the Task (`Done`), syncs the tracker/hub, and schedules checkout retirement — all in one GitHub GraphQL call. For a hand-merged PR without a queued completion, the PR records as `Merged` and the Task stays open. For a closed PR, the PR records as `Abandoned` and leaves the resync candidate pool on the next tick.

**Demo (headless acceptance check):**
Run the `dirty_unarmed_task_pr` integration suite in `rust/loopflow/tests/sync_tests.rs`:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test sync_tests dirty_unarmed_task_pr < /dev/null
```

The new test queues `lf work complete` on an idle unarmed Task with an open PR, flips the mocked `LoopflowPrMerge` response to `MERGED`, runs `lf machine resync <task-id> --json`, and proves:
1. Report status is `skipped` with `reason: "merged"`.
2. Exactly one `gh` call (`query LoopflowPrMerge(`) occurred.
3. SQLite records `PrPhase::Merged`, `TaskState::Done`, `task_completion_pending == None`, `task_retirement.is_some()`, and one `PrMerged` + one `Completed` event.
4. A second `lf machine resync <task-id> --json` returns `skipped` with `reason: "ineligible"` and zero `gh` calls.

## Noun inventory

Earlier PRs (#2515 queued leaf completion, #2522 moved settlement into `reconcile_task_pr_observation`) left `pr_resync` as the sole remaining Task PR observer that reads GitHub and discards `merged`/`closed` results. Auditing every PR observer in `rust/` (`observe_task_pr`, `pr_landing`, `land`, `pr`, `workspace`, `pr_resync`) confirms no other Task PR observer drops non-open observations, so no model redesign is needed — only connecting `pr_resync` to the single reconciliation path in `delivery.rs`.

| Noun | Disposition | Role / target |
|---|---|---|
| `pr_resync::observe` | **deleted** | Replaced by `open_unarmed_merge_state` (pure predicate over `&PrMergeObservation` shared by `attempt` and `require_unarmed`) so `attempt` retains the full `PrInfo` for non-open reconciliation. |
| `pr_resync::Outcome` | **survives** | Wire JSON enum for `lf machine resync --json` and `server/pr_resync.rs`. Keeps its 5 variants; reconciled non-open PRs return `Outcome::Skipped { reason: "merged" \| "closed" }`, which `Revision::check` treats as unsettled (`Ok(None)`) so the entry is dropped from `settled` and excluded on the next tick via `unarmed`. |
| `server::pr_resync::Revision` | **survives** | Tracks `(number, head, target, tip)` per `TaskPrId`. Hand merges advance `origin/<default>` or `origin/<parent>`, changing `tip` and triggering one `lf machine resync` within 5 minutes. Unchanged. |
| `delivery::observe_task_pr` | **survives** | Fetches `PrObservation` via REST (`observe_pr_by_number`/`observe_pr_by_branch`) under `lock_task_pr_mutation` and delegates persistence to `apply_task_pr_observation`. |
| `delivery::apply_task_pr_observation` | **survives** (factored internal fn) | Canonical single writer for applying a `PrInfo` reading to `TaskPr`: the `github_observation = Fresh` stamp and `task.observation` (today set in the REST `match`, outside the extracted region), stale merge-request invalidation, `Merged`/`Abandoned`/`Open` phase update, review evidence retention, and `PrMerged`/`PrOpened` event append. |
| `delivery::reconcile_task_pr_from` | **survives** (new `pub(in crate::ops)` entry) | Reconciles an already-fetched `PrInfo` obtained under a held `TaskPrMutationGuard`, verifies the Task's `active_task_pr` still matches `github_pr.number`, runs `apply_task_pr_observation`, drops the mutation lock, and calls the shared `settle_merged_task_pr` helper. Avoids a second REST `gh` call and works regardless of `origin` URL format. |
| `delivery::try_lock_task_pr_mutation` | **not added** (concept-review) | `pr_resync` calls the existing `lock_task_pr_mutation`; contention surfaces as `Outcome::Failed` with its existing message and is retried next tick, the same as `busy`. |

No storage tables, columns, or SQLite migrations are added or changed.

## Source of truth & affected surfaces

- **Canonical record:** `task_prs` (updated only via `delivery::apply_task_pr_observation` under `lf-pr-mutation.lock`) and `tasks` / `task_events` / `task_retirements` (updated via `settle_request(..., CompletionTrigger::Merged)` after dropping `lf-pr-mutation.lock`).
- **Why not call `reconcile_task_pr` (Cached) or `reconcile_task_pr_observation(..., Fresh)` directly from `pr_resync`?**
  1. `PrReadFreshness::Cached` returns a stale `Open` `TaskPr` whenever `github_observation` is within `PR_OBSERVATION_TTL` (60s) or `gh api --cache 60s` is warm, silently dropping the merge.
  2. `observe_pr_by_number` makes a redundant second GitHub API call after GraphQL already returned every field of `PrInfo` (`url`, `number`, `state`, `branch`, `merge_commit`, `merged_at`, `head_sha`), and risks split-brain failure if GraphQL succeeds and REST fails. (It also returns `Degraded` on the bare-remote test fixture; that is a fixture fact, not a reason.)
  3. Holding `TaskPrMutationGuard` across `observe_pr_merge` and handing ownership into `reconcile_task_pr_from` preserves the core `delivery.rs` lock invariant ("refuse overlap so a remote read begun before a push cannot overwrite the request or head recorded by a later command") — critical for `"closed"` PRs that could otherwise race with a concurrent reopen + push + auto-merge arm.
- **Consumers:**
  - `rust/loopflow-execution/src/ops/pr_resync.rs` (`attempt`, `require_unarmed`)
  - `rust/loopflow-execution/src/ops/task/delivery.rs` (`apply_task_pr_observation`, `settle_merged_task_pr`, `reconcile_task_pr_from`)
  - `rust/loopflow-execution/src/ops/task.rs` (internal re-export if needed; `delivery` is already `pub(super)`)
  - `rust/loopflow/src/server/pr_resync.rs` (unchanged; consumes `Outcome::Skipped` via `_ => return Ok(None)`)
  - `rust/loopflow/src/bin/lf.rs` (unchanged; prints `ResyncReport`)
  - `docs/work.md` (`## Finish`) and `docs/ops.md` (`### Keep open PRs mergeable`)
- **State & error handling:**
  - `observation.pr.state == "merged"` or `"closed"` AND `observation.pr.number == u64::from(number)`: routed to `reconcile_task_pr_from` BEFORE checking `head_sha` or `observation.request` (so PRs merged after a GitHub web suggestion/update-branch commit, or with a lagging `autoMergeRequest` field, still settle).
  - `observation.pr.state == "draft"`: stays on the `not_actionable` skip path (still open on GitHub; never calls `observe_required_checks` or mutates `task_prs`).
  - Mismatched active PR number under the mutation lock: `reconcile_task_pr_from` leaves the newer PR untouched and returns `Ok(None)`; `pr_resync` returns `skip("not_actionable")`.
  - Missing `merge_commit` on a `"merged"` GraphQL response: `apply_task_pr_observation` returns `Err`, reported as `Outcome::Failed`, retried on the next 5-minute tick.
  - Transient `settle_request` failure after `PrPhase::Merged` is persisted: `settle_merged_task_pr` logs a warning and preserves `completion_request` with `completion_error` (same contract as PR #2522; `lf work show` shows the retry command).
  - Contended `lf-pr-landing.lock`: `Outcome::Skipped { reason: "busy" }`. Contended `lf-pr-mutation.lock`: `Outcome::Failed` carrying the `lock_task_pr_mutation` message. Both make zero `gh` calls and retry next tick.

## Boundaries & security

- **Latency & API budget:** Zero additional GitHub API calls. Still bounded to one `git ls-remote` per repo per 5-minute tick and one GraphQL `LoopflowPrMerge` call per changed open unarmed PR. Reconciled PRs leave `unarmed` on the next tick.
- **Lock ordering:** `lock_landing` (`lf-pr-landing.lock`) -> `lock_task_pr_mutation` (`lf-pr-mutation.lock`), identical to `pr_landing::check_landing` -> `settle_task_landing` -> `observe_task_pr`, and both locks are non-blocking (`try_lock_exclusive`). `TaskPrMutationGuard` is dropped before `settle_request` (tracker/hub network I/O and `retirement::schedule`) and before `sync::start_owned_sync` (which acquires its own mutation lock).
- **Local work safety:** `attempt` keeps existing `unarmed`, `idle`, clean-checkout, and `already_handed_back` gates before calling GitHub. If local commits differ from a hand-merged PR head, `retirement::prepare_deletion` still checks local branch HEAD against `pr.head_sha()` and retains the checkout.
- **Security:** No auth, secret, credential, outbound telemetry, or untrusted-input surfaces change; `lf security-review` is not needed.

## What goes

- **Deleted symbol:** `pr_resync::observe` (replaced by `open_unarmed_merge_state`).
- **Updated test:** `dirty_unarmed_task_pr::skips_armed_unknown_closed_and_local_work` in `rust/loopflow/tests/sync_tests.rs` currently runs `"MERGED"` and `"CLOSED"` mid-loop on the same fixture before `"OPEN"/"BEHIND"`; once non-open observations reconcile the PR in SQLite, subsequent iterations on that fixture become `ineligible`. Remove `"MERGED"` and `"CLOSED"` from that open-PR skip loop and test them in dedicated reconciliation tests.
- **Exclusions:**
  - Paused (`held`), unassigned (no local checkout), dirty-checkout, already-handed-back, or non-idle Tasks remain outside `pr_resync` scope (`lf work complete <id>` remains the immediate check for those).
  - No changes to `server/pr_resync.rs::Revision` (e.g., not polling remote PR branch deletion for unmerged closures).
  - No new `Outcome` enum variant or wire schema change.

## Passes

### Pass 1 (whole change): Factor shared observation application in `delivery.rs`, wire `pr_resync.rs`, update tests and docs

1. **`rust/loopflow-execution/src/ops/task/delivery.rs`**
   - Extract `apply_task_pr_observation` (lines 1090–1267 of `observe_task_pr`, plus the `Fresh` stamp from the `PrObservation::Fresh` arm so both transports stamp identically) and `settle_merged_task_pr` (from `reconcile_task_pr_observation`).
   - Add `pub(in crate::ops) async fn reconcile_task_pr_from(store: &SharedStore, task: &mut Task, github_pr: crate::ops::pr::PrInfo, mutation: TaskPrMutationGuard) -> OpsResult<Option<TaskPr>>` that validates `active_task_pr` matches `github_pr.number` under `mutation`, calls `apply_task_pr_observation` unless already `PrPhase::Merged`, drops `mutation`, and runs `settle_merged_task_pr`.
2. **`rust/loopflow-execution/src/ops/pr_resync.rs`**
   - Pass `&SharedStore` into `attempt`.
   - Replace `observe` with `open_unarmed_merge_state` and update `require_unarmed` to call `observe_pr_merge` + `open_unarmed_merge_state`.
   - In `attempt`, acquire `lock_task_pr_mutation(repo)?`, call `observe_pr_merge(repo, number.into())?`, and when `observation.pr.number == u64::from(number) && matches!(observation.pr.state.as_str(), "merged" | "closed")`, load the Task and call `reconcile_task_pr_from`, returning `skip("merged")` / `skip("closed")` (or `skip("not_actionable")` if the active PR changed). Otherwise drop `mutation` and evaluate `open_unarmed_merge_state`.
3. **Tests (`rust/loopflow/tests/sync_tests.rs`)**
   - Adjust `skips_armed_unknown_closed_and_local_work` to keep open/draft/armed/unknown/dirty/local-commit skip cases on the open fixture.
   - Add focused tests in `dirty_unarmed_task_pr`:
     - Hand-merged PR with queued completion settles to `Done`, clears pending completion, schedules retirement, emits `PrMerged` + `Completed`, stamps `github_observation` `Fresh`, returns `skipped`/`merged` with 1 `gh` call, and next resync returns `skipped`/`ineligible` with 0 `gh` calls.
     - Hand-merged PR without queued completion records `PrPhase::Merged` and leaves Task open (`Idle`/`Ready`).
     - Hand-merged PR whose GitHub `head_sha` differs from local `HEAD` still reconciles and settles queued completion.
     - Closed PR reconciles to `PrPhase::Abandoned`, returns `skipped`/`closed`, leaves Task open, and next resync returns `skipped`/`ineligible` with 0 `gh` calls.
     - Contended `lf-pr-mutation.lock` returns `failed` with 0 `gh` calls.
4. **Docs (`docs/work.md`, `docs/ops.md`)** — updated before implementation:
   - `docs/work.md` (`## File follow-ups from a Task`, `## Finish`)
   - `docs/ops.md` (`### Keep open PRs mergeable`)
5. **Verification**
   - Run `dirty_unarmed_task_pr` in `sync_tests`, `server::pr_resync` unit tests, and `work` `pr_tests::` with `LF_*` unset and `< /dev/null`.

## Deferred findings

From concept-review of the plan (`.lf/scratch/concept-review.html`). None blocks the outcome.

1. **`skipped`/`merged` names a pass that completed a Task.** Every other `Skipped` reason means nothing happened. Alternative: one `Outcome::Reconciled` variant, already handled by the server's `_ => Ok(None)` arm. Kept as planned; no reader distinguishes them.
2. **`already_handed_back` is checked before GitHub is read** (note, speculative). A handed-back conflict resolved in GitHub's web editor and merged there leaves local `HEAD` unchanged, so the tick never reconciles it. Reading first costs one GraphQL call per handed-back PR per tick once the target moves. No recorded case; status reads still settle it.
3. **Landing reads twice** (separate outcome, small). `pr_landing.rs:90` reads by GraphQL, then `settle_task_landing` → `observe_task_pr(Fresh)` reads by REST. It can hand its reading to `reconcile_task_pr_from`.
4. **Challenge to recorded direction 1a: the timer's reach follows checkout-rewrite gates, which recording a merge does not need** (separate outcome, medium). Paused, checkout-less, dirty and handed-back Tasks still wait for a status read. Alternative: the server watches `task_completion_pending` rows with an open PR using the same per-repo `ls-remote` detector and no checkout gates. Docs in this Task must state the limit.

