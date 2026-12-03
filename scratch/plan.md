# LOO-1225: Remove thin `gh` wrappers and collapse `lf pr`

## User-visible outcome

`lf pr` shrinks from ten subcommands (plus bare `lf pr`) to three distinct lifecycle verbs, each owning factory state and multi-step invariants:

```bash
lf pr publish [--draft]   # commit, push, generate Task-normalized PR copy, retarget stack, keep scratch/
lf pr submit              # commit, sync, clear branch-added scratch/, push exact head, mark ready for manual merge
lf pr land [--wait-and-fix] # commit, sync, clear branch-added scratch/, push exact head, arm auto-merge (and watch/repair CI)
```

- Bare `lf pr` prints subcommand help instead of calling `gh pr view`.
- Reading PR status, checks, failed check logs, reviews, requesting reviewers, opening a PR in the browser, and closing a non-Task branch's PR move to native `gh` (`gh pr view`, `gh pr view --web`, `gh pr checks`, `gh run view --log`, `gh pr edit --add-reviewer`, `gh pr close` + `lf wt prune`).
- `lf repo people` is removed; `github_people` is marked `-- leaving: github_people LOO-1225`.
- `lf pr reconcile` is removed; `lf task complete <ID>` observes a manually merged PR live from GitHub (`PrReadFreshness::Fresh`) instead of relying on a separate reconcile pass.
- `lf pr open` collapses into `lf pr publish --draft` (no browser launch).
- `lf pr arm` collapses into bare `lf pr land` (shortcut `lf land`). `ci-fix` re-arms with bare `lf land`.
- The server protocol drops 8 unused operations (`pr.request_review`, `pr.reviews`, `pr.checks`, `pr.abandon`, `pr.reconcile`, `pr.open`, `pr.arm`, `repo.people`), adds explicit `draft: bool` to `pr.publish`, and advances `REVISION` from `11` to `12` (`MIN_REVISION` stays `10`).

## Acceptance check

```bash
# 1. Removed CLI surfaces fail cleanly; bare `lf pr` prints the 3-verb help
lf pr --help                     # lists only publish, submit, land
lf pr request-review --help      # non-zero (unknown subcommand)
lf pr reviews --help             # non-zero
lf pr checks --help              # non-zero
lf pr abandon --help             # non-zero
lf pr reconcile --help           # non-zero
lf pr open --help                # non-zero
lf pr arm --help                 # non-zero
lf repo people --help            # non-zero

# 2. Schema, storage, architecture, Rust and Swift contract checks pass
uv run python scripts/check_migrations.py
uv run python scripts/schema_page.py --check
uv run python scripts/check_architecture.py
cargo test -p loopflow-definitions --lib
cargo test -p loopflow-storage --lib
cargo test -p loopflow-execution --lib ops::pr:: engine::pr::
cargo test -p loopflow --lib lf::
cargo test -p loopflow --test integration served_reads:: server::
swift test --package-path swift --filter ServerProtocolTests
```

End-to-end demo scenario (verified in `rust/loopflow/tests/work/local_planning.rs` and `rust/loopflow/tests/work/pr_tests.rs`):
1. In a Task worktree, `lf pr publish --draft` creates a draft PR attached to the Task without opening a browser; `lf pr publish` promotes it to ready.
2. `lf land` arms exact-head auto-merge and returns without watching.
3. Merging the PR out-of-band on GitHub and running `lf task complete <ID>` immediately observes the merge live and completes the Task without any `lf pr reconcile` step.

## Source of truth

- **CLI surface:** `PrCommand` and `RepoCommand` in `rust/loopflow/src/lf/mod.rs`.
- **Engine & server wire contract:** `rust/loopflow-execution/src/engine/pr.rs`, `rust/loopflow/src/lf/commands/{read,write}.rs`, `rust/loopflow-execution/src/machine/wire.rs` (`REVISION = 12`, `MIN_REVISION = 10`), and generated `tests/fixtures/dto/server_schema.json`.
- **Swift client mirror:** `swift/Loopflow/Services/{ServerProtocol,RegistryQuery}.swift` verified against `server_schema.json` by `swift/LoopflowTests/ServerProtocolTests.swift`.
- **SQLite schema:** `rust/loopflow-storage/src/migrations/remove_github_people.sql` (`-- leaving: github_people LOO-1225`) and generated `rust/loopflow-storage/SCHEMA.md`.
- **GitHub PR state:** GitHub remains authoritative; Desktop (`swift/LoopflowMac/PullRequestStore.swift`) already queries `gh pr view` directly and uses none of the removed server operations.

## Audit findings and choices (made for review)

### 1. `lf pr reconcile` → Delete (made for review)
- **Finding:** `ops::pr_landing::reconcile_repository` has zero automated callers (`lf server`, Desktop, builtin Graphs, and builtin Skills never invoke it). `lf land --wait-and-fix` calls `reconcile_pr_landing` directly; `lf repo release` calls `reconcile_armed_pr` directly; `lf pr publish` and `lf land` already run `refresh_task_pr_for_publication` and `reconcile_checkout_pr` to recover lost PR links or detect prior merges.
- **Gap closed:** `lf task complete` (`rust/loopflow-execution/src/ops/task.rs:2988`) used `PrReadFreshness::Cached` (60s TTL), which could briefly miss a manual GitHub merge. Switching `lf task complete` to `PrReadFreshness::Fresh` when `pr.phase() != PrPhase::Merged` lets explicit Task completion observe manual merges live on the first try. `lf task abandon` (`rust/loopflow-execution/src/ops/task/lifecycle.rs:222`) updates its out-of-band merge error to name `lf task complete <id>` rather than reconciling.
- **Passed over:** Keeping `lf pr reconcile` for hypothetical cron-driven settlement. Nobody schedules it, and keeping it retains `DeliveryCheck`, `reconcile_repository`, `cleanup_landed_pr`, `reconcile_delivered_task`, a server op, a Swift mirror, and two DTO fixtures.

### 2. `lf pr open` vs `lf pr publish` → Collapse into `lf pr publish [--draft]` (made for review)
- **Finding:** `engine::pr::open` and `engine::pr::publish` call the exact same `prepare(..., draft, progress)` function with `draft: true` vs `draft: false`. The sole extra behavior of CLI `lf pr open` was `ops::present::present_pr_review` (`rust/loopflow-execution/src/ops/present.rs`, 31 lines, single-variant enum `ReviewSurface::GithubBrowser` calling `open_url_checked`). On the server wire (`Write::PrOpen`), no browser opened at all. Zero Desktop UI, zero builtin Skills, and zero builtin Graphs call `lf pr open`.
- **Choice:** Delete `lf pr open`, `engine::pr::open`, `Write::PrOpen`, `ServedWrite.prOpen`, `pr_open.json`, and `ops/present.rs`. Add `--draft` to `lf pr publish` and explicit `draft: bool` to `Write::PrPublish` / `ServedWrite.prPublish` so draft creation keeps Task copy normalization, stack retargeting, and durability. Opening a PR in a browser is `gh pr view --web`.
- **Passed over:** Deleting draft creation entirely (draft PRs with Task context and stack targeting are still useful during exploration and `qa/` verification) or keeping `lf pr open` as a browser-launching alias.

### 3. `lf pr arm` vs `lf pr land` → Collapse into `lf pr land [--wait-and-fix]`, keep bare `lf land` (made for review)
- **Finding:** CLI `lf pr arm` and bare `lf pr land` (`wait_and_fix: false`) both execute `land_in` with `wait_and_fix: false`. The only real caller of `lf arm` was `ci-fix.md` (and two diagnostic strings in `pr_landing.rs`).
- **Why bare `lf land` stays:** `ci-fix` runs as a batch worker spawned *by* `lf land --wait-and-fix` (or `lf repo release run`). It must commit, sync if needed, clear scratch, push, arm exact-head auto-merge, and update `requested_head_sha` on the active `pr_landings` row via `record_armed_pr` (`start_or_join_pr_landing`) *without* starting a second watcher. Humans arming auto-merge without blocking a terminal get the same factory invariants from bare `lf land`.
- **Choice:** Delete `lf pr arm`, `engine::pr::arm`, `Write::PrArm`, `ServedWrite.prArm`, `pr_arm.json`, and `"arm"` from `navigation::command_merges`. Update `ci-fix.md` and `pr_landing.rs` to use bare `lf land` (explicitly without `--wait-and-fix`), and update bare `land_in`'s status output from `"lf pr reconcile checks delivery"` to `"PR #{} armed for auto-merge; run \`lf land --wait-and-fix\` to watch and repair CI."`.
- **Passed over:** Making `lf land` always wait-and-fix (breaks `ci-fix`'s non-blocking re-arm unless an internal flag/command is re-introduced) or keeping `lf pr arm` as a separate five-layer verb.

### 4. Internal `gh` audit
- **Found & cut outside `engine/pr.rs`:**
  - `rust/loopflow-execution/src/git/mod.rs`: `run_gh`, `gh_stdout`, `pub fn pr_exists`, `pub fn pr_create_draft` — zero callers anywhere in the repository.
  - `rust/loopflow-execution/src/ops/land.rs`: `current_pr_url` ran an extra `gh pr view --json url -q .url` in `finalize_remote` even though `prepare_pr` already holds `pr: Option<PrInfo>` with `pr.url`; `mark_ready` had zero callers outside `ops/land.rs` (remove from `ops/mod.rs` re-export, make private).
  - `rust/loopflow-execution/src/ops/pr.rs`: dead `_markdown_code`, thin 1-line `pr_exists_for_current_branch` (inline `current_pr(&repo_root)?.is_some()` in `ops/land.rs`), thin 1-line `auto_merge_enabled` (inline `observe_merge_request(&repo_root, pr.number)?.is_some()` in `ops/land.rs`); gate `ops::current_pr` re-export behind `#[cfg(any(test, feature = "test-support"))]`.
  - `rust/loopflow-execution/src/engine/pr.rs`: `gh`, `gh_failed`, `exit_of` become unused once `checks`/`reviews`/`request_review` are deleted.
- **Audited and kept (genuinely own factory state or multi-step invariants):**
  - `ops/pr.rs` & `ops/land.rs` & `ops/pr_landing.rs`: publish/submit/land/merge-queue observation/CI-incident repair state machine.
  - `ops/abandon.rs` (`abandon_prepared`, `branch_prs`, `close_pr` as `pub(crate)`): `lf task abandon`.
  - `ops/wt.rs` & `git/worktrees.rs` & `ops/checkout.rs`: stacked base resolution and safe worktree/branch pruning.
  - `ops/release.rs`: release PR, candidate build, GitHub Release, and regression tracking.
  - `ops/ci.rs`: `lf repo ci` incident reporting.
  - `provider_auth/mod.rs`, `machine/credentials.rs`, `lf/commands/install/published.rs`, `observe::github`, `ops/read_retry.rs`.

## Affected surfaces and consumers

- **CLI (`rust/loopflow`):** `lf/mod.rs`, `lf/navigation.rs`, `lf/commands/ops/mod.rs`, `lf/commands/{read,write}.rs`, `lf/commands/mod.rs`, `server/schema.rs`, `server/README.md`.
- **Execution (`rust/loopflow-execution`):** `engine/pr.rs`, `ops/{mod,pr,land,abandon,pr_landing,task,task/lifecycle}.rs`, `git/mod.rs`, `machine/wire.rs`, `tests/fixtures/dto/server/`.
- **Storage (`rust/loopflow-storage`):** `lib.rs`, `sqlite.rs`, `sqlite/revisions.rs`, `migrations/remove_github_people.sql`, `SCHEMA.md`.
- **Swift (`swift/`):** `Loopflow/Services/{ServerProtocol,RegistryQuery}.swift`, `LoopflowTests/ServerProtocolTests.swift`. Desktop (`LoopflowMac`) and iOS (`LoopflowiOS`) call none of the removed operations and require no UI edits.
- **Definitions & docs:** `rust/loopflow-definitions/src/builtins.rs` and `builtins/{ops,task}/skill/{pr-submit,pr-publish,pr-land,repo_operate,ci-fix}.md`, `docs/{ops,agent-api,lf-reference,config,orchestration,work}.md`, `docs/dev/{delivery,reference,reference-runtime,reference-processes,reference-code}.md`, `.lf/qa/{stacked-tasks,task-children,account-routing}.md`, `tests/fixtures/dto/server_schema.json`.

## Absent and error states

- **Removed CLI commands:** Clap exits `2` (unknown subcommand); bare `lf pr` prints subcommand help listing `publish`, `submit`, `land`.
- **Removed server operations:** An older client sending a removed `kind` receives `error { code: "invalid", data: { kind } }` per existing server dispatch. `MIN_REVISION` stays `10` because no revision 10–11 Desktop/iOS/CLI client sends any removed operation or `pr.publish`; `REVISION` bumps `11 → 12`.
- **`lf task complete` with unreachable GitHub:** `PrReadFreshness::Fresh` records `Observation::Degraded` and refuses completion with GitHub's degraded reason, preserving fail-closed merge verification.
- **`github_people` table during staging window:** Remains in `sqlite_master` and `revisions::UNWATCHED` (never dropped until its contract migration after `STAGING_DAYS`), while `leaving_guard` rejects any SQL naming it in storage tests and `docs/dev/reference.md` retains it as a leaving entry (with no dead code links) so `check_architecture.py` and `schema_page.py` stay green.

## Operational boundary

- Removing `current_pr_url` in `ops/land.rs` removes one redundant `gh pr view` subprocess per `lf pr submit` and `lf land`.
- Switching `lf task complete` to `PrReadFreshness::Fresh` when `pr.phase() != PrPhase::Merged` adds at most one REST `gh api repos/{owner}/{name}/pulls/{number}` call on an explicit human/agent completion mutation; already-merged PRs skip the network call entirely (`pr.phase() == PrPhase::Merged`).

## Security and privacy

No changes to credentials, secrets, auth, telemetry, remote forwarding, or deployment. `lf security-review` is not required.

## Exclusions

- `lf repo ci`, `lf repo release`, `lf task abandon`, `lf wt`, `lf sync`, `lf commit`, and `lf machine login github` stay untouched.
- `rust/loopflow-execution/src/ops/trace.rs` (`MockResponses::gh_pr_exists`) is an unrelated tracing module; left out of scope.
- Dropping the `github_people` SQLite table is deferred to its post-staging contract migration per `check_migrations.py` (`STAGING_DAYS`); this Task only marks it `-- leaving: github_people LOO-1225` and deletes all Rust reads/writes.

## What goes

- **Files deleted:**
  - `rust/loopflow/src/lf/commands/ops/review.rs`
  - `rust/loopflow/src/lf/commands/people.rs`
  - `rust/loopflow-execution/src/ops/people.rs`
  - `rust/loopflow-execution/src/ops/present.rs`
  - `rust/loopflow-storage/src/people.rs`
  - `rust/loopflow-storage/src/sqlite/github_people.rs`
  - `rust/loopflow/tests/pr_review_tests.rs`
  - `rust/loopflow/tests/wt_ci_logs_tests.rs`
  - `tests/fixtures/dto/repo_people.json`
  - `rust/loopflow-execution/tests/fixtures/dto/server/{pr_request_review,pr_review_requested,pr_reviews,pr_reviews_report,pr_checks,pr_checks_report,pr_abandon,pr_abandoned,pr_reconcile,pr_delivery_check,pr_open,pr_arm}.json`
- **Symbols deleted:**
  - `PrCommand::{Reconcile, Checks, RequestReview, Reviews, Open, Arm, Abandon}`, `RepoCommand::People`, `pr_changes_work`
  - `Read::{RepoPeople, PrChecks, PrReviews}`, `Write::{PrOpen, PrArm, PrAbandon, PrReconcile, PrRequestReview}`
  - `ServedRead::{prChecks, prReviews}`, `ServedWrite::{prOpen, prArm, prAbandon, prReconcile, prRequestReview}`
  - `engine::pr::{Abandoned, ChecksState, Checks, ReviewRequested, Reviews, ReviewRequest, Review, ReviewAuthor, ReviewCommit, open, arm, abandon, reconcile, checks, reviews, request_review, gh, gh_failed, exit_of}`
  - `ops/mod.rs` (CLI): `pr_status`, `pr_checks`, `RunRef`, `parse_run_ref`, `is_numeric`, `print_failed_check_logs`, `print_single_check_logs` (+ `parse_run_ref` unit tests)
  - `ops::abandon::{AbandonOptions, abandon_branch}`
  - `ops::pr::{_markdown_code, pr_exists_for_current_branch, auto_merge_enabled}`
  - `ops::land::current_pr_url` (and `ops::mark_ready` public re-export)
  - `ops::pr_landing::{DeliveryCheck, reconcile_repository, reconcile_repository_async, repository_tasks, cleanup_landed_pr, checkout_execution_blockers}`
  - `ops::task::reconcile_delivered_task`
  - `git::{run_gh, gh_stdout, pr_exists, pr_create_draft}`
- **Behavior & data that must survive:**
  - `lf pr publish [--draft]`, `lf pr submit`, `lf pr land [--wait-and-fix]`, `lf task abandon`, `lf task complete`, `lf repo ci`, `lf repo release`, stacked PR retargeting, and exact-head CI repair.
  - Task PR observation & REST caching tests in `task_github_cache_tests.rs` and `work/pr_tests.rs` (retargeted from `reconcile_repository` to `reconcile_checkout_pr`).
  - `notice_retained_task` coverage in `task_planning_tests.rs` (retargeted from `abandon_branch` to `wt::delete_worktree`).

## Passes

### Pass 1 — Storage leaving mark, `ops`/`engine`/`git` cuts, and fresh completion observation
Proves the riskiest invariants first: storage migration/leaving-guard compliance and merge settlement without `lf pr reconcile`.
- Create `rust/loopflow-storage/src/migrations/remove_github_people.sql` via `uv run python scripts/new_migration.py remove_github_people` with `-- leaving: github_people LOO-1225`; delete `people.rs` and `sqlite/github_people.rs`; update `revisions.rs` comment.
- Delete `ops/people.rs`, `ops/present.rs`, `ops::abandon::{abandon_branch, AbandonOptions}`, `ops::pr_landing::{reconcile_repository, reconcile_repository_async, repository_tasks, cleanup_landed_pr, checkout_execution_blockers, DeliveryCheck}`, `ops::task::reconcile_delivered_task`, `git::{run_gh, gh_stdout, pr_exists, pr_create_draft}`, and thin helpers in `ops/pr.rs` & `ops/land.rs`.
- Trim `engine/pr.rs` to `publish(draft: bool)`, `submit`, `land`/`carry_land`, `Published`, `Prepared`, `Landed`, `LandInput`.
- Switch `lf task complete` (`ops/task.rs`) to `PrReadFreshness::Fresh` when `pr.phase() != PrPhase::Merged`; update `lifecycle.rs` and `pr_landing.rs` diagnostic strings.
- **Verify:** `uv run python scripts/check_migrations.py`, `cargo test -p loopflow-storage --lib`, `cargo test -p loopflow-execution --lib ops::pr:: engine::pr:: ops::pr_landing:: ops::task::`.

### Pass 2 — CLI, server protocol (rev 12), fixtures, Swift mirror, and integration tests
- Update `lf/mod.rs`, `lf/navigation.rs`, `lf/commands/ops/mod.rs` (delete `review.rs`, `pr_status`, `pr_checks` + log parser), `lf/commands/people.rs` (delete), `lf/commands/{read,write}.rs`, `server/schema.rs`, and `machine/wire.rs` (`REVISION = 12`).
- Delete obsolete server/DTO fixtures; update `pr_publish.json` (`draft: false`), `hello.json`, `welcome.json`, `status.json`; regenerate `tests/fixtures/dto/server_schema.json`.
- Update `swift/Loopflow/Services/{ServerProtocol,RegistryQuery}.swift` and `swift/LoopflowTests/ServerProtocolTests.swift`.
- Delete `pr_review_tests.rs` and `wt_ci_logs_tests.rs`; update `served_reads.rs`, `dto_fixtures.rs`, `cli_discovery.rs`, `land_tests.rs`, `task_github_cache_tests.rs`, `work/pr_tests.rs`, `work/local_planning.rs`.
- **Verify:** focused `cargo test -p loopflow` suites (unit + `served_reads`, `server::`, `dto_fixtures`, `cli_discovery`, `land_tests`, `task_github_cache_tests`, `work::pr_tests`, `work::local_planning`) and `swift test --package-path swift --filter ServerProtocolTests`.

### Pass 3 — Builtin skills, docs, QA runbooks, and repo checks
- Update builtin skills (`pr-submit.md`, `pr-publish.md`, `pr-land.md`, `repo_operate.md`, `ci-fix.md`) to use `gh` directly for PR status, checks, logs, reviews, review requests, and non-Task PR closure, and `lf land` (without `--wait-and-fix`) in `ci-fix.md`. Add retired commands to `builtins.rs::builtin_skills_do_not_name_retired_child_controls`.
- Update `docs/{ops,agent-api,lf-reference,config,orchestration,work}.md`, `docs/dev/{delivery,reference,reference-runtime,reference-processes,reference-code}.md`, `rust/loopflow/src/server/README.md`, and `.lf/qa/{stacked-tasks,task-children,account-routing}.md`.
- Regenerate `rust/loopflow-storage/SCHEMA.md` via `uv run python scripts/schema_page.py`.
- **Verify:** `uv run python scripts/schema_page.py --check`, `uv run python scripts/check_architecture.py`, `uv run python scripts/check_migrations.py`, `cargo test -p loopflow-definitions --lib`, and `cargo fmt --check`.

## Done when

- `lf pr --help` shows only `publish`, `submit`, and `land`; `lf pr publish --draft` creates a draft PR without opening a browser; `lf land` arms exact-head auto-merge; `lf task complete <ID>` settles an out-of-band merged PR live with no `lf pr reconcile` step.
- All 8 removed operations (`pr.request_review`, `pr.reviews`, `pr.checks`, `pr.abandon`, `pr.reconcile`, `pr.open`, `pr.arm`, `repo.people`), `lf/commands/ops/review.rs`, `lf/commands/people.rs`, `ops/people.rs`, `ops/present.rs`, `storage/{people,sqlite/github_people}.rs`, and orphaned `git::{run_gh,gh_stdout,pr_exists,pr_create_draft}` are gone across Rust, Swift, fixtures, skills, and docs.
- `check_migrations.py`, `schema_page.py --check`, `check_architecture.py`, Rust tests, and `ServerProtocolTests` pass cleanly.
