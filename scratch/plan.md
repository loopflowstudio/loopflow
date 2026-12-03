# Plan: Exclude branch-added `scratch/` via `.git/info/exclude` and carry notes across Machines (LOO-1229)

## Outcome

A Task's notes (`scratch/plan.md`, review pages, `questions.md`, screenshots) stay out of feature-branch commits and PR diffs, even under raw `git add -A && git commit`. Files already tracked under `scratch/` on `main` and nested `foo/scratch/` stay ordinary tracked files. Notes go wherever the Task's conversation goes: `lf task move --machine`, `lf session send`/`receive`, and remote/rented runs. Branches opened before this ships still get their committed notes out of the PR at delivery, and keep them on disk.

The rule a person can hold: **a Task's notes go wherever its conversation goes.** Both are the run's working record; neither is the deliverable.

## Demo

```bash
lf task checkout LOO-1229
grep -qx '/scratch/' "$(git rev-parse --path-format=absolute --git-common-dir)/info/exclude"
printf '# Plan\n' > scratch/plan.md; mkdir -p sub/scratch; printf 'n\n' > sub/scratch/keep.md
git add -A && git commit -m work     # commits sub/scratch/keep.md; scratch/plan.md stays out
lf task files LOO-1229 scratch       # still lists scratch/plan.md
lf task move LOO-1229 --machine mini # mini's worktree has scratch/plan.md
git ls-remote origin 'refs/lf/*'     # nothing: no side refs on GitHub
lf pr publish                        # draft PR, no notes in the diff, CI matrix deferred
```

## Acceptance check

Two Machines sharing a bare `origin` (fixtures as in `rust/loopflow/tests/machine_commands.rs` and `scratch_tests.rs`):

1. A Task whose `main` tracks `scratch/.gitkeep` and `scratch/existing.md`: after a Session launch, `<git-common-dir>/info/exclude` holds `/scratch/`; `.gitignore` is untouched.
2. Create `scratch/plan.md`, `scratch/nested/new [notes].md`, binary `scratch/shot.png`; edit `scratch/existing.md`; add `src/work.txt`, `sub/scratch/keep.md`. `lf commit -m work --push`: `HEAD` and `origin/<branch>` have `src/work.txt`, `sub/scratch/keep.md` and the edit, none of the three new notes.
3. `lf task files` (root and `scratch`, `show_ignored = false`), `lf task find`, `lf task grep`, `TaskFilesWatch` see `scratch/plan.md`; `lf sync` / `with_preserved_edits` and `lf wt prune` keep it.
4. `lf task move <ID> --machine mini`: mini's worktree has exact bytes for the three notes, clean `git status --porcelain`, `/scratch/` excluded.
5. On mini edit `scratch/plan.md`, add `scratch/ship-review.html`, delete `scratch/nested/new [notes].md`, move back: A's existing worktree has the edit and the page, not the deleted note; `scratch/existing.md` and `.gitkeep` intact.
6. A remote/rented run of a Task with notes starts with them, and the notes written there come back on give-back; a rental whose only output is notes is not given back before they are copied.
7. An old branch with committed `scratch/legacy.md`: `lf scratch clear` and `lf land --local` take it out of `HEAD`, leave it on disk (ignored), keep tracked edits to `scratch/existing.md`.

## Decisions (headless; marked for ship-review)

These follow `scratch/concept-review.html` recommendations. Q1 and Q2 are also in `scratch/questions.md`.

1. **Notes ride the `Move`, not a ref on `origin`.** The brief offers either carrier. Pass over `refs/lf/scratch/<branch>`: LOO-1187 is deleting Git-ref plan exchange (`plan_git.rs`) after ~3.5k lines of dual ref+hub hardening, and the direction recorded 2026-12-02 is a cloud hub, not Git refs. A ref namespace written into every repository's GitHub remote is hard to withdraw once released; a field on `Move` is not. The plan's earlier size argument fails: transcripts, larger than any notes directory, already travel as `MovedFile`s in `Move` and sit in `task_moves.payload` (`ops/human_session/moves.rs:116-132`). Lost by this choice: notes on a Machine the Task never moved to, and notes written since the last copy when a rental is preempted (the step reruns). Alternative kept open: (b) the side ref, (c) wait for LOO-1187's hub.
2. **CI keys checkpoint-vs-candidate on draft state.** `.github/workflows/ci.yml:88-117` (`scratch-clear`) treats any file under `scratch/` besides `.gitkeep` as "checkpoint, defer the matrix". With notes ignored that is always false, so every `lf pr publish` would run the full Linux+macOS matrix. Choice: `lf pr publish` leaves the PR a draft (as `lf pr open` does, `ops/pr.rs` `draft`); `lf pr submit`, `lf pr arm`, `lf land` mark it ready; the matrix keys on `github.event.pull_request.draft` and the trigger adds `ready_for_review`. Alternative: a `checkpoint` label (publish looks unchanged, one more thing on the PR). The queue's "reject scratch artifacts" check stays until old branches drain.
3. **Delivery untracks old branches' notes instead of deleting them.** `clear_for_delivery` / `lf scratch clear` commit `git rm --cached` for branch-added `scratch/` files, so an old branch behaves like a new one from that commit on and notes stay on disk after landing. Alternative: keep deleting from disk (old and new branches then differ).
4. **Exclude line has three owners, covering the brief's entry points.** The brief asks for eager calls at worktree creation/placement, session start, `lf commit` and `lf init`; the review (finding 5) argues for two owners (Session launch, `git::stage_all`). Kept the brief's coverage through the fewest functions: `worktree_add_inheriting` (wt create, new task checkout/run), Session launch in `harness/native_session.rs` (session start, `lf init`, existing worktrees), `git::stage_all` (`lf commit`, step commits, move checkpoints). No calls in placement, `restore_task_checkout` or `repository/location.rs::reconcile`. ship-review: drop the worktree call if two owners is preferred.

## Design

### Exclusion
- `git::exclude` (`git/mod.rs:1543`) today shells out to `git rev-parse --git-path`, writes unlocked and non-atomically; three callers (`.lf/prompts/`, `.lf/tmp/`, the journal) share it. Rewrite in place: resolve via `worktrees::git_common_dir`, unlocked fast path when the line exists, else take `config::files::lock(&exclude)` (the lock `protect_private_file` holds, `config/files.rs:324`), re-read, append, atomic `NamedTempFile` + `persist`.
- Add `git::ensure_scratch_excluded(repo)` writing `/scratch/`. Outside a Git repo: `Ok(())`.

### Readers and staging (two bugs probed with `/scratch/` excluded)
- `ops/task/directory.rs:117-122`: `directory_snapshot` drops ignored entries when `show_ignored == false`, hiding every note. Exempt `scratch` and `scratch/*`. Notes are the person's, not build output; find/grep/changes/watch/prompt context already read them from disk.
- `ops/commit.rs:77` `commit_selected_with`: `git add -A -- scratch/<tracked>` exits 1 ("paths are ignored") for modified or deleted tracked files under an excluded dir; `git add -u` stages both. Partition selected paths against the temp index (`ls-files -z`): tracked → `add -u`, untracked → `add -A`. Fixes `lf scratch clear`, `clear_for_delivery`, `lf commit -p scratch/<tracked>`.

### Carrier
- `Move` (`ops/human_session/moves.rs:39`) gains `notes`: the untracked regular files under `scratch/` as `Vec<MovedFile>`, read beside `read_tree` with the 2,000-entry, no-symlink walk from `ops/task/snapshot.rs:scratch_paths`. Receive replaces the untracked set under `scratch/` with what arrived (writes through the existing `write_file` path check; skips paths tracked in the index; deletes untracked notes absent from the Move). Wire rule: required nullable key (`Option::deserialize`), so `None` = "sender carried no notes" (leave disk alone) and `Some([])` = "emptied". `tests/fixtures/dto/move.json` and each language's fixture test gain the field. Check at implement: does a released peer's `Move` (no key) still need to parse? If yes, say so on skew rather than default.
- Remote and rented runs: `TaskSource` stays as is (env var, `ops/task/remote.rs`). Notes go down over the launch's SSH (not the env var), and come up in `rental/recovery.rs::copy_up` beside `lf session history export`, written into the local Task worktree on the final copy. `HOLDINGS` (`rental/recovery.rs:413-420`) uses `git status --porcelain`, which omits ignored files: count untracked `scratch/` files as holdings until the final copy took them, so give-back refuses otherwise.
- No step hook, no commit hook, no ref cleanup on branch delete: nothing lives on `origin`.

### In-flight branches
- `lf scratch clear`, `clear_for_delivery`, `continue_delivery_scratch_conflicts` and the land checks keep working on branches with committed notes, now untracking (Decision 3).
- File the removal Task in this change, naming what goes once no open branch tracks notes: `ops/scratch.rs`, `git/scratch.rs`, `lf scratch clear`, `continue_delivery_scratch_conflicts`, the checks in `ops/land.rs`, the `add -u` partition's reason, the queue's scratch check, `scratch/.gitkeep` and CI's `test -d scratch`, and the land/sync/scratch tests that cover them.

## Passes

### Preservation findings for review

- `with_preserved_edits` checks ordinary `git status` and stashes only untracked, non-ignored files. A temporary repo with `/scratch/` excluded, a clean status, and local `scratch/plan.md` reproduced data loss: `git merge --no-ff --no-commit main` replaced the note when `main` added a tracked file at that path. `rust/loopflow-execution/src/git/mod.rs::merge` uses those flags. Decide how checkout updates keep the local bytes when the target takes over the path.
- `git/worktrees.rs::classify` and `remove_worktree_target` deliberately drop notes on stale, finished, and moved checkouts. `worktree_tests::prune_removes_old_checkout_whose_only_changes_are_notes` expects the bytes to disappear without a saved ref. The plan assumes prune already keeps notes. Decide when a checkout can be deleted and where its notes live afterward, including before a first Move and after landing.
- Both findings affect the lifetime of notes before transport. Review and realign the preservation model before Pass 2. The verification target remains Acceptance 3.

**Pass 1** — `1048613475` installs Git exclusion, keeps notes visible in Task files, untracks legacy notes through delivery (including stacked conflicts), and uses draft PRs to defer CI. Local CLI checks passed for publish and local land. The hosted matrix is deferred to CI.

### Pass 2 — Notes on the Move and through rentals
- `Move.notes` read/write, DTO fixtures, receive replacement semantics.
- Rental/remote: notes down at launch, up in `copy_up`, `HOLDINGS` counts notes.
- Tests: Acceptance 4–6 in `machine_commands.rs`, including spaces/brackets, binary, nested, deletion, tracked-path skip.
- Teaches: whether `lf --machine M task run` (non-rental) shares the rental path or needs its own carry.

### Pass 3 — Docs, removal Task, verification
- User docs already drafted in `write-docs` (keep in sync if implementation changes details): `docs/ops.md`, `.github/CI.md`, `docs/glossary.md`, `docs/agent-api.md`, `docs/config.md`, `README.md`, `docs/index.md`, `docs/getting-started.md`, `docs/orchestration.md`, `docs/dev/delivery.md`, `docs/dev/machines.md`.
- Remaining in Pass 3: update `AGENTS.md` ("`lf pr submit` and `lf land` run `lf scratch clear`, which removes added files" and "land: clears scratch"), builtins `pr-land`, `pr-submit`, `pr-publish`, and `lf pr publish` Clap help.
- File the removal Task. Focused suites for touched modules; `cargo fmt`.

## Docs-surfaced question

- **Ready PR without syncing (ties to Decision 2):** Under draft-on-publish, `lf pr publish` creates a draft PR (matching `lf pr open`, headless) and `lf pr submit` syncs and marks it ready. If someone wants a ready PR (and full CI) without syncing first, today the docs point them to `lf pr submit` or `gh pr ready`. Should `lf pr publish` stay draft-only (relying on `lf pr submit` / `gh pr ready`), or does it need a `--ready` flag (or the `checkpoint` label alternative from `scratch/questions.md` #2)?

## Review targets

The next concept-review passes when:
- No `refs/lf/*` is written to any remote; nothing on `origin` needs cleanup when a branch dies.
- A `lf pr publish` of a branch with only notes changed in `scratch/` does not run the full CI matrix; `lf pr submit` / `lf land` do.
- A rental whose only output is `scratch/` notes is not reported as holding nothing, and its notes arrive locally on give-back.
- Landing an old branch leaves its notes on disk and out of `main`; the removal Task is filed and lists what goes.
- Check the exclusion entry points in Decision 4 and the older-checkout paths in `scratch/questions.md`.

## Deferred findings

- Path/symlink/tamper validation for an untrusted remote ref: moot under the Move carrier; the sender is a Machine you added and `write_file` already refuses escaping paths.
- Notes on a fresh checkout of a branch on a Machine the Task never moved to: not carried (Decision 1). Would take the hub (LOO-1187) or the side ref.
- Notes written since the last copy on a preempted rental: lost, step reruns. LOO-1187's continuous record copy would narrow this.

## Done when

- Worktree creation, Session start (incl. `lf init`) and `lf commit` idempotently put `/scratch/` in `<git-common-dir>/info/exclude`; `.gitignore` untouched.
- New `scratch/` files are ignored by Git across the main repo and linked worktrees; tracked `scratch/` files on `main` and nested `foo/scratch/` stay tracked.
- `lf task files`/`find`/`grep`/`changes`, `TaskFilesWatch`, `lf page open`, `lf sync`, `lf wt prune` see and keep notes.
- `lf task move --machine`, `lf session send`/`receive` and remote/rented runs carry notes (text, HTML, nested, binary, deletions) without adding any to `refs/heads/<branch>`.
- Old branches' committed notes leave the PR through `lf scratch clear`, `lf pr submit`, `lf land`.
- CI still defers the matrix for checkpoint PRs.
