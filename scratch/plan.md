# LOO-1225: Remove thin `gh` wrappers; delivery verbs replace `lf pr`

## Direction

Recorded on the Task (2026-12-03), quoted:

1. LOO-1229 is moving branch-added `scratch/` into `.git/info/exclude` plus cross-machine transport, "so guarding scratch/ doesn't require lf pr to wrap gh."
2. "Watching merge/CI, spawning ci-fix, and re-arming exact head (today's lf land --wait-and-fix) must stay, though the API shape can evolve."
3. "Be ruthless about which domains lf claims, and relatively completionist once a domain is claimed—so consider whether lf pr should shrink or go away in favor of delivery verbs over gh."

## Ship-review direction

Delivery verbs regroup under `wt`: `commit`, `sync`, `publish`, `submit`, `land` become `WtCommand` subcommands (canonical `lf wt land`), beside `create`/`switch`/`prune`/`delete`. `lf land`, `lf commit`, `lf sync` keep resolving by owner elision, so docs and Graph `cmd:` steps keep the short form. Help, `cli_discovery` tests and canonical command references change. See `scratch/ship-review-direction.md`.

Further ship-review answers (see `scratch/ship-review-direction.md`):

- Q1 B–F stay as built.
- **Stacked on LOO-1229** (`b68c5601ee`). With branch-added scratch excluded there, fix the delivery skills here: the `pr-publish`/`pr-submit`/`pr-land` skills drop the `pr-` prefix the commands dropped, or go where the command alone does the job. Delete `pr-land`/`pr-submit` if, without the scratch paragraph, they only restate `lf land`/`lf submit`; then `landing_name`'s skill-name branch goes too. Rename `pr-publish` (it reads the diff against the outcome, syncs, resolves conflicts) and rewrite stored Graphs naming it in this Task's migration, the same way `land --wait-and-fix` is rewritten. A skill can't share a command's name.
- **Delete `lf land --local`**: the flag, its merge path, its tests and help line.

The LOO-1229 update at `569d56bdfc` moves working notes to the configured
checkout directory, defaulting to `.lf/scratch/` with its own ignore file.
LOO-1229 still owns the removal of legacy delivery cleanup and the local
checkout sweep.

## Outcome

lf claims delivery, not the pull request. The `pr` group goes. `lf wt` owns worktree delivery and GitHub CLI handles the PR itself.

```bash
lf publish            # push, write PR copy from the Task, target the stack parent (always a ready PR)
lf submit             # sync, publish the exact head, record that a person merges it
lf land               # arm exact-head auto-merge, watch CI, run ci-fix, return when merged
lf land --no-wait     # arm the exact head and return; nothing watches

gh pr view | view --web | checks | edit --add-reviewer | close …   # the PR itself
gh run view --log-failed                                          # failing check logs
```

- `lf pr …` (any form) fails as an unknown command, like every removed verb.
- `lf repo people` goes; `github_people` is marked `-- leaving: github_people LOO-1225`.
- `lf pr reconcile` goes; `lf task complete <ID>` reads the PR fresh from GitHub (`PrReadFreshness::Fresh` when the cached phase isn't `Merged`).
- No draft creation: `lf pr open` and its `--draft` bit go; a draft is `lf publish` then `gh pr ready --undo`.
- Help and docs describe the verbs by who merges and whether the head is synced, not by what happens to `scratch/` (LOO-1229 removes that distinction).
- Server protocol: removals only. Drop `pr.request_review`, `pr.reviews`, `pr.checks`, `pr.abandon`, `pr.reconcile`, `pr.open`, `pr.arm`, `repo.people`, and (pass 4) `pr.publish`, `pr.submit`, `pr.land`: nothing sends them — Desktop's `ServedWrite.prPublish/prSubmit/prLand` exist only in `ServerProtocolTests`, the CLI calls `engine::pr` in-process. `REVISION` 11 → 12, `MIN_REVISION` stays 10. The `pr.land` Process label from `engine::pr::carry_land` / `launch::carry` is a Process name, not a wire kind, and stays.
- Stored Task Graphs migrate off `pr-publish` and `land --wait-and-fix`. The migration drops `--wait-and-fix` from captured `land` arguments and corresponding saved positions (`land --wait-and-fix --title T` → `land --title T`). The captured `pr-publish` skill and its saved position become `review-and-publish`. Captured skill and XOR router prompts use the current delivery commands. `graph_process_steps` history keeps the old names.

## Choices made for review (headless; recommended direction taken)

Each came from `scratch/concept-review.html`'s questions. Public command names can't be quietly reversed once docs and other repositories' Graphs follow them — `ship-review` confirms these before delivery.

| # | Taken | Passed over, and why |
|---|---|---|
| A | No `pr` group; `lf publish`, `lf submit`, `lf land` top-level (they already resolve today, and Skills already say `lf land` / `lf submit`) | Keep `lf pr` with three verbs: smaller diff, but two spellings per verb and a group named for a domain handed to `gh` — contradicts direction 3 |
| B | Bare `lf land` watches and repairs until merged; `lf land --no-wait` arms and returns. Builtin `deliver`/`quick` Graphs change `cmd: land --wait-and-fix` → `cmd: land` | Bare arms and returns: with reconcile gone a bare landing is observed by nothing, and the command people type would be the half-delivery |
| C | No `--draft`; protocol change stays removals-only | `lf publish --draft`: no Skill, Graph or Desktop view creates drafts; the flag silently does nothing on a ready PR; it was the only shape change on the wire |
| D | Remove `pr.publish`/`pr.submit`/`pr.land` (pass 4, concept review finding 2) | Keep under `pr.*` names, or rename: no sender exists; adding an operation named for delivery when Desktop gets a Land button is the cheap direction |
| F | Rewrite stored `land --wait-and-fix` steps in this Task's migration (concept review finding 1) | Hidden no-op `--wait-and-fix`: also covers Graph files off this Machine, but keeps a second spelling with no removal date and reverses target 1. Leave it: 41 open Tasks here stop at landing with a Clap error and `command_merges` stops seeing their landing step |
| E | Delete `lf pr reconcile`; `lf task complete` reads fresh | Keep for cron settlement: nothing schedules it |

Cost of B: a repository Graph *file* spelling `land --wait-and-fix` fails until hand-edited (none on this Machine). A read of `~/.lf/loopflow.db` on 2026-12-03 found 587 captured Graphs with the old landing command. Two more mention the flag in captured skill text. The one stored `{"command":"pr","args":["land"]}` Graph belongs to completed LOO-1068. Older lf running during the upgrade reads the rewritten step as bare `land`, which there arms auto-merge and returns.

## Local build order

This checkout is shallow. Append the 20 first-parent additions from
`cc78015581..origin/main` to the 29 packaged slugs in
`rust/loopflow-storage/migration-order.txt` and pass the file as
`LOOPFLOW_MIGRATION_ORDER`.

## Absent and error states

- `lf pr …`, `lf arm`, `lf land --wait-and-fix`, `lf publish --draft`, `lf repo people`: Clap exit 2.
- Removed wire kinds: existing `error { code: "invalid", data: { kind } }`.
- `lf task complete` with GitHub unreachable: `Fresh` records `Observation::Degraded` and refuses with GitHub's reason (fail-closed).
- `lf land` interrupted (Ctrl-C): GitHub keeps exact-head auto-merge armed.
- `github_people` stays in `sqlite_master` and `revisions::UNWATCHED` until its contract migration after `STAGING_DAYS`; `leaving_guard` rejects SQL naming it.

## Passes

Pass 1 — `7a174c7d51` reads GitHub fresh on Task completion, removes repository reconciliation and the arm-only Graph hold, and starts wire revision 12. The 21 focused Rust checks passed, including CLI completion, arm-only Graph exit, interrupted landing recovery, and schema equality.

Pass 2 — `2565cd0887` promotes all three verbs, makes `land` watch by default, retires the remaining wrappers and marks `github_people` leaving. Rust and Swift retain the three delivery operation fields at revision 12.

Pass 3 — `2565cd0887` updates the builtin skills, docs, website and runbooks. CI repair uses `lf land --no-wait` inside the existing watcher.

The focused runs passed 123 Rust and 40 Swift tests, including CLI help and
removed spellings, exact-head repair through Graph completion, stack publication,
Task completion after a manual merge, draft promotion retry, and the wire
refusals for all eight retired operations. Migration validation, the schema
page, architecture coverage, portable architecture HTML, and matching README
and docs introductions passed. Hosted CI owns the full matrix.

Pass 4 answered the review at `9b2e937d4a`: stale stored landing steps and the three unsent delivery operations.

Pass 4 — `aa0694b259` upgrades the captured command and its saved position, removes the three unused delivery operations and landing heartbeat, and documents `--local` and `--strict` in landing help.

The released-schema fixture finds the upgraded `land` step with the live CLI
parser. A single scan of 10,000 Graph rows at about 40 KB each took 0.23 s in
an in-memory SQLite fixture. Wave defaults select a Graph by name. The live
protocol fixture rejects all eleven removed kinds, and the regenerated schema
keeps the surviving operation arms identical. The 54 focused Rust tests, 28
Swift tests, migration validation, schema page, and architecture checks passed.
CI runs the full matrix.

Pass 5 — `a4927bb937` moves delivery under `wt`, keeps the short forms, renames the publication skill, migrates captured Graphs, and removes local landing.

The focused Rust runs covered command ownership, short invocations, captured
delivery steps, pause and resume, manual merge preparation, watched landing
through Graph completion, scratch cleanup, documented commands, and prompt
snapshots. An isolated checkout exercised both commit spellings and produced
the same sync plan for both spellings. Migration validation, schema and
architecture checks passed. The one-time migration rewrote 1,000 of 10,000
synthetic Graphs of about 40 KB each in 3.3 seconds in memory. CI runs the
full matrix.

Pass 6 migrates captured prompts and restores delivery discovery in root help. The landing fixture uses `--worktree` from another checkout, so shared submit and land help names the flag. PR #2084 lists the 13 Graph files to update after installation.

The full one-time migration took 4.22 seconds in memory for a read-only copy
of 892 captured Graphs, and 42.47 seconds for 10,000 Graphs of 30–50 KB sampled
from that copy. The results parsed as JSON and contained no retired delivery
spellings in the prompts. The query scans `task_graphs` once for the prompt
rewrite and materializes the changed prompt paths for each matching Graph.

The stacked checkout at `74bd5971bb` predates `remove_blob_tokens.sql` on
`origin/main`. `check_migrations.py` refuses that mismatch. The validator's
schema and runtime SQL checks passed with the upstream migration supplied in
memory. The standard check runs after syncing to the updated stack parent.

## Review targets

Concept review at `ee56da92ed` (`scratch/concept-review.html`) found all four pass-6 targets met by running the branch build and the migration on a copy of the Machine's 892 stored Graphs (620 rewritten, 9.8 s wall; `lf pr` 605 → 0, `lf arm` 141 → 0, `pr-publish` 598 → 0). Earlier targets still hold: retired spellings exit 2, `lf wt --help` lists the five verbs first, `--no-wait` says nothing watches, no tree file outside tests and records names a retired spelling. No target remains for another pass.

Before landing: PR #2084 reports `CONFLICTING` against `main` (2026-12-03); the sync step resolves it.

## Deferred findings

Left alone:

- **Self-settling Tasks** (speculative): Graph landings already settle themselves; nobody waits on the rest.
- **Two Machines landing one PR / older lf sending removed ops**: not in the served setup; the "invalid kind" error suffices.
- **Install skew**: an older lf mid-upgrade reads the rewritten step as bare `land`, which there arms and returns, leaving auto-merge armed on the right head.
- **Retired spellings' error text** (`lf pr view` → "skill or graph not found"): a table of retired names is the compatibility layer this Task avoids.

- **Builtin skills captured by name, not copy** (concept review finding 2; asks to revisit "A Task Graph is fixed when taken up", the `task_graph_is_fixed` trigger): a captured Graph would hold a builtin by name and a repository or customized skill by copy, so an install upgrades prompts with commands. Separate Task; target 1 is the patch either way. Question 1 in `questions.md` for ship-review.
- **Fold `lf submit` into `lf publish`** (review question 2): 0 of 892 stored Graphs run it as a step. Separate Task if wanted; what the board shows for a submitted PR is untraced.
- **`lf wt pr` resolves to `prune`** by abbreviation: prune saves to `refs/lf/pruned/`, a surprise rather than a loss. Speculative.
- `engine::pr`, the `pr.land` Process label and `lf-pr-landing.lock` keep the PR noun; accurate, nobody types them.

From the review at `ee56da92ed` (below the bar; ship-review decides):

- **PR body's after-install list is short.** Add `manabot/.lf/flows/build.yaml` (`- pr-publish`), `{manabot,fantasia}/scripts/check_loopflow_workflows.py` (asserts the `pr-publish` and `land --wait-and-fix` step labels; fails after install, now `review-and-publish` and `land`), and `{manabot,fantasia}/{AGENTS,CLAUDE}.md:150` (`lf pr publish`). PR body edit only; no code. Keeping `pr-publish` as an alias was passed over: compatibility layer, and it wouldn't fix the landing label.
- **120 captured `ship-review` prompts keep `` `land --wait-and-fix` `` without the `lf` prefix** ("handles routine failures"). Descriptive, never run. One more row in the migration's phrase list closes it; harmless to leave.
- `-m`, `--title`, `--body`, `--json` on `submit`/`land` have no help text; `-m` names the commit `land` makes of uncommitted work, which help never says.
- `-w, --worktree` on `submit`/`land` duplicates root `--wt`; dropping it touches `LandOptions` and three `resolve_repos` calls. Unchecked whether `--wt` takes a path.
- The prompt rewrite is 44 lines of JSON-path SQL where `replace()` would do; it runs once and is tested.
- Question 2 traced: `lf submit` is the only way to record "a person merges this" (board shows "your move"); recommendation is keep it.

## Done when

- `lf wt --help` shows the delivery commands, with short forms still resolving; `lf pr` is unknown; `lf publish` makes a ready PR without a browser; `lf land` delivers (watch, repair, merge); `lf land --no-wait` arms and says nothing watches; `lf task complete <ID>` settles a hand-merged PR with no reconcile step.
- The 11 removed operations, stored Task Graphs migrated off `--wait-and-fix`, and every `lf pr …` spelling are gone across Rust, Swift, fixtures, Graphs, Skills and docs.
- `check_migrations.py`, `schema_page.py --check`, `check_architecture.py`, focused Rust suites and `ServerProtocolTests` pass.
