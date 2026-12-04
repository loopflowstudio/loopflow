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
  && ! git grep -n -E 'rekey_linear_tasks|stopped-store' -- ':!scratch' \
  && uv run python scripts/check_architecture.py \
  && uv run python scripts/test.py --reuse-passing
```

Expected result: exits 0; `scripts/rekey_linear_tasks.py` does not exist, `git grep` finds zero matches outside `scratch/` (the plan names the script until `lf scratch clear` runs at submit), `check_architecture.py` reports all 7 checks passing, and the affected suites (`architecture`, `python`, `website`) pass.

## Decisions

- **Stores that never ran the rekey get no upgrade note** (marked for `ship-review`). Derived IDs (`TaskId::from_issue`) shipped in v0.14.0 (#1491, `d1973e5942`); #2076 changed only the held-issue arm, so a Linear issue already held no longer keeps its stored ID (`rust/loopflow-storage/src/sqlite/linear_events.rs:656-664`). The affected population is a store that connected Linear before v0.14.0 (mid-October 2026), still holds those Tasks, and never ran the rekey; there the derived ID meets the existing row on the UNIQUE `tasks.external_issue_id` (read from code, not run). Both known Machines are rekeyed; the laptop measures 0 of 1,953 UUID-linked Tasks differing. Chose (a), nothing, because the brief's "Done when" bars any doc reference to the script. Passed over: (b) one DECISIONS.md sentence pointing at `git show fbe3d74cba:scripts/rekey_linear_tasks.py`, which breaks that bar; (c) a Task to detect the mismatch; restoring "a held issue keeps its stored ID" for Linear, which brings back one issue under two IDs on two Machines. Open question in `scratch/questions.md`.
- Don't fold the rekey into a migration: it rewrote JSON in 24 tables with triggers dropped and needed every agent stopped, for a population that is zero today.

## Review targets

All met at `b2c3335957` plus this realign; no open target.

- Script absent; no `rekey_linear_tasks` or `stopped-store` reference outside `scratch/`; hub upgrade steps in `release/unreleased/DECISIONS.md` numbered 1–3.
- `docs/dev/planning.md` identity paragraph rewrapped to 80 columns after the sentence removal (concept-review finding, fixed in this realign). `check_architecture.py` passes all seven checks.
- The decision and question 1 state the v0.14.0 fact, not "v0.16.0 predates `from_issue`" (fixed in this realign).
- `scripts/test.py --list` selects `architecture`, `python`, `website`; full Python and website suites deferred to CI.

## Deferred findings

- Un-rekeyed Linear store: if any store outside the two Machines holds Linear Tasks imported before v0.14.0 and never rekeyed, a separate Task makes ingestion say so and name the fix instead of failing on the unique link. Reachable on no known store.
- `tasks.external_issue_id` is derivable for Linear rows now; Asana still needs it and many joins read it. Not worth a pass.

## Passes

1. `ef870866ea` removed the one-off script and its documentation references. Focused checks passed after sync.
2. Realign after concept review: rewrapped the `docs/dev/planning.md` paragraph and corrected the v0.14.0 identity fact in the record.
