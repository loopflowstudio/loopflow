# 5-Whys: Retained Task Checkouts Without `.git`

**Status:** Open (investigation complete; fix planned in `.lf/scratch/plan.md`, not yet implemented).

## What failed and who it affected

Four unretired `task_retirements` rows in `~/.lf/loopflow.db` on this Machine have failed hourly cleanup sweeps 537–556 times each with `phase='waiting'`, `cause='other'`, and:

```text
git rev-parse --absolute-git-dir: fatal: not a git repository (or any of the parent directories): .git
```

| Task | Directory | Completed | APFS dir `btime` | Contents on disk | Failures |
|---|---|---|---|---|---|
| `task_fdba33…` | `/Users/jack/src/etude.fdba33-hosted-view-a` | 2026-12-05 22:03 PST | 2026-12-05 22:50:30 PST | `.lf/prompts/20261205-225030-RvtJ7S-steer.md`, `…-225053-SHtfe2-steer.md` | 556 |
| `task_4f11a5…` (MTG-125) | `/Users/jack/src/etude.measure-whether-mirror-match-training` | 2026-10-17 UTC | 2026-10-22 12:49:27 PDT | `.runs/etu125-overnight/…`, `.runs/etu125-10k/…` | 539 |
| `task_84c064…` (MTG-181) | `/Users/jack/src/manabot.mtg-181-trial-two-seat` | 2026-10-25 UTC | 2026-10-25 → `btime` 2026-11-17 18:41:18 PST | `.runs/mtg181/follow.{stdout,stderr}.log` | 539 |
| `task_f72151…` (MTG-174) | `/Users/jack/src/manabot.elemental-ten-dollar` | 2026-10-27 UTC | 2026-11-17 18:41:18 PST | `.runs/mtg174-training-report-owner.{stdout,stderr}.log` (still appending Jan 2 09:59, 8.3 MB) | 537 |

After PR #2557 (`7f1ddd`), these rows surface as repeated-failure `other` blockers needing manual intervention instead of clear retirement guidance, while continuing to fail every hourly sweep.

## Contradiction of the leading theory

The Task brief hypothesized that a past retirement or worktree cleanup path deleted `.git` while leaving working-tree files behind. **That did not happen on any of the four directories:**

- None of the four paths appear in `git worktree list` or `<main>/.git/worktrees/` for `etude` or `manabot`.
- Every directory's APFS inode creation time (`btime`) is **after** its Task was created and **after** its worktree had already been removed (and after Task completion).
- None of the four directories contain any repository source files—only runtime `.lf/prompts/*-steer.md` (1 case) or `.runs/` logs (3 cases).

Separately, a probe against `git worktree remove --force` (Git 2.50.1) showed a **secondary partial-teardown risk**: if `git worktree remove --force <wt>` hits an unremovable entry (e.g., `Permission denied` on a read-only subdirectory), Git returns exit 255 and leaves `<wt>` on disk, **yet still deletes `<main>/.git/worktrees/<name>`**, leaving `<wt>/.git` as a dangling `gitdir:` pointer where `git rev-parse --absolute-git-dir` fails with `fatal: not a git repository: …`. That hits the exact same retirement failure path on the next sweep.

## Causal chains

### Chain 1 (Loopflow bug, still open): `etude.fdba33-hosted-view-a`

1. **Why did `/Users/jack/src/etude.fdba33-hosted-view-a` exist without `.git`?**
   It was created from scratch at `2026-12-05 22:50:30 PST` (`btime` matches to the second) by `prompt::write_prompt_log()` writing `.lf/prompts/20261205-225030-RvtJ7S-steer.md` (and a retry 23s later: `20261205-225053-SHtfe2-steer.md`).
2. **Why did `write_prompt_log()` run on an already-deleted checkout?**
   By `2026-12-05 18:39 PST` (`2026-12-06T02:39:28Z`, `lf.log.2`), the directory was already missing (`file journal append failed … No such file or directory`). Interactive Session `157f1c5750674d2f95ee460ce088e29f` (`held_terminal_id = 80d83320-…`, alive Dec 4 21:47 – Dec 8 07:59) remained open (before PR #2258 blocked deleting a live Session's checkout). When Task `fdba33` completed at `22:03:16 PST`, Loopflow emitted completion steer `77096c1e` at `22:50:30 PST`, and `steer::render()` called `prompt::write_prompt_log(repo, …, "steer", None)` with the Session's vanished `cwd`.
3. **Why did `write_prompt_log()` resurrect the vanished checkout directory?**
   `rust/loopflow-execution/src/prompt/mod.rs:1663` calls `fs::create_dir_all(repo_root.join(".lf/prompts"))` without checking whether `repo_root` exists. Immediately after, `crate::git::exclude()` treats `GitError::CommandFailed` ("not a git repository") as `Ok(())`, so the write succeeded silently into a brand-new plain directory.
4. **Why wasn't this caught when vanished checkouts were addressed in PR #2258 (`51ae136813`, Dec 26)?**
   PR #2258 added a guard in `context_block::write_context_file()` (`// Never recreate a vanished checkout to hold its context manifest.`), falling back to `home.join("context-deliveries")`, but missed `prompt::write_prompt_log()` (used by `steer::render()` from the exact same `lf __context-block` hook and from chat/launch wakes), `harness/antigravity.rs::launch_folder()`, and `git/scratch.rs::ensure()`.

### Chain 2 (External `LaunchAgents`): the other three directories

1. **Why did `etude.measure-whether-mirror-match-training`, `manabot.mtg-181-trial-two-seat`, and `manabot.elemental-ten-dollar` exist without `.git`?**
   Their worktrees and branches were deleted after October 2026 completion, but user-installed plists in `~/Library/LaunchAgents/` still target `.runs/…` inside those paths for `StandardOutPath`/`StandardErrorPath`:
   - `com.manabot.etu125-*.plist` → `/Users/jack/src/etude.measure-whether-mirror-match-training/.runs/…` (`btime` Oct 22 12:49:27)
   - `gg.manabot.mtg181.grid-follower.plist` → `/Users/jack/src/manabot.mtg-181-trial-two-seat/.runs/…` (`btime` Nov 17 18:41:18)
   - `gg.manabot.mtg174.training-report.plist` → `/Users/jack/src/manabot.elemental-ten-dollar/.runs/…` (`btime` Nov 17 18:41:18; still running and writing `mtg174-training-report-owner.stderr.log` as of Jan 2 09:59)
2. **Why did `task_retirements` pick them up in December?**
   Their `workspaces` rows migrated on Dec 6 (`workspace_delivery`) with `ended_at IS NULL`; when `end_finished_work_state` ran on Dec 7, `pending_retirements()` enqueued them (`due_at` Dec 7 09:18:49 PST).

### Chain 3 (Loopflow retirement bug, still open): infinite `fatal: not a git repository` loop

1. **Why did all four rows fail 537–556 hourly sweeps instead of reporting a clear hold?**
   `retirement::advance()` (`rust/loopflow-execution/src/ops/task/retirement.rs:291`) checks `checkout.is_dir()` and immediately calls `lock_task_pr_mutation(checkout)`, which runs `git rev-parse --absolute-git-dir`. On any directory without valid `.git` metadata (resurrected plain dir, external dir, or dangling `.git` after a partial `git worktree remove` failure), this fails with `GitError::CommandFailed` before `unsettled_work`, `close_shells`, or `prepare_deletion` can run, and `record_retained()` classifies it as `RetirementCause::Other` with hourly backoff forever.
2. **Why would even reaching `wt.rs` fail or give bad advice?**
   - `wt::retained_delivery()` calls `git::current_branch(checkout)` and returns raw `GitError` when `.git` is missing/dangling.
   - `wt::BranchDeletion::require_checkout()` (hit by both completed and abandoned retirement) calls `mismatched_checkout(checkout)`, which tells the user to run `git -C <path> worktree remove .`—a command that fails with `fatal: not a git repository` on a plain or partially torn-down directory.

## Sized prevention (proposals; not yet applied)

1. **Code/types — never resurrect a vanished checkout (`prompt::prompts_dir`, `steer::render`, `antigravity::launch_folder`, `git::scratch::ensure`):**
   - Require `repo_root.is_dir()` before creating `.lf/prompts` or `.lf/scratch` (returning `io::ErrorKind::NotFound` if the checkout root itself is absent). Share one `prompt::prompts_dir` helper between `write_prompt_log` and `antigravity::launch_folder`.
   - In `steer::render()`, mirror `context_block::write_context_file()`: when `!repo.is_dir()`, write the steer JSON into `home.join("context-deliveries")` (which `file_retention` already prunes) instead of recreating `repo`.
2. **Code/types — classify non-git and partially torn-down checkouts cleanly in retirement (`wt.rs`, `retirement.rs`):**
   - Add a `wt::is_git_checkout(path)` check (`path.is_dir()` + `path.join(".git").try_exists()?` + `git::absolute_git_dir(path)` succeeds, treating only `"not a git repository"` as `false` and propagating I/O errors).
   - Guard `lock_task_pr_mutation(checkout)` on `wt::is_git_checkout(checkout)?`.
   - When `checkout` exists on disk but `!wt::is_git_checkout(checkout)?`, return `RetirementCause::UnsettledDelivery` with safe manual-inspection wording (`Checkout is no longer a Git worktree. Inspect <path> and save any work. Delete the directory only if it is safe to remove.`)—never auto-deleting unknown files, never looping as `Other`, and never suggesting broken `git -C <path> worktree remove .`.
3. **Automated tests:**
   - Unit tests verifying `write_prompt_log`, `steer::claim` / `claim_chat_wake` / `claim_launch`, `antigravity::launch_folder`, and `scratch::ensure` never create a missing checkout directory (and steers fall back to `context-deliveries`).
   - Retirement tests covering (a) a plain directory without `.git` (completed with merged PR, completed without PR, and abandoned), (b) a partially torn-down worktree with a dangling `.git` after a failed `git worktree remove --force`, and (c) clean retirement on the next sweep once the directory is removed.
4. **Live Machine follow-up (outside code change, for the Machine owner):**
   - Unload/remove the stale `~/Library/LaunchAgents/{com.manabot.etu125-*,gg.manabot.mtg181.grid-follower,gg.manabot.mtg174.training-report}.plist` jobs (especially `mtg174`, which is still writing stderr continuously) and remove the four plain directories after inspecting them.
