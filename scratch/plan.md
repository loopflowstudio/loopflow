# Plan: Exclude branch-added `scratch/` via `.git/info/exclude` and carry `scratch/` across Machines (LOO-1229)

## User-visible outcome

Branch-added files under `scratch/` (`scratch/plan.md`, `scratch/ship-review.html`, `scratch/qa.html`, `scratch/tour.yaml`, working notes, screenshots) stop entering feature-branch commits and PR diffs — even under raw `git add -A && git commit` — while files already tracked under `scratch/` on `main` (such as `scratch/.gitkeep` or pre-existing tracked docs) keep behaving as ordinary tracked files, and nested `foo/scratch/` directories are unaffected.

`scratch/` still follows a branch across Machines (`lf task move --machine`, `lf session send` / `lf session receive`, `lf task run --rent` / `--pool`, `lf --machine M task run`, and fresh checkouts after a rental ends) via a side Git ref `refs/lf/scratch/<branch>` on `origin` that never enters PR diffs, branch listings, or `main`.

In-flight branches created before this change ships — which already have committed `scratch/` additions in their Git history — still strip those additions via `lf scratch clear`, `lf pr submit`, and `lf land` so nothing leaks onto `main` as they drain.

## Demo

```bash
# 1. Entry point installs /scratch/ in <git-common-dir>/info/exclude without touching .gitignore
lf task checkout LOO-1229
grep -qx '/scratch/' "$(git rev-parse --path-format=absolute --git-common-dir)/info/exclude"

# 2. Branch-added scratch/ is ignored by raw Git, while tracked scratch/ and nested foo/scratch/ stay tracked
printf '# Plan\n' > scratch/plan.md
printf 'nested\n' > sub/scratch/keep.md
git status --porcelain                      # shows sub/scratch/keep.md; does NOT show scratch/plan.md
git add -A && git commit -m "work"          # commits sub/scratch/keep.md only; scratch/plan.md absent from HEAD
lf task files LOO-1229 scratch              # still lists scratch/plan.md (and scratch/.gitkeep)
lf task grep LOO-1229 '# Plan'              # still hits scratch/plan.md

# 3. Cross-machine move carries scratch/ without polluting the branch or PR tree
lf task move LOO-1229 --machine mini        # pushes refs/lf/scratch/<branch>; mini materializes scratch/plan.md
git ls-tree -r --name-only origin/<branch> scratch  # only pre-existing tracked files (e.g. scratch/.gitkeep)
```

## Acceptance check

Headless end-to-end check across two Machines sharing a bare `origin` remote (as in `rust/loopflow/tests/machine_commands.rs` plus `scratch_tests.rs`):

1. Machine A checks out a Task whose `main` tracks `scratch/.gitkeep` and `scratch/existing.md`. Verify `<git-common-dir>/info/exclude` contains `/scratch/` and `.gitignore` is untouched.
2. On Machine A, create `scratch/plan.md`, `scratch/nested/new [notes].md`, binary `scratch/shot.png`, edit `scratch/existing.md`, and add `src/work.txt` and `sub/scratch/keep.md`. Run `lf commit -m "work" --push`. Verify `HEAD` and `origin/<branch>` contain `src/work.txt`, `sub/scratch/keep.md`, and the edit to `scratch/existing.md`, and contain **none** of the three new `scratch/` files; verify `refs/lf/scratch/<branch>` on `origin` holds the three new `scratch/` files.
3. Verify `lf task files <ID>` (root and `scratch`, default `show_ignored = false`), `lf task find <ID>`, `lf task grep <ID>`, and `TaskFilesWatch` all see `scratch/plan.md`; verify `lf sync` / `with_preserved_edits` and `lf wt prune` preserve it.
4. Run `lf task move <ID> --machine mini` (and equivalently `lf task run --rent` / `TaskSource` arrival). Verify Machine B's worktree has exact bytes for all three ignored `scratch/` files, clean `git status --porcelain`, and `/scratch/` in its `<git-common-dir>/info/exclude`.
5. On Machine B, edit `scratch/plan.md`, add `scratch/ship-review.html`, delete `scratch/nested/new [notes].md`, run a scratch-only step (no code changes), and move back (`lf task move <ID> --machine laptop`). Verify Machine A's existing worktree now has the updated `scratch/plan.md`, `scratch/ship-review.html`, and no stale `scratch/nested/new [notes].md`, while `scratch/existing.md` and `scratch/.gitkeep` remain tracked and intact.
6. On a pre-rollout in-flight branch that already has a committed `scratch/legacy.md` while `/scratch/` is in `info/exclude`, run `lf scratch clear` and `lf land --local`: both succeed, remove `scratch/legacy.md` from `HEAD` and disk, and keep tracked edits to `scratch/existing.md`.

## Source of truth

- **Local exclusion rule**: `<git-common-dir>/info/exclude` (resolved via `git::worktrees::git_common_dir`), containing the anchored line `/scratch/`. One file covers the main repository and all linked worktrees without touching `.gitignore`.
- **Cross-machine branch-local `scratch/`**: Git ref `refs/lf/scratch/<branch>` on `origin`, mirrored locally at `refs/lf/scratch/<branch>` to detect unchanged trees without network I/O. Each ref points to an orphan commit whose tree contains **only** regular files under `scratch/` that are **not** tracked in the checkout's Git index (`git ls-files -z -- scratch`). Tracked `scratch/` files remain owned by `refs/heads/<branch>`.

## Design choices (made for review)

### 1. Side Git ref `refs/lf/scratch/<branch>` keyed by branch, not Task ID or inline `Move` payload

**Choice**: Carry branch-local `scratch/` through `refs/lf/scratch/<branch>` on `origin`, without embedding `scratch/` bytes in `moves::Move` or `LF_TASK_SOURCE`.

**Why this mechanism**:
- **Tracker-peer Task ID divergence**: Peers connected to Linear retain independent local `TaskId`s for the same issue (`rust/loopflow/src/lf/commands/work_route.rs:66`, `rust/loopflow-execution/src/machine/task.rs:36`), whereas every Machine shares the exact `branch` name.
- **Covers every cross-machine path with one mechanism**: Works identically for `lf task move`, `lf session send`/`receive` (including standalone branch Sessions with no Task), `lf task run --rent` / `--pool` (which uses `TaskSource` via `LF_TASK_SOURCE`, not `Move`), `lf --machine M task run`, and recovery after a rented sandbox ends or is spot-preempted (when the sandbox is already gone and SSH cannot pull from it).
- **Avoids env-var and SQLite limits**: `LF_TASK_SOURCE` passes through an environment variable (`rust/loopflow-execution/src/machine/task.rs:145`, capped at 128 KB per var on Linux `MAX_ARG_STRLEN`), and `Move` is stored verbatim as JSON in SQLite `task_moves.payload` (`rust/loopflow-execution/src/ops/human_session/moves.rs:304`). Putting HTML review pages and screenshots there would hit `E2BIG` on rentals and bloat the shared SQLite store.
- **Zero wire/DTO churn**: `Move` and `TaskSource` keep their exact wire shapes (`tests/fixtures/dto/move.json` unchanged, zero released-vs-branch skew).
- **Proven on GitHub**: Loopflow already pushes custom `refs/loopflow/plan/<machine>` to `origin` (`rust/loopflow-execution/src/ops/plan_git.rs`). GitHub never shows `refs/lf/*` in PR diffs, branch lists, or `on: push` Actions triggers.

**Passed over**:
- *Keying by `<task_id>` (`refs/lf/scratch/<task_id>`)*: breaks for standalone Sessions without a Task, diverges across Linear peers with distinct local `TaskId`s, and would require opening SQLite inside `ops/commit.rs` on every commit/push.
- *Inline `Vec<MovedFile>` in `Move` / `TaskSource`*: fails on Linux `MAX_ARG_STRLEN` for `TaskSource`, bloats SQLite `task_moves`, and loses `scratch/` when a rental ends or is preempted.

### 2. Upgrade `git::exclude` to common-dir fast-path + shared lock + atomic write

**Finding**: `rust/loopflow-execution/src/git/mod.rs:1543` (`git::exclude`) currently shells out to `git rev-parse --git-path info/exclude` and performs an unlocked, non-atomic `std::fs::write`, while `rust/loopflow-execution/src/config/files.rs:324` (`protect_private_file`) resolves `--git-common-dir`, locks via `config::files::lock(&exclude)`, and atomically writes. Under Loopflow's concurrency load (hundreds of concurrent agents across linked worktrees), unlocked writes to shared `<git-common-dir>/info/exclude` can race and clobber entries.

**Choice**: Upgrade `git::exclude` to:
1. Resolve `<git-common-dir>/info/exclude` via `worktrees::git_common_dir(repo)` (which reads `.git`/commondir on disk first via `read_layout`, avoiding a `git` subprocess in the common case).
2. Unlocked fast-path: if `info/exclude` already has a trimmed line matching `entry`, return `Ok(())` immediately (zero lock contention, zero subprocess).
3. Slow-path: acquire `config::files::lock(&exclude)` (serializing with `protect_private_file` on the exact same lock), re-read, append `entry\n` if still absent, and write atomically via `NamedTempFile::new_in(parent)` + `persist`.
4. Add `pub const SCRATCH_EXCLUDE_ENTRY: &str = "/scratch/";` and `pub fn ensure_scratch_excluded(repo: &Path) -> Result<(), std::io::Error>`.

### 3. Preserve `scratch/` visibility in `lf task files` and tracked-path staging in `commit_selected_with`

Two concrete bugs surfaced by probing Git with `/scratch/` in `.git/info/exclude`:

1. **`lf task files` hides ignored `scratch/` entries** (`rust/loopflow-execution/src/ops/task/directory.rs:117-122`):
   - Probe confirmed `git check-ignore` reports `scratch/plan.md` (and `scratch` itself in repos without `scratch/.gitkeep`) as ignored once `/scratch/` is in `info/exclude`.
   - `directory_snapshot` runs `git::ignored_paths` when `show_ignored == false` (the default in Desktop Files) and drops ignored entries, which would hide every branch-added `scratch/` file.
   - `lf task find` (`ops/task/find.rs:55`), `lf task grep` (`ops/task/grep.rs:44`), `lf task changes` (`ops/task/snapshot.rs:312`), `TaskFilesWatch` (`ops/task/workspace.rs:198`), and prompt context gathering (`prompt/mod.rs:441`) already walk `scratch/` directly on disk and see ignored files.
   - **Fix**: Exempt `entry.path == "scratch" || entry.path.starts_with("scratch/")` from the `!show_ignored` filter in `directory_snapshot` so `lf task files` matches all sibling readers.

2. **`commit_selected_with` fails on tracked `scratch/` modifications and `lf scratch clear` deletions** (`rust/loopflow-execution/src/ops/commit.rs:77`):
   - Probe confirmed that with `/scratch/` in `info/exclude`, `git add -A -- :(literal)scratch/foo.md` on the temporary index (`read-tree HEAD`) exits with code 1 (`"The following paths are ignored by one of your .gitignore files: scratch"`) even when `scratch/foo.md` is already tracked in `HEAD` (both when modified and when deleted by `lf scratch clear` / `clear_for_delivery`).
   - Meanwhile, `git add -u -- :(literal)scratch/foo.md` exits 0 and cleanly stages both modifications and deletions of tracked paths.
   - **Fix**: Inside `commit_selected_with`, partition `paths` against the temp index (`git ls-files -z -- <selected>`) into tracked paths (staged with `git add -u --`) and untracked paths (staged with `git add -A --`). Result: `lf scratch clear`, `clear_for_delivery`, and `lf commit -p scratch/<tracked-on-main>` all succeed, while `lf commit -p scratch/<untracked>` cleanly refuses ignored files.

### 4. Step-completion scratch push for scratch-only steps (`kickoff`, `qa`, `ship-review`)

**Finding**: `rust/loopflow/src/lf/commands/graph.rs:1300` and `rust/loopflow/src/bin/lf.rs:456` only invoke `lf commit --step` when `step_commit_pending(cwd)` is true (`!is_clean || unpushed`). Once `/scratch/` is excluded, steps that only write to `scratch/` (`kickoff`, `design`, `qa`, `ship-review`) leave `is_clean == true`, so `step_commit_pending` returns `false` and a rented worker would never push `scratch/plan.md` or `scratch/ship-review.html` before stopping or being preempted.

**Choice**: After every skill step (in `graph.rs::commit_step`, `bin/lf.rs`, and `ops::commit::commit_step`), run a fast in-process `ops::scratch::push_if_changed(repo)` on non-default branches (best-effort; skips network completely when the computed tree OID matches local `refs/lf/scratch/<branch>`). No child process, no empty Git commit, and no `commit-message` agent runs for scratch-only steps.

## Affected surfaces and consumers

### Eager `ensure_scratch_excluded` call sites
- **Worktree creation / placement**:
  - `rust/loopflow-execution/src/git/mod.rs` (`worktree_add_inheriting` — covers `worktree_add`, `create_named_worktree`, `create_from_placement_plan`, `lf wt create`, `moves::check_out`, `release`)
  - `rust/loopflow-execution/src/git/worktrees.rs` (`create_from_placement_plan` for `UseExistingWorktree`, `ensure_agent_worktree`, `take_ready_checkout`)
  - `rust/loopflow-execution/src/ops/task.rs` (`finish_task_checkout` / `restore_task_checkout` — covers `lf task checkout`, `lf task run`, `check_out_moved_task`, and pre-existing Task worktrees)
- **Session start**:
  - `rust/loopflow-execution/src/harness/native_session.rs` (`launch_session` and `resume_session_with_env` — covers all 5 harnesses, interactive chats, work sessions, headless runs, and the `lf init` skill)
- **Commits**:
  - `rust/loopflow-execution/src/ops/commit.rs` (`commit_workflow`, `commit_step` — before `stage_all`)
  - `rust/loopflow-execution/src/ops/human_session/moves.rs` (`checkpoint` — before `stage_all`)
- **Repo registration / init**:
  - `rust/loopflow-execution/src/repository/location.rs` (`reconcile` — covers `lf config repo`, `lf repo`, and freshly cloned rental sandboxes in `lf/commands/rental.rs:946`)

### Cross-machine `scratch/` transport hooks (`refs/lf/scratch/<branch>`)
- **Push**:
  - `rust/loopflow-execution/src/ops/human_session/moves.rs` (`checkpoint` — strict on non-default branches so moves never silently lose `scratch/`)
  - `rust/loopflow-execution/src/ops/task/remote.rs` (`TaskSource::resolve` — strict when local worktree has `scratch/` so `--rent` / `--pool` / `--machine` carry local notes and `--design` handoffs)
  - `rust/loopflow-execution/src/ops/commit.rs` (`push_with_upstream_if_needed`, `commit_step` — best-effort on non-default branches)
  - `rust/loopflow/src/lf/commands/graph.rs` (`commit_step`) & `rust/loopflow/src/bin/lf.rs:456` — best-effort `ops::scratch::push_if_changed` after every step, even when `step_commit_pending` is false
- **Pull / materialize**:
  - `rust/loopflow-execution/src/ops/task.rs` (`prepare_task_with` when `source.is_some()` — `prune_stale: true`; and on fresh `CheckoutExisting` or `restore_task_checkout` from `origin/<branch>` — `prune_stale: false`)
  - `rust/loopflow-execution/src/ops/human_session/moves.rs` (`check_out` for standalone branch Sessions — `prune_stale: true` on non-default branches)
- **Cleanup**:
  - `rust/loopflow-execution/src/ops/wt.rs` (delete remote/local `refs/lf/scratch/<branch>` best-effort when deleting a remote branch)
  - `rust/loopflow-execution/src/ops/branch_prune.rs` (best-effort local/remote scratch ref cleanup when pruning merged branches)

### Readers and operations verified to keep working
- `lf task files` (`ops/task/directory.rs`) — fixed to keep `scratch` and `scratch/*` visible when `show_ignored == false`.
- `lf task find` (`ops/task/find.rs`), `lf task grep` (`ops/task/grep.rs`), `lf task changes` (`ops/task/snapshot.rs`), `lf task file` / `save`, `TaskFilesWatch` (`ops/task/workspace.rs`), `lf page build`/`open` (`lf/commands/page.rs`), prompt/context gathering (`prompt/mod.rs`, `context_block.rs`).
- `lf sync` / `with_preserved_edits` (`ops/checkout.rs`, `ops/sync.rs`) — Git's `stash push --include-untracked`, `merge`, and `reset --keep` leave ignored `scratch/` untouched on disk.
- `lf wt prune` (`git/worktrees.rs:1532`) — `source_changes` ignores `scratch/` as before.
- `lf scratch clear`, `lf pr submit`, `lf land` (`ops/scratch.rs`, `ops/land.rs`, `ops/sync.rs`) — keep clearing already-tracked branch-added `scratch/` on in-flight branches.
- Wire types / Swift / Desktop: **no DTO schema changes** (`Move`, `TaskSource`, `TaskDirectory`, `TaskFileInventory`, `TaskFilesRevision` keep their exact fields).
- Docs and builtin skills: `docs/ops.md`, `docs/glossary.md`, `AGENTS.md`, and `rust/loopflow-definitions/src/builtins/ops/skill/{pr-land,pr-submit,pr-publish}.md`.

## Absent and error states

- **Outside a Git repository**: `ensure_scratch_excluded` and `push_if_changed` return `Ok(())` without side effects.
- **No `origin` remote**: `push_if_changed` / `pull_scratch_ref` treat absent `origin` as a no-op; `moves::checkpoint` and `TaskSource::resolve` already require `origin`.
- **Default branch (`main`)**: Never pushes or pulls `refs/lf/scratch/<default_branch>` (shared across users and sessions).
- **No branch-local `scratch/` files**:
  - If `refs/lf/scratch/<branch>` was never published locally, `push_scratch_ref` performs zero Git writes and zero network calls.
  - If `refs/lf/scratch/<branch>` was previously published and all branch-local `scratch/` files are later deleted, `push_scratch_ref` pushes an empty-tree commit to `refs/lf/scratch/<branch>` so a receiving Machine with an older checkout knows to prune stale ignored `scratch/` files (distinguishing "emptied" from "absent / pre-rollout sender").
- **Absent remote ref (`ls-remote` empty)**: `pull_scratch_ref` returns `Ok(false)` and leaves any existing local `scratch/` untouched (safe for pre-rollout senders and branches with no scratch).
- **Network / remote ref-push failure**:
  - In ordinary `lf commit --push`, `commit_step`, and post-step sync: log warning (`tracing::warn!`) and never block code commits/pushes.
  - In `moves::checkpoint` and `TaskSource::resolve`: return an actionable error (handing the Task back cleanly, matching `push_with_upstream` semantics) so a move never silently drops `scratch/`.
- **Tracked vs ignored collision**: If a branch's `main` or parent adds a tracked file at a path previously ignored in `scratch/`, `pull_scratch_ref` skips any path present in `git ls-files -z -- scratch` and never overwrites tracked files.

## Operational boundary

- **Hot-path latency**: Once `/scratch/` is in `<git-common-dir>/info/exclude`, `ensure_scratch_excluded` does one file read and zero `git` subprocesses (< 1 ms, zero lock contention across hundreds of concurrent agents).
- **No-op scratch push**: When `scratch/` has no branch-local files or its computed tree OID matches local `refs/lf/scratch/<branch>`, `push_scratch_ref` performs zero network I/O (~3 ms local tree hash).
- **No-op scratch pull**: `git ls-remote --refs origin refs/lf/scratch/<branch>` returns the remote OID; if it already equals local `refs/lf/scratch/<branch>` and the worktree already matches, skip `git fetch`.
- **Bounded traversal**: Reuse the 2,000-entry walk limit and no-symlink traversal used by `ops/task/snapshot.rs:scratch_paths`; chunk `git hash-object` arguments (<= 200 paths per call) to stay well below `ARG_MAX`.
- **Orphan commits**: Each push writes an orphan commit (no parent) and force-updates `+commit:refs/lf/scratch/<branch>`, keeping object growth bounded to the latest snapshot rather than unbounded scratch history.
- **No git identity required**: `git commit-tree` sets deterministic `GIT_AUTHOR_*` / `GIT_COMMITTER_*` env vars so fresh containers/sandboxes without global `user.name`/`user.email` never fail.

## Security and privacy

- **Outbound exposure**: Strictly narrower than today — `scratch/` already pushed to `origin` on `refs/heads/<branch>` in PR trees; moving it to `refs/lf/scratch/<branch>` keeps it out of PR diffs, review notifications, and accidental `main` merges.
- **Untrusted ref materialization**: On `pull_scratch_ref`, defend against tampered remote refs by:
  1. Accepting only regular blob entries (`100644` / `100755`); skipping symlinks (`120000`), submodules (`160000`), and any other mode.
  2. Validating every path starts with `scratch/`, consists solely of `Component::Normal` segments, and contains no `.git` component.
  3. Skipping any path currently tracked in the checkout's index (`git ls-files -z -- scratch`).
  4. Checking `symlink_metadata` on `scratch/` and every intermediate/target path before atomic write (never writing through a symlink).
- **No auth/credential/telemetry/release surface touched**: Uses only local `<git-common-dir>/info/exclude` and the repository's existing `origin` Git transport. `lf security-review` is **not required** before delivery.

## Exclusions

- Removing `lf scratch clear` or `clear_for_delivery` (must remain for in-flight branches until they drain; removal belongs to a later follow-up Task once this release has rolled out).
- Carrying `scratch/` for standalone Sessions on the default branch (`main`), where one checkout is shared across Sessions and users.
- Retroactively rewriting or untracking `scratch/` commits on already-created branches.
- Changing `.gitignore` in any repository.

## What goes

- **Replaced behavior**:
  - Unlocked, non-atomic `git::exclude` implementation (`rust/loopflow-execution/src/git/mod.rs:1543`) — replaced in place with common-dir fast-path + shared `config::files::lock` + atomic write.
  - Blanket `git add -A` for all selected paths in `commit_selected_with` (`rust/loopflow-execution/src/ops/commit.rs:77`) — replaced with tracked (`git add -u`) vs untracked (`git add -A`) partitioning.
- **Tests updated for the new default**:
  - `rust/loopflow/tests/commit_tests.rs`: `selected_commit_saves_untracked_scratch_without_unrelated_staged_work` and `persistent_workspace_checkpoints_added_scratch_until_explicit_cleanup` (written for the pre-LOO-1229 rule where `scratch/` was committed) — updated to test `commit_selected` on ordinary untracked docs + tracked `scratch/` edits, and to verify `ensure_agent_worktree` / `lf commit` exclude untracked `scratch/`.
  - `rust/loopflow/tests/land_tests.rs`: `noop_delivery_clears_committed_scratch_and_pushes_once` (line 2966) and stacked scratch conflict setup (line 2819) — stage their simulated pre-rollout committed `scratch/` files with `git add -f` so they continue exercising in-flight branch clearing.
- **Must survive**:
  - All existing `lf scratch clear`, `clear_for_delivery`, and `continue_delivery_scratch_conflicts` behavior for in-flight branches (`rust/loopflow/tests/scratch_tests.rs`, `rust/loopflow/tests/land_tests.rs`).
  - Pre-existing tracked `scratch/` files on `main` (e.g. `scratch/.gitkeep`, tracked docs) and edits/renames to them.
  - Existing `with_preserved_edits` recovery behavior (`rust/loopflow/tests/sync_tests.rs`).

## Passes

### Pass 1 — Eager `info/exclude`, Task file visibility, and in-flight clearing safety
- Upgrade `git::exclude` (common-dir fast-path, `config::files::lock`, atomic write) and add `git::ensure_scratch_excluded(repo)` for `/scratch/`.
- Wire `ensure_scratch_excluded` into worktree creation/placement, session start, commit, and repo registration entry points.
- Fix `ops/task/directory.rs` so `lf task files` keeps `scratch` and `scratch/*` visible when `show_ignored == false`.
- Fix `ops/commit.rs::commit_selected_with` to stage tracked paths via `git add -u` and untracked paths via `git add -A`.
- Add focused unit/integration tests covering: main repo + linked worktree `info/exclude` idempotency, raw `git add -A && git commit` ignoring new `scratch/` while tracking `main`'s `scratch/` and nested `foo/scratch/`, `lf task files`/`find`/`grep`/`TaskFilesWatch`, `lf sync` / `with_preserved_edits`, `lf wt prune`, and `lf scratch clear` / `lf land` on in-flight branches with `/scratch/` excluded.
- **Proves**: Core exclusion works safely across every local workflow and in-flight branch delivery without hiding `scratch/` from readers.

### Pass 2 — Cross-machine `scratch/` transport via `refs/lf/scratch/<branch>`
- Implement `git::scratch::{push_ref, pull_ref, delete_ref}` and `ops::scratch::{push_if_changed, push_required, pull, delete}` using isolated temp index + `hash-object -w --no-filters` + `update-index -z --index-info` + `write-tree` + orphan `commit-tree`, local ref tree-OID diffing, empty-tree propagation on full deletion, and path/symlink/tracked-file validation on materialization.
- Hook push into `moves::checkpoint`, `TaskSource::resolve`, `ops::commit::{push_with_upstream_if_needed, commit_step}`, and post-step hooks (`graph.rs::commit_step`, `bin/lf.rs`).
- Hook pull into `prepare_task_with` (`source.is_some()`, fresh `CheckoutExisting`, `restore_task_checkout` from `origin/<branch>`) and `moves::check_out`.
- Hook best-effort cleanup into `ops/wt.rs` and `ops/branch_prune.rs` when deleting branches.
- Add unit tests for `push_ref`/`pull_ref`/`delete_ref` (including spaces/brackets `[notes]`, binary PNGs, nested dirs, deletions, tracked-file preservation, path-traversal/symlink rejection, no-op caching) and cross-machine integration tests in `machine_commands.rs` (Task move A → B → edit/delete → A, standalone Session move, `TaskSource` / remote run handoff, and fresh checkout after rental return).
- **Proves**: `scratch/` follows Tasks, Sessions, and rented workers across Machines without ever entering `refs/heads/<branch>` or PR diffs.

### Pass 3 — Rollout docs, skills, and final verification
- Update `docs/ops.md`, `docs/glossary.md`, `AGENTS.md`, and `rust/loopflow-definitions/src/builtins/ops/skill/{pr-land,pr-submit,pr-publish}.md` to describe `/scratch/` exclusion, `refs/lf/scratch/<branch>` transport, and in-flight branch clearing.
- Run focused suites covering `git::`, `ops::scratch`, `ops::task::`, `scratch_tests`, `commit_tests`, `sync_tests`, `land_tests`, `worktree_tests`, and the new `machine_commands` cross-machine scratch tests, plus `cargo fmt`.

## Done when

- Any worktree creation/placement (`lf wt create`, `lf task checkout`, `lf task run`), session start (`lf`, `lf init`, `lf resume`), commit (`lf commit`), or repo registration (`lf config repo`) idempotently ensures `/scratch/` is in `<git-common-dir>/info/exclude` without modifying `.gitignore`.
- Newly created files under `scratch/` are ignored by Git (including raw `git add -A && git commit`) across the main repo and all linked worktrees, while files already tracked under `scratch/` on `main` and nested `foo/scratch/` directories remain tracked normally.
- `lf task files`, `lf task find`, `lf task grep`, `lf task changes`, `TaskFilesWatch`, `lf page open`, `lf sync` / `with_preserved_edits`, and `lf wt prune` all see and preserve ignored `scratch/` files on disk.
- `lf task move --machine`, `lf session send`/`receive`, `lf task run --rent`/`--pool`, `lf --machine M task run`, and post-step/post-rental checkouts carry branch-local `scratch/` (markdown, HTML, nested files, binary assets, and deletions) across Machines via `refs/lf/scratch/<branch>` without adding any `scratch/` file to `refs/heads/<branch>` or PR diffs.
- In-flight branches that already have committed `scratch/` additions still clear them cleanly through `lf scratch clear`, `lf pr submit`, and `lf land` even after `/scratch/` is in `info/exclude`.
