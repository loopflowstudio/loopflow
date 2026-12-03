# Plan: Exclude branch-added `scratch/` via `.git/info/exclude` and carry notes across Machines (LOO-1229)

## Outcome

A Task's notes (`scratch/plan.md`, review pages, `questions.md`, screenshots) stay out of feature-branch commits and PR diffs, even under raw `git add -A && git commit`. Files already tracked under `scratch/` on `main` and nested `foo/scratch/` stay ordinary tracked files. Notes go wherever the Task's checkout goes: `lf task move --machine`, `lf session send`/`receive`, and remote/rented runs. Branches opened before this ships still get their committed notes out of the PR at delivery, and keep them on disk.

The rule a person can hold: **notes are the part of the checkout Git does not carry.** They live in the checkout, go where it goes, and are deleted with it. (Replaces "notes go wherever the conversation goes": move, rental give-back, prune and merge all act on the checkout, and the conversation outlives each of them; second concept review.)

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

1. **Notes ride the checkout record (`MovedCheckout.notes`), not a ref on `origin`.** The brief offers either carrier. Pass over `refs/lf/scratch/<branch>`: LOO-1187 is deleting Git-ref plan exchange (`plan_git.rs`) after ~3.5k lines of dual ref+hub hardening, and the direction recorded 2026-12-02 is a cloud hub, not Git refs. A ref namespace written into every repository's GitHub remote is hard to withdraw once released; a field on `Move` is not. The plan's earlier size argument fails: transcripts, larger than any notes directory, already travel as `MovedFile`s in `Move` and sit in `task_moves.payload` (`ops/human_session/moves.rs:116-132`). Lost by this choice: notes on a Machine the Task never moved to, and notes written since the last copy when a rental is preempted (the step reruns). Alternative kept open: (b) the side ref, (c) wait for LOO-1187's hub.
2. **CI keys checkpoint-vs-candidate on draft state.** `.github/workflows/ci.yml:88-117` (`scratch-clear`) treats any file under `scratch/` besides `.gitkeep` as "checkpoint, defer the matrix". With notes ignored that is always false, so every `lf pr publish` would run the full Linux+macOS matrix. Choice: `lf pr publish` leaves the PR a draft (as `lf pr open` does, `ops/pr.rs` `draft`); `lf pr submit`, `lf pr arm`, `lf land` mark it ready; the matrix keys on `github.event.pull_request.draft` and the trigger adds `ready_for_review`. Alternative: a `checkpoint` label (publish looks unchanged, one more thing on the PR). The queue's "reject scratch artifacts" check stays until old branches drain.
3. **Delivery untracks old branches' notes instead of deleting them.** `clear_for_delivery` / `lf scratch clear` commit `git rm --cached` for branch-added `scratch/` files, so an old branch behaves like a new one from that commit on and notes stay on disk after landing. Alternative: keep deleting from disk (old and new branches then differ).
4. **Exclude line has three owners, one per way a note can reach a commit** (second review, finding 4). Keep: Session launch (`harness/common.rs`, reached from `drive.rs` and `native_session.rs`: an agent may run raw `git add -A`), `git::stage_all` (lf's own stage-everything), `git::scratch::untrack` (an untracked note with no rule is re-added by the next `git add -A`). Remove: `worktree_add_inheriting` (`git/mod.rs`, a fresh checkout has no notes until something launches), `commit_selected_with` / `Selection::Stage` and `commit_workflow --no-add` (`ops/commit.rs:96,183`: named paths or person-staged; the rule changes nothing). The brief's "worktree creation" and "`lf commit`" entry points are covered by what happens next in them (launch, `stage_all`), not by an eager call. The `add -u`/`add -A` partition stays. Marked for ship-review: the brief named more entry points; the alternative is keeping all seven.
5. **A finished Task's notes go with its worktree** (second review, question 1, taken as (a)). What should outlast the Task goes into the PR body, docs or memory before landing. Not recoverable later for Tasks that land in between: with notes out of Git, the PR's commit history no longer holds old plans. Alternative (b): keep a finished Task's last notes readable from the Task, a separate Task needing a store/hub home. Marked for ship-review.

## Design

### Exclusion
- `git::exclude` (`git/mod.rs:1543`) today shells out to `git rev-parse --git-path`, writes unlocked and non-atomically; three callers (`.lf/prompts/`, `.lf/tmp/`, the journal) share it. Rewrite in place: resolve via `worktrees::git_common_dir`, unlocked fast path when the line exists, else take `config::files::lock(&exclude)` (the lock `protect_private_file` holds, `config/files.rs:324`), re-read, append, atomic `NamedTempFile` + `persist`.
- Add `git::ensure_scratch_excluded(repo)` writing `/scratch/`. Outside a Git repo: `Ok(())`.

### Readers and staging (two bugs probed with `/scratch/` excluded)
- `ops/task/directory.rs:117-122`: `directory_snapshot` drops ignored entries when `show_ignored == false`, hiding every note. Exempt `scratch` and `scratch/*`. Notes are the person's, not build output; find/grep/changes/watch/prompt context already read them from disk.
- `ops/commit.rs:77` `commit_selected_with`: `git add -A -- scratch/<tracked>` exits 1 ("paths are ignored") for modified or deleted tracked files under an excluded dir; `git add -u` stages both. Partition selected paths against the temp index (`ls-files -z`): tracked → `add -u`, untracked → `add -A`. Fixes `lf scratch clear`, `clear_for_delivery`, `lf commit -p scratch/<tracked>`.

### Carrier
- `MovedCheckout` (`ops/human_session/moves.rs:108`) gains `notes: Vec<MovedFile>`: the untracked regular files under `scratch/`. No checkout, no notes, by construction. Receive replaces the untracked set under `scratch/` with what arrived (writes through the existing `write_file` path check; skips paths tracked in the index; deletes untracked notes absent from the list), so `[]` means emptied.
- One reader and one writer for "a checkout's notes" (reader reuses the 2,000-entry, no-symlink walk from `ops/task/snapshot.rs:scratch_paths`), used by `Move`, the rental launch and `copy_up`, and whatever creates a checkout elsewhere from `TaskSource` (answers the old "does `lf --machine M task run` need its own carry": no, same writer).
- Released peers: a released sender's `MovedCheckout` has no `notes` key, and its notes are on the branch it pushed. Follow `MovedTask.auto`: required nullable key (`Option::deserialize`) for that one reason, comment names the Task that makes it required (file it). `tests/fixtures/dto/move.json` and each language's fixture test gain the field. This is the part that is hard to change once shipped.
- Rentals: `TaskSource` stays as is (env var, `ops/task/remote.rs`); notes go down over the launch's SSH and come up in `rental/recovery.rs::copy_up` beside `lf session history export`. `HOLDINGS` (`rental/recovery.rs:413-420`) uses `git status --porcelain`, which omits ignored files: it becomes "does this checkout hold notes nobody copied", so give-back refuses until the final copy took them.

### Prune
- `git/worktrees.rs` stale check (~1739-1744): with no Task and no PR, staleness is days since `HEAD` moved. Notes no longer move `HEAD`, so a `lf wt create` checkout with a week of `scratch/plan.md` edits reads as untouched and prune deletes it with nothing saved. Count the newest note's mtime alongside `HEAD`'s. Notes still never *retain* a checkout otherwise; `prune_removes_old_checkout_whose_only_changes_are_notes` keeps passing for notes as old as the commit.
- No step hook, no commit hook, no ref cleanup on branch delete: nothing lives on `origin`.

### In-flight branches
- `lf scratch clear`, `clear_for_delivery`, `continue_delivery_scratch_conflicts` and the land checks keep working on branches with committed notes, now untracking (Decision 3).
- File the removal Task in this change, naming what goes once no open branch tracks notes: `ops/scratch.rs`, `git/scratch.rs`, `lf scratch clear`, `continue_delivery_scratch_conflicts`, the checks in `ops/land.rs`, the `add -u` partition's reason, the queue's scratch check, `scratch/.gitkeep` and CI's `test -d scratch`, and the land/sync/scratch tests that cover them.

## Passes

**Pass 1** — `1048613475` installs Git exclusion, keeps notes visible in Task files, untracks legacy notes through delivery (including stacked conflicts), and uses draft PRs to defer CI. Local CLI checks passed for publish and local land. The hosted matrix is deferred to CI (no PR exists yet).

The two preservation findings recorded after Pass 1 (`554cb56a5e`) are settled by the checkout rule: prune deletes notes with their checkout (moved Tasks were carried first; finished Tasks per Decision 5), with the staleness fix above; the merge overwrite is deferred (below).

### Pass 2 — Notes on the checkout, through moves and rentals (next)
- Trim exclude owners to three (Decision 4).
- `MovedCheckout.notes`, one reader/writer, receive replacement semantics, DTO fixture + Rust/Swift fixture tests, nullable-for-released-sender comment + its Task.
- Rental: notes down at launch, up in `copy_up`, `HOLDINGS` asks about uncopied notes.
- Prune staleness counts newest note mtime.
- Engine: delete `pub use publish as open` (`engine/pr.rs:148`); both wire kinds call `publish`.
- Tests: Acceptance 4–6 in `machine_commands.rs` (spaces/brackets, binary, nested, deletion, tracked-path skip); a prune test with a fresh note on an old `HEAD`.
- Teaches: whether the rental SSH launch path and `Move` really share one writer without a third shape.

### Pass 3 — Docs, removal Task, verification
- User docs already drafted in `write-docs` (keep in sync if implementation changes details): `docs/ops.md`, `.github/CI.md`, `docs/glossary.md`, `docs/agent-api.md`, `docs/config.md`, `README.md`, `docs/index.md`, `docs/getting-started.md`, `docs/orchestration.md`, `docs/dev/delivery.md`, `docs/dev/machines.md`.
- Remaining in Pass 3: update `AGENTS.md` ("`lf pr submit` and `lf land` run `lf scratch clear`, which removes added files" and "land: clears scratch"), builtins `pr-land`, `pr-submit`, `pr-publish`, and `lf pr publish` Clap help.
- File the removal Task; its list adds `Selection::UntrackScratch` / `untrack_scratch`, the `scratch-clear` CI job name and `test -d scratch`.
- File the separate Task folding `lf pr publish` and `lf pr open` into one command (presents the PR when a person ran it, prints the link otherwise; drops a CLI command and wire kind). Fix the `pr-publish` skill's "ready PR" wording here.
- Focused suites for touched modules; `cargo fmt`.

## Settled review notes (second concept review, `0d97ab7aa8`)

- `--ready` on `lf pr publish`: dropped. Ready without sync is `gh pr ready`; with sync, `lf pr submit` (finding 6).
- Target "no `refs/lf/*` on a remote": met (only writer is local `refs/lf/pruned/`).
- Target "publish skips the matrix": met in code (`ci.yml` candidate=false on draft; `create_or_update_pr` marks ready when `draft` is false); not seen on GitHub.
- Target "removal Task filed": not yet (Pass 3).

## Review targets

The next concept-review passes when:
- `lf task move --machine` there and back carries notes exactly (text, binary, nested, spaces/brackets, deletions), leaves `git status --porcelain` clean, and never writes them into a tracked path; `notes` sits on `MovedCheckout`, read and written by one pair of functions that the rental path also uses.
- A rental whose only output is `scratch/` notes is not reported as holding nothing, and its notes arrive in the local worktree on give-back.
- A non-Task checkout whose `HEAD` is old but whose notes were edited inside the stale window survives `lf wt prune`.
- `ensure_scratch_excluded` has exactly the three owners in Decision 4.
- `engine/pr.rs` has one publish function; no `publish as open` alias.

## Deferred findings

- Merge replaces an ignored note when `main` gains a tracked file at that path (`git merge --no-ff --no-commit`, Git 2.50.1; `--no-overwrite-ignore` covers only fast-forwards; `with_preserved_edits` sees a clean status). Needs notes already tracked on `main`; here `main` tracks only `scratch/.gitkeep` and the queue rejects the rest. Would take: before a merge, set aside untracked notes whose paths the incoming tree adds.
- `lf commit -p scratch/plan.md` on an ignored note fails with Git's "paths are ignored". Nothing in lf selects a note for commit.
- A ready PR stays ready: after `lf pr submit` every push runs the full matrix (previously a notes-re-adding step commit deferred it). Intended reading of "ready"; nothing converts back to draft.
- This branch tracks its own `scratch/` notes (committed by released lf); it drains through Pass 1's untracking at delivery.
- Path/symlink/tamper validation for an untrusted remote ref: moot under the Move carrier; the sender is a Machine you added and `write_file` already refuses escaping paths.
- Notes on a fresh checkout of a branch on a Machine the Task never moved to: not carried (Decision 1). Would take the hub (LOO-1187) or the side ref.
- Notes written since the last copy on a preempted rental: lost, step reruns. LOO-1187's continuous record copy would narrow this.

## Done when

- `/scratch/` is in `<git-common-dir>/info/exclude` before any note can reach a commit: Session start (incl. `lf init`), lf's stage-everything (`lf commit`, step commits) and untracking install it idempotently; `.gitignore` untouched.
- New `scratch/` files are ignored by Git across the main repo and linked worktrees; tracked `scratch/` files on `main` and nested `foo/scratch/` stay tracked.
- `lf task files`/`find`/`grep`/`changes`, `TaskFilesWatch`, `lf page open`, `lf sync` see and keep notes; `lf wt prune` keeps a checkout whose notes are still being edited and otherwise deletes notes with their checkout.
- `lf task move --machine`, `lf session send`/`receive` and remote/rented runs carry notes with the checkout (text, HTML, nested, binary, deletions) without adding any to `refs/heads/<branch>`.
- Old branches' committed notes leave the PR through `lf scratch clear`, `lf pr submit`, `lf land`.
- CI still defers the matrix for checkpoint PRs.
