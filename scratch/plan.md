# Delete `scripts/rekey_linear_tasks.py`

## User-visible outcome

`scripts/rekey_linear_tasks.py` and its doc references are gone. Contributors reading `release/unreleased/DECISIONS.md` and `docs/dev/planning.md` see only the live hub-sync migration steps and Task identity model, without instructions for a one-off stopped-store rekey that already completed on both Machines on 2026-12-03 (laptop: 533 IDs rewritten, dry run 0; mini: 0).

**Done when:**
- `scripts/rekey_linear_tasks.py` is absent from the repository.
- No documentation, script, test, or workflow references `rekey_linear_tasks` or the stopped-store Linear Task rekey cutover.
- `release/unreleased/DECISIONS.md` keeps the remaining hub-sync upgrade steps cleanly numbered (1–3).
- Affected verification suites (`architecture`, `python`, `website`) pass.

## What goes

Everything introduced solely for the one-off rekey in `fbe3d74cba` (PR #2076, LOO-1187):

- `scripts/rekey_linear_tasks.py` — deleted (238 lines). Verified by `git grep` and inspecting `fbe3d74cba` that no Python test, Rust/Swift test, CI workflow, or `scripts/README.md` entry references it.
- `release/unreleased/DECISIONS.md` — remove step 2 (the laptop/mini stopped-store rekey commands) and renumber steps 3–4 to 2–3.
- `docs/dev/planning.md` — remove the sentence `"The stopped-store cutover rekeys older mappings."` under Task/Project identity.

**What survives:**
- Remaining hub migration steps in `release/unreleased/DECISIONS.md` (exchanging Git refs before upgrade, comparing `lf config repo` IDs before pairing, running `lf machine hub`, and deleting obsolete `refs/loopflow/plan/*` and `refs/loopflow/plan-seen/*` refs).
- `docs/dev/planning.md` statement that a Linear Task uses the issue UUID on every Machine and an Asana Task keeps its Task ID.

## Affected surfaces and consumers

- `scripts/` — script removed; `scripts/test.py` maps `scripts/*.py` changes to the `python` suite.
- `release/unreleased/DECISIONS.md` — read by `lf release notes` / `release-run` when cutting the next release.
- `docs/dev/planning.md` — developer architecture doc served by `website/` and checked by `scripts/check_architecture.py` (`docs/` triggers the `website` suite; `scripts/render_architecture_html.py` only renders `dev/index` and is unaffected).

## Exclusions

- SQLite tables and columns marked `-- leaving: ... LOO-1187` in `rust/loopflow-storage/src/migrations/work_plan_carrier.sql` (`plan_refs`, `plan_stamps`, `plan_carriers.sent_seq`, `plan_carriers.scope`, `tracker_actions.conflict_json`). Those follow staged schema removal via `scripts/due_removals.py` after `STAGING_DAYS`.
- Unrelated `cutover` references in `docs/dev/reference-cutover.md` and `settings_authority.sql`.

## Acceptance check (demo)

Run from the repository root:

```bash
test ! -e scripts/rekey_linear_tasks.py \
  && ! git grep -n -E 'rekey_linear_tasks|stopped-store' \
  && uv run python scripts/check_architecture.py \
  && uv run python scripts/test.py --reuse-passing
```

Expected result: exits 0; `scripts/rekey_linear_tasks.py` does not exist, `git grep` finds zero matches, `check_architecture.py` reports all 7 checks passing, and the affected suites (`architecture`, `python`, `website`) pass.

## Passes

1. **Remove script and doc references, verify affected suites** — Already committed on this branch as `ef870866ea` (`scripts/rekey_linear_tasks.py` deleted, `release/unreleased/DECISIONS.md` and `docs/dev/planning.md` updated). `uv run python scripts/check_architecture.py` passed during kickoff. Remaining work in `build`: verify no leftover references or stale edits, and confirm the affected `architecture`, `python`, and `website` suites pass.
