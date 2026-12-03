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
Earlier checkouts move their notes in a one-time local sweep after release.

## Demo and verification

1. Start a Session in a fresh Task checkout. The notes directory has its own
   untracked `.gitignore` containing `*`. Add a file to ordinary `scratch/`, a nested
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
5. Commit and submit a project file at `scratch/catalog.md`. It appears in the
   Task Diff and the ready PR. An uncommitted edit to the file survives stale
   prune in the rescue commit.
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
- Pass 5, `ff506652fb`, wired the resolved directory through Git, context, Task files, page build, pruning, and Machine transfer. Fourteen focused Rust checks, six CLI integration checks, both `lf wt create` probes, architecture, and the server schema comparison passed.

## Decisions (answered 2026-12-03)

1. **The directory ignores itself** (1a): `ScratchDir::ensure` creates it with an
   untracked `.gitignore` containing `*`. No `.git/info/exclude` line.
2. **A custom directory belongs entirely to scratch** (2a). Mixed use is
   unsupported; force-committed files stay tracked and a Move never overwrites them.
3. **No migration code and no dual read path.** Answer: "manually migrate all
   the repos i hae on my disk, oterwise dont worry about it". After this ships,
   a one-time manual sweep of the local checkouts moves `scratch/` notes into
   `.lf/scratch/` and commits the untracking of branch-added `scratch/` files on
   their branches. The product carries no legacy `scratch/` handling, so the
   delivery-time "clear added scratch files" step goes too. Remaining Review
   targets that assume migration (`Selection::UntrackScratch`, two read paths)
   drop out.
4. **One name** (4a): `scratch` in commands, settings and data; "working notes"
   only in prose. Rename `MovedCheckout.notes`, `read_notes`, `write_notes`,
   `latest_note` before release.

The released CLI rejects unknown repository config keys
(`config/catalog.rs` `deny_unknown_fields`). Keep this repository on the
implicit default. The rollout must not require a repository to set
`scratch:`.

## Remaining pass

- Give Desktop the resolved directory from the Task files API. Use it for the
  picker, Open & Scratch, live refresh, and `tour.yaml`. Remove the Rust and
  Swift `diff_hidden` default for `scratch/` and the tour freshness exception.
- Delete the legacy branch-added scratch classifier and cleanup in delivery,
  sync, the prompt, `lf scratch clear`, and the CI guard. Keep draft PR
  deferral. Remove `scratch/.gitkeep`. Move this Task's working files out of
  the shipped tree while keeping a readable plan for the running Graph.
- Builtin skills and `LOOPFLOW.md` use the scratch directory supplied in
  context. Update the command help and docs listed in Pass 3's leftovers
  (`docs/ops.md`, `.github/CI.md`, `docs/glossary.md`, `docs/agent-api.md`,
  `docs/config.md`, `README.md`, `docs/{index,getting-started,orchestration}.md`,
  `docs/dev/{delivery,machines}.md`, and `AGENTS.md`). Keep the manual
  post-release sweep from decision 3.
- Verify the Desktop scratch rail and tour against the Task files API, and
  check that ordinary `scratch/catalog.md` reaches a ready PR. Update the
  shared DTOs and prompt fixtures for the final shape. Hosted CI and full
  Desktop coverage are deferred to CI.

## Deferred findings

- Merging can overwrite an ignored note when another branch starts tracking
  that path. It requires a custom directory that receives commits. Decision 2
  (a) excludes this case.
- Unreleased `/scratch/` exclude lines exist only in clones where a build from
  Pass 1 or Pass 2 launched a Session. This clone has none. No cleanup code is
  needed.
