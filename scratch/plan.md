# LOO-1225: Remove thin `gh` wrappers; delivery verbs replace `lf pr`

## Direction

Recorded on the Task (2026-12-03), quoted:

1. LOO-1229 is moving branch-added `scratch/` into `.git/info/exclude` plus cross-machine transport, "so guarding scratch/ doesn't require lf pr to wrap gh."
2. "Watching merge/CI, spawning ci-fix, and re-arming exact head (today's lf land --wait-and-fix) must stay, though the API shape can evolve."
3. "Be ruthless about which domains lf claims, and relatively completionist once a domain is claimed—so consider whether lf pr should shrink or go away in favor of delivery verbs over gh."

## Outcome

lf claims delivery, not the pull request. The `pr` group goes; three top-level verbs remain, and everything about the PR as an object is `gh`.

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
- Server protocol: removals only. Drop `pr.request_review`, `pr.reviews`, `pr.checks`, `pr.abandon`, `pr.reconcile`, `pr.open`, `pr.arm`, `repo.people`, and (pass 4) `pr.publish`, `pr.submit`, `pr.land`: nothing sends them — Desktop's `ServedWrite.prPublish/prSubmit/prLand` exist only in `ServerProtocolTests`, the CLI calls `engine::pr` in-process. `LandInput.wait_and_fix` takes the CLI's sense (`no_wait`). `REVISION` 11 → 12, `MIN_REVISION` stays 10. The `pr.land` Process label from `engine::pr::carry_land` / `launch::carry` is a Process name, not a wire kind, and stays.
- Stored Task Graphs migrate: a Task keeps the `CapturedGraph` it took up (`task_graphs.graph`), so this Task's migration rewrites `{"command":"land","args":["--wait-and-fix"]}` → `{"command":"land","args":[]}` and `step` `land --wait-and-fix` → `land`. `graph_process_steps` history keeps the old name.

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

Cost of B: a repository Graph *file* spelling `land --wait-and-fix` fails until hand-edited (none on this Machine). Stored Task Graphs are the real cost — 589 rows, 41 on open Tasks, read 2026-12-03 from `~/.lf/loopflow.db` — and F migrates them. The one stored `{"command":"pr","args":["land"]}` Graph belongs to LOO-1068, completed; not rewritten. Older lf running during the upgrade reads the rewritten step as bare `land`, which there arms and returns: ordinary install skew, auto-merge still armed on the right head.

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

Concept review at `9b2e937d4a` (`scratch/concept-review.html`): targets 1–7 met for new Tasks; target 4 fails for Tasks that took up their Graph before this branch (finding 1); the three remaining served delivery ops have no sender (finding 2); small leftovers (finding 3).

Pass 4 (next) — makes the branch safe to install and finishes the wire cut:
- Migration (`scripts/new_migration.py` prints the branch's existing one, beside the `github_people` leaving mark): the `UPDATE task_graphs` rewrite above, scoped `WHERE graph LIKE '%"args":["--wait-and-fix"]%'`. Fixture seeded from a released schema (`rust/loopflow-storage/tests/fixtures/migrations/`) with one stored `land --wait-and-fix` Graph and a Task standing at that step; assert after upgrade that `landing_step("land", command_merges)` finds it and `step == "land"`.
- Remove `pr.publish`, `pr.submit`, `pr.land` across Rust (`engine/pr.rs` `land`/`spell_land` if only the op used them, protocol, `server_schema.json`), Swift (`ServedWrite` cases, argv, encoders, `ServerProtocolTests`) and `tests/fixtures/dto/`; rename `LandInput.wait_and_fix` to the CLI's sense.
- Leftovers: `Finalize::AutoMerge` doc (`ops/land.rs:32`) names the watcher, not "later finite checks"; delete `heartbeat_pr_landing` (storage + execution wrapper, test-only callers); `lf land --help` gets one line each for `--local` (merge into main here, no push, no PR) and `--strict` (refuse uncommitted changes).
- Teaches: whether any other persisted argv (Wave defaults, `.lf` overrides in the store) spells a retired command.

## Review targets

The next concept review passes when:

1. `lf pr`, `lf pr publish`, `lf arm`, `lf land --wait-and-fix`, `lf publish --draft` all exit 2; `lf --help` lists `publish`, `submit`, `land`.
2. Bare `lf land` in a Task checkout watches until merge and runs ci-fix on a red head; `lf land --no-wait` prints that nothing is watching and returns; ci-fix re-arms with `--no-wait` without starting a second watcher (`land_tests.rs`).
3. A PR merged by hand completes with `lf task complete <ID>` on the first try (`work/pr_tests.rs`).
4. Builtin `deliver`/`quick` Graphs say `cmd: land` and their landing step is still recognized by `command_merges` (auto-off stop still fires) — for new Tasks and, after the migration, for a Task whose stored Graph said `land --wait-and-fix` (migration fixture test).
5. No code path returns `SkillOutcome::Waiting` for a landing nobody watches; `pending_landing_at` and `pending_pr_landings` are gone.
6. `server_schema.json` differs from main only by removed operations (now eleven, including `pr.publish`/`pr.submit`/`pr.land`) and `REVISION`; no Swift `ServedWrite` case or DTO fixture names them.
8. `Finalize::AutoMerge` doc names the `lf land` watcher; `heartbeat_pr_landing` is gone; `lf land --help` describes `--local` and `--strict`.
7. No skill, doc or runbook outside shipped history names `lf pr …`, `lf arm`, `lf pr reconcile` or `--wait-and-fix`; verbs are described by who merges, not by `scratch/`.

## Deferred findings

- **What `submit` is after LOO-1229** (concept review finding 4, recommended File Task): once scratch isn't committed, `publish` and `submit` differ by sync and by recorded merge intent (`PrMergeMode::User`, the board's "merge head abc123 on GitHub"). Whether `publish` should also sync is a separate outcome after LOO-1229 lands. `ship-review` decides whether to file it.
- **Self-settling Tasks** (speculative): a Task pending on a merge could settle when any read observes the merge. Graph landings already settle themselves; nobody waits on this.
- **Two Machines landing one PR / older lf sending removed ops**: not in the served setup; the "invalid kind" error suffices.
- **Retired spellings' error text** (`lf pr view` → "skill or graph not found"): points at definitions, not `gh`. An agent recovers via `lf --help`; a table of retired names is the compatibility layer this Task avoids. Left alone.

## Done when

- `lf --help` shows `publish`, `submit`, `land`; `lf pr` is unknown; `lf publish` makes a ready PR without a browser; `lf land` delivers (watch, repair, merge); `lf land --no-wait` arms and says nothing watches; `lf task complete <ID>` settles a hand-merged PR with no reconcile step.
- The 11 removed operations, stored Task Graphs migrated off `--wait-and-fix`, and every `lf pr …` spelling are gone across Rust, Swift, fixtures, Graphs, Skills and docs.
- `check_migrations.py`, `schema_page.py --check`, `check_architecture.py`, focused Rust suites and `ServerProtocolTests` pass.
