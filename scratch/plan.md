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

### Next pass — resolve the directory and use it throughout the checkout

- Start with the repository setting catalogue
  (`rust/loopflow-execution/src/config/catalog.rs`) and repository-owned config
  reader (`config.rs::load_repo_config`). Resolve one repository-relative
  directory and pass it to operations that need its absolute path, membership,
  or literal Git pattern. Reject paths that escape the checkout or enter Git
  metadata. Reuse the common-directory, locked atomic exclude writer already
  built. Test linked worktrees and a literal custom path with spaces and Git
  glob characters. Do not read Machine or skill preferences for this path.
- The runtime consumers include `git/scratch.rs`, `git/mod.rs`
  (`NON_SOURCE_PATHSPECS` affects rescue and prune), `ops/task/{directory,
  find,snapshot,workspace}.rs`, `context_block.rs`, `prompt/mod.rs`,
  and the fixed `diff_hidden` default. Keep traversal bounded and ensure
  the ignored parent `.lf/` can still lead to its notes in the file browser.
  The manifest already carries the absolute directory as `scratch`, even
  when there are no files. Resolve the plan filename against that directory.
- Keep the checkout carrier from Pass 2. Review using directory-relative
  names on the new `MovedCheckout.notes` field so the receiver can restore
  files under its own resolved path. Move and rental launch/return share one
  snapshot and restore path. Keep tracked paths safe and preserve the
  distinction between an empty snapshot and a released sender with no field.
  Update the shared DTO fixture and both language checks with the field's
  settled semantics.
- Finish the presentation path through the existing Task files projections.
  Desktop still matches `scratch/` in `TaskFilesStore.swift` and
  `Views/TaskFilePicker.swift`. `ReviewOrder.swift` hardcodes
  `scratch/tour.yaml` and `DiffReviewState.swift` hardcodes both the
  diff filter and the freshness test. Pass the resolved directory or use
  existing resolved file classifications from Rust. Do not add a Swift config
  reader.

### Following pass — rollout, prompts, and user docs

- Settle how automatic legacy cleanup identifies branch-added working notes
  under `scratch/` without treating new ordinary source files there as notes.
  Inspect `ops/scratch.rs`, `ops/land.rs`,
  `ops/sync.rs::continue_delivery_scratch_conflicts`, and the temp-index
  `Selection::UntrackScratch`. The old branch diff alone cannot distinguish
  notes from source files, and ignoring the whole old path after untracking
  recreates the Git failure above. Review a narrow legacy classification and
  whether exact-path exclusion or relocation of untracked old notes best
  preserves them. Keep the manual legacy command through rollout.
- Remove `scratch/.gitkeep`. Drop the CI check requiring the directory to
  exist so a checkout with no legacy notes is a candidate. Keep PR draft state
  as the matrix selector and check legacy cleanup on ready PRs and queue
  runs during rollout. Once the survival path is known, file the Task that
  removes legacy cleanup and its tests after affected branches drain.
- Update builtin skills, `LOOPFLOW.md`, headless directions, and Graph
  annotations to refer to the scratch directory from injected context.
  `lf page build` already derives output from its source path. Update help,
  its page examples, and review-page and tour instructions to use that path.
  Check prompt goldens, documented commands, and focused launch fixtures.
- Reconcile `docs/ops.md`, `.github/CI.md`, `docs/glossary.md`,
  `docs/agent-api.md`, `docs/config.md`, `README.md`, `docs/index.md`,
  `docs/getting-started.md`, `docs/orchestration.md`,
  `docs/dev/{delivery,machines}.md`, `AGENTS.md`, and the related QA guides.
  Explain checkout lifetime, how the exclusion is installed, and the final
  rental note copy. Check the demo in both configurations.

## Review questions

- Git's exclude file is shared by linked worktrees. A change to the repository
  setting must avoid leaving behind a Loopflow-owned old rule that silently
  hides source, while allowing two branches with different config to run.
  Never delete an old unmarked rule that a person may have authored.
- Worktree creation followed only by raw Git lacks a Session or stage-all to
  install the rule today. Settle the placement path against the fresh-checkout
  demo before updating docs.
- An integration merge can overwrite an ignored note when the incoming tree
  starts tracking that path. The former plan deferred it because this
  repository had only a sentinel and rejected every other file under the
  old path. Custom directories make the collision plausible. Test sync with
  such an incoming addition before choosing what to do.
- The released CLI can be strict about new repository settings. Keep this
  repository on the implicit default while the old CLI still reads its
  config. The active Task's legacy plan and pages remain readable during the
  Graph until the new implementation moves the full workflow.
