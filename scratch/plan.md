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
- Stored Task Graphs migrate off `pr-publish` and `land --wait-and-fix`: a Task keeps the `CapturedGraph` it took up (`task_graphs.graph`), so this Task's migration drops `--wait-and-fix` from captured `land` arguments and the corresponding saved positions (`land --wait-and-fix --title T` → `land --title T`). QA found that the exact-match first version left a captured `land --wait-and-fix --title …` failing three times and stopping for good. The captured `pr-publish` skill and its saved position become `review-and-publish`. `graph_process_steps` history keeps the old names.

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

Pass 6 (next) — migrate the prose inside captured prompts, put the delivery verbs back on the front help page, settle `-w`, and name the cross-repository Graph edits in the PR. It teaches whether pattern rewrites of captured text hold up, which feeds review question 1.

## Review targets

Concept review at `aecb5e880d` (`scratch/concept-review.html`): the seven earlier targets hold in the repository (retired spellings exit 2, bare `lf land` watches, hand-merged completion, `cmd: land` migrated, no `Waiting` outcome, schema removals only). It found the instruction inside captured skills was not migrated. Pass 6 must make these true:

1. **Captured prompts name live commands.** `retire_github_people_and_update_land_steps.sql` (`rust/loopflow-storage/src/migrations/`) also rewrites prose in every `task_graphs.graph` row, inside the existing trigger drop/restore: `lf pr publish` → `lf publish`, `lf pr open` → `lf publish`, `lf pr arm` → `lf land --no-wait`, `lf pr checks` → `gh pr checks`, `lf land --wait-and-fix` → `lf land`. Read-only on 2026-12-03: 605 rows match; all 48 open Tasks hold a `pr-publish` prompt saying `lf pr publish`; 30 `ship-review` and 4 `gate` captures say `lf land --wait-and-fix`. A released-schema fixture row whose captured prompt says `lf pr publish` reads back `lf publish`, and the Graph JSON still parses. Check the replacements read sensibly in the builtin texts they hit (e.g. no `lf publish --draft` left behind).
2. **Root help names the delivery verbs.** `lf --help` shows a Deliver block beside Run (`lf commit · lf sync`, `lf publish`, `lf submit · lf land`) and the elision example reads `lf land → lf wt land`. `lf list`'s COMMAND section gets the same if it shares the source. A `cli_discovery` test fails if the block disappears.
3. **`-w, --worktree` on `submit`/`land`** is deleted if nothing in the tree passes it, else given a help line.
4. **The PR body names the post-merge step**: once this lf installs, edit `- pr-publish` → `- review-and-publish` in `manabot/.lf/graphs/{academy,coverage,engine-performance,experiment,experiment-performance,ml-research}.yaml` and the same six in `fantasia/.lf/graphs/` plus `fantasia/.lf/flows/build.yaml` (hand edits in those repositories; no loopflow code migrates them).

Earlier targets a later review re-checks: retired spellings exit 2 and `lf wt --help` lists the five verbs; `lf land --no-wait` says nothing watches; `server_schema.json` differs only by the eleven removals and `REVISION`.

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

## Done when

- `lf wt --help` shows the delivery commands, with short forms still resolving; `lf pr` is unknown; `lf publish` makes a ready PR without a browser; `lf land` delivers (watch, repair, merge); `lf land --no-wait` arms and says nothing watches; `lf task complete <ID>` settles a hand-merged PR with no reconcile step.
- The 11 removed operations, stored Task Graphs migrated off `--wait-and-fix`, and every `lf pr …` spelling are gone across Rust, Swift, fixtures, Graphs, Skills and docs.
- `check_migrations.py`, `schema_page.py --check`, `check_architecture.py`, focused Rust suites and `ServerProtocolTests` pass.
