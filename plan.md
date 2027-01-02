# Plan: Stop resurrecting vanished checkouts and retire rows whose worktree is gone

Root-cause investigation is recorded in `.lf/scratch/5whys-retained-lost-git.md`.
Plan review (`.lf/scratch/concept-review.page.html`) changed two concepts from the first draft:
steers stop being copied into the checkout at all, and a directory with no `.git` entry counts as
a gone checkout instead of a person-held one.

## Outcome & demo

1. **Steer delivery writes no file.** The store is the only copy of a steer; the hook text cites
   `lf session steers <session> --source <steer-id>` (an existing command) as the complete source.
   A Session whose checkout vanished receives steers exactly like any other, and nothing is created
   at its old path.
2. **`write_prompt_log` cannot create a missing checkout root.** It returns `NotFound` when
   `repo_root` is not a directory. Antigravity's `launch_folder` goes through the same helper.
3. **A recorded checkout path with no `.git` entry is a gone checkout.** Retirement retires the row
   and leaves the directory untouched, the same as an absent path. The four live rows retire on the
   first sweep after upgrade with no manual step.
4. **A leftover from a failed `git worktree remove` (dangling `.git` pointer) is held for a person
   once, clearly.** `RetirementCause::UnsettledDelivery`, `failures == 0`, no
   `fatal: not a git repository`, no `git -C <path> worktree remove .` advice; deleting the
   directory retires the row on the next sweep.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib -- \
  ops::task::retirement::tests:: \
  prompt::tests::write_prompt_log \
  steer::tests::claims_cite \
  antigravity::tests::launch_folder \
  ops::wt::tests::deletion_removes_checkout < /dev/null
```
Proving:
- `steer::claim` / `claim_chat_wake` / `claim_launch` for a Session whose checkout path is deleted
  return text citing `lf session steers <session> --source <id>` and leave the path absent; with a
  live checkout they add no file under `.lf/prompts`.
- `write_prompt_log` and `antigravity::launch_folder` return `NotFound` without creating a missing
  checkout directory.
- `retirement::sweep` on a plain directory with no `.git` (completed merged, completed PR-less,
  abandoned) retires the row, keeps the directory and its files, and records no blocker.
- `retirement::sweep` on a worktree left with a dangling `.git` by a failed
  `git worktree remove --force` records `UnsettledDelivery` with `failures == 0` and
  `needs_person == true`, then retires once the directory is deleted.

## Review targets

All four met at `2dccd08675` (built concept review, `.lf/scratch/concept-review.page.html`); none open.

- Steer rendering takes no checkout path and performs no filesystem write — met: `steer::render(session, steers, remaining)`.
- One predicate checks for a local Git entry — met: `wt::has_git_entry`, called only by
  `retirement::retire_missing_checkout` and `BranchDeletion::require_checkout`.
- No guard is added to `git::scratch::ensure` — met: file untouched.
- No plain directory is deleted or modified by retirement — met:
  `sweep_releases_recreated_directories_without_touching_their_contents`.

## Noun inventory

No new schema tables, columns, wire types, `RetirementCause` variants, CLI flags, or protocol versions.

| Noun | Disposition | Reason / existing owner |
|---|---|---|
| steer source file (`.lf/prompts/*-steer.md`) | deleted | Second copy of a store row. `lf session steers <id> --source <steer>` already reads the complete steer; the rendered block already names `lf session steers`. |
| `LF_HOME/context-deliveries` steer fallback | deleted (never built) | Only existed to give the steer copy somewhere to live. |
| `prompt::write_prompt_log` | survives | Canonical `.lf/prompts` writer; refuses a missing `repo_root` via `prompt::prompts_dir`. |
| `prompt::prompts_dir` | survives (internal helper) | One `.lf/prompts` + `git::exclude` setup for `write_prompt_log` and `antigravity::launch_folder`. |
| `git::scratch::ensure` guard | deleted (never built) | Every caller runs after `git worktree add` or after proving the worktree holds the Task branch (`ops/workspace.rs`, `git/worktrees.rs`, `harness/common.rs` via `git::worktree_root`). No caller can pass a vanished root. |
| `retirement::retire_missing_checkout` | survives, widened | "Gone" is an absent path or a path with no `.git` entry. Already documented as "a path already gone needs no permission to delete". |
| `wt::has_git_entry` | new internal predicate | Shared with `BranchDeletion::require_checkout` so abandon treats a plain directory as no checkout. |
| `wt::non_git_checkout` | survives, narrowed | Only for a dangling `.git` pointer: the remnant of Loopflow's own failed removal. |
| `RetirementCause::UnsettledDelivery` | reused | Existing person-held cause; no enum, migration, Swift, or protocol change. |
| `task_retirements` / `WorkspaceRetirement` | unchanged | |

## Source of truth & affected surfaces

- **Steers:** `steers` / `steer_delivered` rows. Hooks (`lf __context-block` → `steer::claim`) on
  every harness, chat wakes (`claim_chat_wake`), and launch wakes (`claim_launch`) all go through
  `steer::render`; Work-session wakes use `render_complete` and already write nothing.
- **Retirement:** `task_retirements` plus on-disk `intent.checkout` and `<checkout>/.git`. Consumers
  read through `ops::workspace::project_retirement` and need no edits.
- **Checkout states at retirement:**
  - absent, or present with no `.git` entry → gone: row retired, nothing on disk touched.
  - `.git` present but `git rev-parse --absolute-git-dir` fails with `not a git repository` →
    `wt::non_git_checkout` hold; `lock_task_pr_mutation` skipped; shells still closed.
  - other Git or I/O failure → `RetirementCause::Other`, unchanged.
  - live worktree on the wrong branch → existing `mismatched_checkout`, unchanged.

## Boundaries

- Retirement never deletes a path Git does not own.
- `.git` is tested on the checkout path itself before any `git` command runs, so a plain directory
  nested in an ancestor repository is never read as a checkout.
- `worktree_remove_owned` keeps using `git worktree remove`.
- Do not touch the live Machine's `~/.lf/loopflow.db`, `/Users/jack/src/*`, or
  `~/Library/LaunchAgents/*.plist` from code or tests.
- Security review not needed: local filesystem and SQLite retirement state only.

## Passes

- Pass 1 built in `7a7c034895`. Hooks and terminal wakes cite stored steers. Prompt, manifest and Antigravity writers create each directory below an existing root. Seven focused tests passed.
- Pass 2 built in `2dccd08675`. Retirement releases directories without a local `.git` entry and holds broken gitdir pointers for inspection. All 26 focused retirement, branch deletion, manifest and Antigravity tests passed. A read-only checkout reproduced Git exit 255 and a dangling pointer in a temporary repository.

## Deferred findings

- `path.join(".git")` presence is spelled inline in `ops/task.rs:663,1128`, `ops/workspace.rs:314-514`
  and `ops/task/remote.rs:80`. They agree with `wt::has_git_entry`. Note; folding is a separate outcome.
- `wt::not_a_repository` matches Git's English stderr (as `repo.rs:30` does). A translated Git would
  fall back to `other` with backoff. Note, unobserved.
- A regular file at the checkout path makes `has_git_entry` error instead of answering. Note, unobserved.

- `context_block::write_context_file` writes Markdown manifests into
  `LF_HOME/context-deliveries/*.json` for a vanished checkout. The suffix exists to satisfy
  `prune_context_deliveries`' extension filter. Separate outcome, small: let the pruner age out
  `.md` too, or name the directory's contents honestly.
- `agent::write_context_file`-style launch writes (`agent/mod.rs:461`, `harness/context.rs:171`)
  report `Missing checkout at <path>` for a vanished cwd. Interactive resume remains unobserved.
- A plain directory retired as gone may still have a stale `<main>/.git/worktrees/<name>`
  registration if someone deleted only `.git`. Note, unobserved; `git worktree prune` clears it.
- Live Machine follow-up stays with its owner: unload the stale `LaunchAgents` plists listed in the
  5-whys and delete the four directories. They no longer block anything.

## Docs

- `docs/workspaces.md` — non-Git directories retire silently without touching files on disk; unfinished removals with a broken `.git` entry hold with `Checkout removal did not finish…`.
- `docs/server.md` — `unsettled_delivery` covers leftover directories from unfinished removals.
- `docs/sessions.md` — `lf session steers <session> --source <steer-id>` example and no-file steer delivery.
- `docs/agent-api.md` — `lf session steers SESSION --source STEER_ID` command and hook source pointer.
