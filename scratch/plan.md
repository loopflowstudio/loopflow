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
- Server protocol: removals only. Drop `pr.request_review`, `pr.reviews`, `pr.checks`, `pr.abandon`, `pr.reconcile`, `pr.open`, `pr.arm`, `repo.people`. `pr.publish`, `pr.submit`, `pr.land` keep their names and fields (`pr.land` keeps `wait_and_fix`; the CLI sets it true unless `--no-wait`). `REVISION` 11 → 12, `MIN_REVISION` stays 10.

## Choices made for review (headless; recommended direction taken)

Each came from `scratch/concept-review.html`'s questions. Public command names can't be quietly reversed once docs and other repositories' Graphs follow them — `ship-review` confirms these before delivery.

| # | Taken | Passed over, and why |
|---|---|---|
| A | No `pr` group; `lf publish`, `lf submit`, `lf land` top-level (they already resolve today, and Skills already say `lf land` / `lf submit`) | Keep `lf pr` with three verbs: smaller diff, but two spellings per verb and a group named for a domain handed to `gh` — contradicts direction 3 |
| B | Bare `lf land` watches and repairs until merged; `lf land --no-wait` arms and returns. Builtin `deliver`/`quick` Graphs change `cmd: land --wait-and-fix` → `cmd: land` | Bare arms and returns: with reconcile gone a bare landing is observed by nothing, and the command people type would be the half-delivery |
| C | No `--draft`; protocol change stays removals-only | `lf publish --draft`: no Skill, Graph or Desktop view creates drafts; the flag silently does nothing on a ready PR; it was the only shape change on the wire |
| D | Wire ops keep `pr.*` names | Rename to match the CLI: nothing a person sees, and it turns removals into a shape change |
| E | Delete `lf pr reconcile`; `lf task complete` reads fresh | Keep for cron settlement: nothing schedules it |

Cost of B: any repository Graph spelling `land --wait-and-fix` fails until hand-edited (no compatibility alias; solo-dev rule). `--wait-and-fix` is removed from Clap, not kept as a no-op.

## Findings that shape the build

- **Arm-only output:** Once bare `lf land` watches, add “Run `lf land` to watch and repair CI.” to the exact-head receipt in `engine/pr.rs`.
- **Local build order:** This checkout is shallow. The packaged `rust/loopflow-storage/migration-order.txt` covers the storage extraction at `cc78015581`. Append later first-parent additions through the base and pass the resulting file as `LOOPFLOW_MIGRATION_ORDER`. The first pass verified 29 packaged and 20 later slugs at its base.
- **`ci-fix.md:46-58`** says `lf arm` and forbids `lf land`. Becomes `lf land --no-wait` and "don't run a waiting `lf land`; the landing that launched you watches."
- **`navigation::command_merges`** matches `("pr", land|arm)`; becomes root `land`. `ops/release.rs::release_land_options` keeps `wait_and_fix: false` (it is the `--no-wait` form internally).
- **Desktop:** `swift/Loopflow/Services/RegistryQuery.swift` builds argv `["pr", "land", …]` / `prArgv`; argv must drop the `pr` prefix and send `--no-wait` when `waitAndFix` is false. `BacklogViewTests.swift:288-289` fixtures spell `land --wait-and-fix`.

## Internal `gh` audit (unchanged from kickoff)

Cut: `git::{run_gh, gh_stdout, pr_exists, pr_create_draft}` (no callers); `ops::land::current_pr_url` (extra `gh pr view` per submit/land; `prepare_pr` already holds `pr.url`); `ops::mark_ready` re-export (private); `ops::pr::{_markdown_code, pr_exists_for_current_branch, auto_merge_enabled}` (inline); `engine::pr::{gh, gh_failed, exit_of}` once their callers go. Kept because they own state or multi-step invariants: `ops/{pr,land,pr_landing}.rs` landing state machine, `ops/abandon.rs` (`lf task abandon`), `ops/{wt,checkout}.rs` + `git/worktrees.rs`, `ops/release.rs`, `ops/ci.rs`, `provider_auth`, `machine/credentials.rs`, `install/published.rs`, `observe::github`, `ops/read_retry.rs`.

## Remaining cuts

- **Files:** `lf/commands/ops/review.rs`, `lf/commands/people.rs`, `ops/people.rs`, `ops/present.rs`, storage `people.rs` and `sqlite/github_people.rs`, `tests/pr_review_tests.rs`, `tests/wt_ci_logs_tests.rs`, `tests/fixtures/dto/repo_people.json`, server fixtures `{pr_request_review,pr_review_requested,pr_reviews,pr_reviews_report,pr_checks,pr_checks_report,pr_abandon,pr_abandoned,pr_open,pr_arm}.json`.
- **CLI:** Move `PrCommand::{Publish,Submit,Land}` to `Commands`. Delete `Commands::Pr`, `PrCommand`, `RepoCommand::People`, `pr_changes_work`, `pr_status`, `pr_checks`, `RunRef`, `parse_run_ref`, `is_numeric`, `print_failed_check_logs`, and `print_single_check_logs`. Publish loses draft/open. Land gains `--no-wait` and loses `--wait-and-fix`.
- **Wire:** Remove `Read::{RepoPeople,PrChecks,PrReviews}`, `Write::{PrOpen,PrArm,PrAbandon,PrRequestReview}`, and their Swift counterparts. Keep revision 12.
- **Engine/ops:** Delete `engine::pr::{Abandoned,ChecksState,Checks,ReviewRequested,Reviews,ReviewRequest,Review,ReviewAuthor,ReviewCommit,open,arm,abandon,checks,reviews,request_review,gh,gh_failed,exit_of}` and `ops::abandon::{AbandonOptions,abandon_branch}`. Retarget `notice_retained_task` coverage to `wt::delete_worktree`. Remove unused `gh` helpers from the audit above.
- **Must survive:** publish/submit/land, Task abandon and completion, repo CI and release, stack retargeting, exact-head CI repair, and ci-fix re-arming without a second watcher.

## Absent and error states

- `lf pr …`, `lf arm`, `lf land --wait-and-fix`, `lf publish --draft`, `lf repo people`: Clap exit 2.
- Removed wire kinds: existing `error { code: "invalid", data: { kind } }`.
- `lf task complete` with GitHub unreachable: `Fresh` records `Observation::Degraded` and refuses with GitHub's reason (fail-closed).
- `lf land` interrupted (Ctrl-C): auto-merge stays armed, as `--wait-and-fix` does today.
- `github_people` stays in `sqlite_master` and `revisions::UNWATCHED` until its contract migration after `STAGING_DAYS`; `leaving_guard` rejects SQL naming it.

## Passes

Pass 1 — `7a174c7d51` reads GitHub fresh on Task completion, removes repository reconciliation and the arm-only Graph hold, and starts wire revision 12. The 21 focused Rust checks passed, including CLI completion, arm-only Graph exit, interrupted landing recovery, and schema equality.

### Pass 2 — Top-level delivery verbs and remaining wrapper cuts

Move `Commands::{Publish,Submit,Land}` to the root, invert waiting with `--no-wait`, and delete the thin wrappers across layers. Stage `github_people` with `uv run python scripts/new_migration.py remove_github_people`. Update `command_merges`, builtin `deliver.yaml` and `quick.yaml`, Swift argv, and the remaining wire fixtures/schema. Migrate tests for the surviving delivery and Task behavior. The arm-only Graph test now lives in `land_tests::nonwaiting_land_returns_and_lets_its_graph_finish`. The CLI completion proof is `local_planning::stored_task_publishes_and_completes_after_verified_merge`.

Verify the migration, CLI parsing and discovery, exact-head repair, and server schema using focused checks. Run `ServerProtocolTests` with the remaining wire and argv changes. Swift sources parsed in pass 1.

### Pass 3 — Skills, dev docs, website, runbooks
User docs already written in place (see `## Docs written` below); verify no drift once Passes 1–2 settle. Builtin skills (`pr-publish`, `pr-submit`, `pr-land`, `ci-fix`, `repo_operate`, `repo_session`, `ship-decomposed`, `ship-review`) use `lf publish`/`lf submit`/`lf land` and `gh` for PR reads; add retired spellings (`lf pr `, `lf arm`, `--wait-and-fix`) to `builtin_skills_do_not_name_retired_child_controls`. Dev docs & website: `docs/dev/{delivery,reference,reference-runtime,reference-processes,reference-code}.md` (delivery.md:248-252 on bare landings), `rust/loopflow/src/server/README.md`, `website/home.html`, `website/main.py` (`llms.txt`), `website/tests/e2e/test_homepage.py`; also update `navigation.rs:545` shortcut example (`lf land → lf pr land` → `lf resume → lf session resume`) and `ops/task/pause.rs:344` (`Waiting at land --wait-and-fix` → `Waiting at land`). Repo files: `.lf/skills/hotfix.md`, `.lf/qa/{stacked-tasks,task-children,account-routing,auto}.md` (`lf pr open` → `lf publish`, `lf pr reconcile` → `lf task complete`). Regenerate `SCHEMA.md`.
Verify: `schema_page.py --check`, `check_architecture.py`, `cargo test -p loopflow-definitions --lib`, `cargo fmt --check`, `rg -n 'lf pr |pr reconcile|lf arm|wait-and-fix' -g '!scratch'` empty outside history (release notes, applied migrations stay).

## Docs written

Updated in place for review while implementation proceeds:

- `docs/ops.md` — delivery verbs (`lf publish`, `lf submit`, `lf land`, `lf land --no-wait`) with example output, `gh` handoff, `lf scratch clear` without the publish-vs-submit contrast, cron `lf pr reconcile` removed, reference links moved to `#lf-publish`/`#lf-submit`/`#lf-land`.
- `docs/agent-api.md` — `## Ship` updated to top-level verbs + `gh` for PR inspection/edits.
- `docs/getting-started.md` — `lf land` default and delivery verbs outside a Task.
- `docs/work.md` — `lf land`, `lf submit`, fresh GitHub read at `lf task complete` replacing `lf pr reconcile`.
- `docs/orchestration.md` — `cmd: land`, `Waiting at land: auto is off`.
- `docs/config.md` — `lf submit` and `lf land` scratch note.
- `docs/lf-reference.md` — `lf help land`, `lf resume → lf session resume` shortcut example, removed exit code `8` (`lf checks`).
- `docs/glossary.md` — `Land` definition.
- `README.md`, `docs/index.md` — `lf land` and `cmd: land`.
- `skills/loopflow/README.md`, `skills/loopflow/SKILL.md` — top-level delivery verbs.

## Review targets

The next concept review passes when:

1. `lf pr`, `lf pr publish`, `lf arm`, `lf land --wait-and-fix`, `lf publish --draft` all exit 2; `lf --help` lists `publish`, `submit`, `land`.
2. Bare `lf land` in a Task checkout watches until merge and runs ci-fix on a red head; `lf land --no-wait` prints that nothing is watching and returns; ci-fix re-arms with `--no-wait` without starting a second watcher (`land_tests.rs`).
3. A PR merged by hand completes with `lf task complete <ID>` on the first try (`work/pr_tests.rs`).
4. Builtin `deliver`/`quick` Graphs say `cmd: land` and their landing step is still recognized by `command_merges` (auto-off stop still fires).
5. No code path returns `SkillOutcome::Waiting` for a landing nobody watches; `pending_landing_at` and `pending_pr_landings` are gone.
6. `server_schema.json` differs from main only by removed operations and `REVISION`.
7. No skill, doc or runbook outside shipped history names `lf pr …`, `lf arm`, `lf pr reconcile` or `--wait-and-fix`; verbs are described by who merges, not by `scratch/`.

## Deferred findings

- **What `submit` is after LOO-1229** (concept review finding 4, recommended File Task): once scratch isn't committed, `publish` and `submit` differ by sync and by recorded merge intent (`PrMergeMode::User`, the board's "merge head abc123 on GitHub"). Whether `publish` should also sync is a separate outcome after LOO-1229 lands. `ship-review` decides whether to file it.
- **Self-settling Tasks** (speculative): a Task pending on a merge could settle when any read observes the merge. Graph landings already settle themselves; nobody waits on this.
- **Two Machines landing one PR / older lf sending removed ops**: not in the served setup; the "invalid kind" error suffices.

## Done when

- `lf --help` shows `publish`, `submit`, `land`; `lf pr` is unknown; `lf publish` makes a ready PR without a browser; `lf land` delivers (watch, repair, merge); `lf land --no-wait` arms and says nothing watches; `lf task complete <ID>` settles a hand-merged PR with no reconcile step.
- The 8 removed operations, the files and symbols under "Remaining cuts", and every `lf pr …` spelling are gone across Rust, Swift, fixtures, Graphs, Skills and docs.
- `check_migrations.py`, `schema_page.py --check`, `check_architecture.py`, focused Rust suites and `ServerProtocolTests` pass.
