# Plan: Enforce merge-is-final in `update_task_pr` and collapse `PrPhase::is_settled()`

## Outcome & demo

- **Outcome:** Every Task PR write through `SqliteStore::update_task_pr` (and `SharedStore::update_task_pr`) enforces that `PrPhase::Merged` is final: repeating the same merged PR is a no-op, while attempting to revert, close, or change the publication or merge commit of an already-merged PR fails with `StoreError::InvalidData`. `settle_task_pr` disappears as a second write path, and `PrPhase::is_settled()` / `TaskPr::is_settled()` and the SQL twin `CurrentPr::settled` collapse into one `active` predicate so no symbol implies that `Abandoned` is final.
- **Demo (headless acceptance check):**
  ```bash
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::workspaces::tests:: < /dev/null
  ```
  Specifically proves `abandoned_pr_can_settle_as_merged_but_cannot_then_be_closed` (extended to assert that `update_task_pr` refuses reverting a merged PR to `Open`, closing it as `Abandoned`, or changing its `merge_commit`/`publication`, while allowing an idempotent repeat and allowing `Abandoned -> Open` and `Abandoned -> Merged`) and that `settle_task_pr_merged` rejects a non-merged PR. Also run focused `loopflow-execution` and `loopflow` PR tests:
  ```bash
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task::tests:: < /dev/null
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib pr_tests:: < /dev/null
  ```

## Noun inventory

| Noun | Disposition | Where it lives / why |
|---|---|---|
| `SqliteStore::update_task_pr` & `SharedStore::update_task_pr` | **survives** | Canonical Task PR write path; now enforces merge-is-final inside the `IMMEDIATE` transaction for every caller. |
| `SqliteStore::settle_task_pr` & `SharedStore::settle_task_pr` | **collapsed** | Folded into `update_task_pr`; had no distinct semantics once merge became the only final state. |
| `settle_task_pr_on` (`workspaces.rs`) | **collapsed** | Guard moved directly into private `update_task_pr(conn, pr)`. |
| `validate_task_pr_settlement` (`workspaces.rs`) | **deleted** | Replaced by `validate_task_pr(settled)` + explicit `settled.phase() != PrPhase::Merged` check in `settle_task_pr_merged`. |
| `SqliteStore::settle_task_pr_merged` & `SharedStore::settle_task_pr_merged` | **survives** | Owns write-once `merged_at` evidence (`TaskPrMergeEvidenceOutcome`), late `merged_at` re-publication, and conflict `github_observation` recording; delegates row persistence and merge-is-final enforcement to `update_task_pr(conn, settled)`. |
| `same_task_pr` (`workspaces.rs`) | **survives** | Defines idempotent equality for repeat writes of an already-merged PR (`id`, `task_id`, `sequence`, `slug`, `branch`, `base_commit`, `publication`, `merge_commit`). |
| `PrPhase::is_active` & `TaskPr::is_active` | **survives** | Single boolean predicate for live PR phases (`Working \| Publishing \| Open`). |
| `PrPhase::is_settled` & `TaskPr::is_settled` | **collapsed** | Folded into existing `PrPhase::is_active` / `TaskPr::is_active` (`!is_active()` for not-live, `is_active()` where callers previously double-negated `!is_settled()`). |
| `CurrentPr::settled` (`workspaces.rs`) | **collapsed** | `WORKSPACE_PR` computes it as `merge_commit IS NOT NULL OR abandoned_at IS NOT NULL` — the deleted `is_settled()` predicate in SQL, on the same table. Becomes `CurrentPr::active` (`merge_commit IS NULL AND abandoned_at IS NULL`); not a wire type. Readers: `ops/workspace.rs:1719` (`.filter(|pr| pr.active)`), `ops/workspace.rs:1777` (`!current.active`), one storage test. |
| `settle_task_pr_merged`, `settle_unowned_pr` | **survives** | Both names keep "settle": the first only ever records a merge (final), the second retires an unowned reservation row as `historical=1`. Neither claims a closed Task PR is final. |

No schema migrations or migration-only pieces are needed.

## Source of truth & affected surfaces

- **Canonical record & write boundary:** `pull_requests` table in SQLite, mutated for Task PRs via `SqliteStore::update_task_pr` and `SqliteStore::settle_task_pr_merged` in `rust/loopflow-storage/src/sqlite/workspaces.rs` (wrapped asynchronously by `SharedStore` in `rust/loopflow-execution/src/store/children.rs`).
- **Sibling `pull_requests` write paths audited:**
  - `RESERVE_WORKSPACE_PR`, `ATTACH_WORKSPACE_PR`, `RECORD_WORKSPACE_PR_COPY`, `release_task_workspace_in`, and the `workspace_to_pr_update` trigger all already filter `merge_commit IS NULL AND abandoned_at IS NULL`.
  - `settle_unowned_pr` only touches `task_id IS NULL AND historical=0` and immediately marks `historical=1`.
  - `insert_task_pr`, `reserve_workspace_pr`, and `archive_abandoned_prs` only set `historical=1` on superseded rows without altering `merge_commit` or phase.
  - `update_task_pr` was the only write path that could overwrite an already-merged row.
- **Exact `update_task_pr(conn, pr)` semantics:**
  1. `validate_task_pr(pr)?` (rejects invalid fields or both `merge_commit` and `abandoned_at`).
  2. `let current = task_pr_on(conn, &pr.id)?.ok_or(StoreError::NotFound)?;` (missing row or `task_id IS NULL` -> `StoreError::NotFound`).
  3. If `current.phase() == PrPhase::Merged`:
     - If `!same_task_pr(&current, pr)` -> `Err(StoreError::InvalidData(format!("Task PR {} is already merged", pr.id)))`.
     - Else -> `Ok(())` (idempotent no-op; preserves merged row without re-publishing).
  4. Otherwise (`Working`, `Publishing`, `Open`, or `Abandoned`): compute `publication_changed`, run the `UPDATE pull_requests ... WHERE id=?1 AND task_id=?2 AND sequence=?3 AND slug=?4 AND branch=?5 AND base_commit=?6 AND created_at=?12`, return `StoreError::NotFound` if `changed == 0`, and call `publish_task_pr(conn, pr)?` if `publication_changed`.
- **Exact `settle_task_pr_merged` semantics:**
  1. `validate_task_pr(settled)?`; if `settled.phase() != PrPhase::Merged`, return `Err(StoreError::InvalidData("Task PR merge transition requires a merged PR".into()))`.
  2. In `settle_task_pr_merged_in`: look up `merged_at, merge_commit IS NOT NULL` using `.optional()?.ok_or(StoreError::NotFound)?`, record `merged_at` on `Accepted`, call `update_task_pr(conn, settled)?` (rolling back the `IMMEDIATE` transaction if the existing merged PR differs), then handle late `merged_at` re-publication and `Conflict` `github_observation` exactly as before.
- **Consumers updated:**
  - `rust/loopflow-model/src/delivery.rs`: delete `PrPhase::is_settled`.
  - `rust/loopflow-storage/src/work/task/mod.rs`: delete `TaskPr::is_settled`.
  - `rust/loopflow-storage/src/sqlite/workspaces.rs`: fold `settle_task_pr` / `settle_task_pr_on` / `validate_task_pr_settlement` into `update_task_pr` and tighten `settle_task_pr_merged`; replace `is_settled()` calls at lines 634, 685, 1629 with `!is_active()`.
  - `rust/loopflow-execution/src/store/children.rs`: delete `SharedStore::settle_task_pr`.
  - `rust/loopflow-execution/src/ops/task/delivery.rs`: collapse the `else if pr.is_settled() { store.settle_task_pr } else { store.update_task_pr }` branch into `store.update_task_pr`; replace `is_settled()` calls at lines 266, 332, 412 with `is_active()` / `!is_active()`.
  - `rust/loopflow-execution/src/ops/task/lifecycle.rs`: replace `store.settle_task_pr(&pr)` with `store.update_task_pr(&pr)`.
  - `rust/loopflow-execution/src/ops/task.rs` & `rust/loopflow-execution/src/ops/task/checkout_explain.rs`: replace `TaskPr::is_settled` / `!active.is_settled()` with `!pr.is_active()` / `TaskPr::is_active`.
  - Tests calling `settle_task_pr` or `is_settled`: `rust/loopflow-storage/src/sqlite/workspaces.rs`, `rust/loopflow-execution/src/ops/task/tests.rs`, `rust/loopflow/tests/machine_commands.rs`, `rust/loopflow/tests/task_pr_range_tests.rs`, `rust/loopflow/tests/work/pr_tests.rs`.
- **Wire / Swift / Python surfaces:** Unchanged (`PrPhase` wire variants and JSON schema are untouched).

## Boundaries & security

- **Concurrency & atomicity:** `update_task_pr` and `settle_task_pr_merged` both run inside `TransactionBehavior::Immediate`, so reading `current` and updating `pull_requests` are atomic with respect to other writers on the Machine. Adding one PK lookup (`task_pr_on`) inside `update_task_pr` adds negligible latency (<1 ms).
- **Security & privacy:** No auth, secrets, outbound data, untrusted input, or server protocol changes; `lf security-review` is not needed.

## What goes

- **Deleted symbols:**
  - `PrPhase::is_settled` (`rust/loopflow-model/src/delivery.rs`)
  - `TaskPr::is_settled` (`rust/loopflow-storage/src/work/task/mod.rs`)
  - `SqliteStore::settle_task_pr`, `settle_task_pr_on`, `validate_task_pr_settlement` (`rust/loopflow-storage/src/sqlite/workspaces.rs`)
  - `SharedStore::settle_task_pr` (`rust/loopflow-execution/src/store/children.rs`)
- **Exclusions:**
  - `settle_task_pr_merged` keeps its name and `TaskPrMergeEvidenceOutcome` contract.

## Passes

### Pass 1 — Enforce merge-is-final in `update_task_pr`, collapse `settle_task_pr`, and collapse `is_settled()` into `is_active()`

1. Remove `PrPhase::is_settled` and `TaskPr::is_settled`.
2. Move the `current.phase() == PrPhase::Merged` guard from `settle_task_pr_on` into `update_task_pr(conn, pr)` in `rust/loopflow-storage/src/sqlite/workspaces.rs`, delete `SqliteStore::settle_task_pr`, `settle_task_pr_on`, `validate_task_pr_settlement`, and `SharedStore::settle_task_pr`, and require `settled.phase() == PrPhase::Merged` in `settle_task_pr_merged` (with `.optional()?.ok_or(StoreError::NotFound)?` on the initial lookup).
3. Update all production and test callers of `settle_task_pr` -> `update_task_pr` and `is_settled()` -> `!is_active()` (and `!is_settled()` -> `is_active()`).
4. Expand `rust/loopflow-storage/src/sqlite/workspaces.rs` unit tests to cover:
   - `update_task_pr` allows `Abandoned -> Open`, `Abandoned -> Merged`, and idempotent repeat of the same merged PR.
   - `update_task_pr` rejects mutating a merged PR back to `Open`, to `Abandoned`, or to a different `merge_commit` or `publication` (e.g., arming a merge request), leaving the stored row intact.
   - `settle_task_pr_merged` rejects an `Open` or `Abandoned` PR with `StoreError::InvalidData` and a missing PR with `StoreError::NotFound`.
5. Rename `CurrentPr::settled` to `CurrentPr::active`, inverting column 6 of `WORKSPACE_PR` to `merge_commit IS NULL AND abandoned_at IS NULL`, and update its two readers in `rust/loopflow-execution/src/ops/workspace.rs` and the assertion in `owned_workspace_records_publication_and_releases_the_settled_reservation`.
6. Verify with focused `cargo test` commands above and `cargo fmt --check`. The edited integration targets are not in those suites, so also compile them (one Cargo command):
   ```bash
   env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test machine_commands --test task_pr_range_tests --no-run < /dev/null
   ```
   `update_task_pr` is called from about fifteen test files; any fixture that moves a row again after setting `merge_commit` now fails with "already merged". Fix the fixture order, never the guard.

## Deferred findings

For `ship-review`; none blocks Pass 1.

- **A repeat write to a merged PR returns `Ok` without writing.** `same_task_pr` ignores `github_observation`, `ci_observation`, `linear_*` and `updated_at`, so a merged row drops those silently. This is today's `settle_task_pr_on` behavior moved verbatim, and no production caller reaches it: `refresh_task_pr` returns early on `Merged` (`delivery.rs:1103`) and nothing in production writes the Linear fields. Alternative if a post-merge observation ever needs recording: refuse only the differing write and let the matching one fall through to the ordinary `UPDATE`.
- **A reader holding a pre-merge copy now errors instead of overwriting.** The `NotFound`/`Degraded` observation writes (`delivery.rs:1141`, `1155`) and the merge-request writes (`delivery.rs:442`, `526`) surface "Task PR … is already merged" when another process recorded the merge in between. Correct for the armed-merge writes; for a status read it is an error where a quiet re-read would do. Note only — `lock_task_pr_mutation` already serializes writers that share a checkout.
- **`phase()` tests `abandoned_at` before `merge_commit`.** Harmless while `TaskPr::validate` rejects both set, but the order reads as "closed outranks merged", the opposite of this Task's rule.
