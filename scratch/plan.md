# LOO-1229 — Keep checkout notes out of Git

## Direction

“Direction change: the scratch directory becomes configurable, default `.lf/scratch/` instead of `scratch/`.” — Jack Heart, 2026-12-03

A top-level `scratch/` can belong to the repository. In a disposable Git
checkout with new files in both directories, the rule from Pass 1,
`/scratch/`, caused raw `git add -A` to omit `scratch/catalog.md` and stage
`.lf/scratch/plan.md`. Using `/.lf/scratch/` staged just
`scratch/catalog.md`. The prior plan's fixed path breaks the revised outcome at
Git staging and in every consumer that classifies notes by path. Pass 3 stopped
path-dependent edits for concept review and realign. Keep the revised work in
LOO-1229.

## Outcome

The checkout's working notes live in `.lf/scratch/` by default. The repository
can put them elsewhere with a repository-relative `scratch:` in
`.lf/config.yaml`. One resolved path drives Git exclusion, context, file
browsing, review pages, sync, prune, and Machine transfer. Tracked files under
the resolved directory remain tracked. Ordinary top-level `scratch/` files
can be source content. Remove this repository's `scratch/.gitkeep` and the
filename exception in legacy cleanup. Loopflow creates the notes directory
when it writes the first file.

Notes live and move with the checkout. They go with Task Machine moves,
`lf session send` / `receive` that carry a checkout, and remote and rented runs.
Pruning a checkout removes its notes. Recent note edits postpone stale pruning.
Delivery still drains branch-added notes committed under legacy `scratch/`
before the rollout and leaves their contents on disk.

## Demo and verification

1. Start a Session in a fresh Task checkout. The common Git exclude file holds
   `/.lf/scratch/`. Add a file to ordinary `scratch/`, a nested
   `sub/scratch/`, and plan, nested, and binary files to `.lf/scratch/`.
   Raw `git add -A` stages the ordinary source files. The notes stay visible in
   `lf task files`, find, grep, Desktop, and the context manifest. Then rerun the
   exercise in another repository with `scratch: work/notes` and include an
   edit to a file already tracked there.
2. Move the Task to a second Machine and back. Edit a note, create an HTML page,
   and delete a nested note on the second Machine. The returning checkout
   contains the new bytes and the deletion. Its Git status is clean, tracked
   files are intact, and `origin` holds no scratch refs. Repeat with the
   configured directory, including a receiving checkout that starts no Session.
3. Start a rental with the configured notes. Give it back after writing only
   notes. Interrupt the final copy once. The rental stays up, and retry
   transfers the notes before deletion.
4. Open a plan and compiled review page in the file browser. A note edit
   refreshes the scratch rail without refreshing the diff. A checkout with an
   old HEAD and a recent note survives `lf wt prune`.
5. On a legacy branch with committed working notes under `scratch/`, submit
   or land. The notes leave the PR and remain on disk. A subsequent
   `git add -A` keeps them out. Verify a normal repository-owned
   `scratch/catalog.md` reaches a ready PR.
6. Publish a draft PR. Hosted CI defers the matrix. Submit it and check that
   GitHub's `ready_for_review` event runs the matrix. Hosted CI and full Desktop
   coverage are deferred to CI.

## Passes

- Pass 1, `1048613475`, installed the first exclusion, kept notes visible in
  Task files, untracked legacy notes during delivery, and switched CI deferral
  to draft PRs. Local publish and land checks passed with the former path.
- Pass 2, `207428d109`, carried notes through Machine moves and rental launch
  and give-back, counted note edits for prune, and removed the duplicate
  engine publishing alias. Seven CLI tests, eight Rust unit tests, and the
  isolated Swift Move fixture passed with the former path. LOO-1233 tracks
  removal of the decoder for released senders.
- Pass 3, `3adcf2c1c`, corrected PR help and delivery skills. Four
  documented-command tests, the prompt golden, 25 local draft-CI tests, and
  formatting passed. LOO-1234 tracks consolidation of `lf pr publish` and
  `lf pr open`. The directory change superseded the remaining docs edits
  and the planned legacy-removal brief.
- Pass 4 (after the direction change) built no code. It revised the plan
  and ran a concept review of the configurable directory. The review split
  path consumers into readers and fences, and it raised the four decisions
  below.

## Decisions needed before the next pass

The concept review (`scratch/concept-review.html`, 2026-12-03) asks four
questions. Two cannot be taken headless: question 1 replaces the mechanism
named in the Task title, and question 4 names a wire field before it ships.
Each recommendation below is the review's. The next pass builds on them once
they are answered.

1. **How Git ignores the directory.** Recommended: the directory ignores
   itself. `ScratchDir::ensure` creates it with an untracked `.gitignore`
   containing `*`. In a throwaway repository, markers in `.lf/scratch/` and in
   `work/no tes[1]/` let `git add -A` stage only `scratch/catalog.md` and
   `.lf/config.yaml`. A tracked file inside the directory still showed as
   modified. Alternative: keep the shared `.git/info/exclude` line from the
   title. One launch covers every linked worktree. A setting change leaves a
   stale line that hides source in existing clones, and handling it needs
   marked lines, escaping, and deletion rules.
2. **A custom directory belongs entirely to scratch.** Recommended. Force-committed
   files stay tracked and are never overwritten by a Move. Mixed use is
   unsupported. That decision drops demo 1's tracked-file edit and the merge
   overwrite question.
3. **Tasks with a committed `scratch/plan.md`.** Recommended: at Session
   launch and delivery start, if the branch added `scratch/plan.md` and the
   scratch directory has no plan, commit the untracking of branch-added
   `scratch/` files with `Selection::UntrackScratch`. Then move them into the
   scratch directory. Their PR loses the notes then. Alternative: leave them
   until landing and read both paths. The repository cannot use `scratch/`
   for source until those branches drain.
4. **One name.** Recommended: `scratch` in commands, settings, and data, and
   "working notes" only in prose. Rename `MovedCheckout.notes`, `read_notes`,
   `write_notes`, and `latest_note` before release.

The released CLI rejects unknown repository config keys
(`config/catalog.rs` `deny_unknown_fields`). Keep this repository on the
implicit default. The rollout must not require a repository to set
`scratch:`.

## Review targets

Next pass (assuming the recommended answers):

- `ScratchDir` (resolve, ensure, path, contains, plan) is the only resolver.
  The default is `.lf/scratch`. Repository `scratch:` is the only override.
  Paths that escape the checkout or enter `.git` are rejected.
- Readers use it: the context block, manifest, and plan path; Task
  files/find/grep, including listing ignored `.lf`; page list and stamps;
  Move/rental snapshot; prune's newest-note time; and `lf page build`.
- Fences are deleted, not re-pointed: the `scratch/` entry in
  `NON_SOURCE_PATHSPECS`, `source_is_clean`, the `diff_hidden` default in Rust
  and Swift, and the tour freshness filter. An uncommitted
  `scratch/catalog.md` in a pruned worktree goes to the rescue commit. Check
  that the Task Diff lists no ignored untracked file before deleting the
  default.
- The ignore mechanism follows decision 1. A checkout from `lf wt create`, a
  Task checkout, or a received Move has the rule before any raw `git add -A`.
  A Session launch covers a checkout that lf did not create. Remove the
  shared-exclude writer and its Pass 1 call sites if decision 1 is answered
  (a).
- Wire paths in the moved-scratch field are relative to the directory. The
  receiver writes under its own resolved directory. The DTO fixture and the
  Rust and Swift checks reflect this. The distinction between empty and missing
  stays for LOO-1233.
- Desktop gets the directory from the wire. It has no `hasPrefix("scratch/")`
  or hardcoded `scratch/tour.yaml`.
- One test round-trips a directory whose name has a space through a Move.

Following pass: implement legacy migration according to decision 3. Remove
`scratch/.gitkeep` and CI's directory-must-exist check. Update builtin skills,
`LOOPFLOW.md`, and help to use "the scratch directory" from context. Reconcile
the docs listed in Pass 3's leftovers: `docs/ops.md`, `.github/CI.md`,
`docs/glossary.md`, `docs/agent-api.md`, `docs/config.md`, `README.md`,
`docs/{index,getting-started,orchestration}.md`,
`docs/dev/{delivery,machines}.md`, and `AGENTS.md`. File the removal Task for
legacy cleanup.

## Deferred findings

- Merging can overwrite an ignored note when another branch starts tracking
  that path. It requires a custom directory that receives commits. Decision 2
  (a) excludes this case.
- A repository that ignores all of `.lf/` ignores notes twice, which is harmless.
  The file browser must exempt the directory's ancestors.
- `.github` scratch-clear job: rename when the legacy guard goes (removal
  Task).
- Unreleased `/scratch/` exclude lines exist only in clones where a build from
  Pass 1 or Pass 2 launched a Session. This clone has none. No cleanup code is
  needed.
