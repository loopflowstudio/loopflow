# Plan: Catch migrations that strand live Session capture readers

Builds on `.lf/scratch/session-capture-migration.md` for Task `a56a9f`.

## Outcome & demo

A candidate migration can no longer silently strand older live Chats by moving, deleting, duplicating, or renumbering current capture rows while the old table and column shapes survive. `scripts/check_migrations.py` replays `origin/main`, seeds one admitted Session with one current capture at a known `(receipt_key, seq)`, and runs the supported reader's ownership lookup. It does this on every run that has `origin/main`, and again after each candidate migration. The lookup must resolve the same `(session_id, seq)` each time.

Headless acceptance demo:

```bash
uv run --managed-python python scripts/check_migrations.py && uv run pytest python/tests/test_check_migrations.py
```

1. On this branch (no unmerged migration) the gate prints that the supported capture lookup resolves on `origin/main`'s schema. That is the real canonical triggers accepting the seed, proven on every CI run.
2. Synthetic tests pass an additive change, a preserving expand, an equivalent view projection, and an aged contract that repins the lookup. They reject a December-shape move, and a missing, duplicate, changed-owner, changed-sequence, or broken-`current_capture` result, each with the migration and the lookup named.
3. Once, for the PR description: a scratch script replays real history to just before `single_writer_run_session_steer_move.sql`, seeds a `kind='captured'` row in `session_events`, applies the committed migration, and shows `_compare` clean, the pre-December lookup returning no row, and the `session_inputs` lookup returning the seeded pair. Measured during plan review on SQLite 3.50.4: old lookup `[]`, new lookup `(session_…, 42, session_…, 42)`, `drops=[]`, `breaks=[]`.

## Model

One concept, one value:

```python
@dataclass(frozen=True)
class CaptureLookup:
    name: str        # what a failure message calls it
    seed_sql: str    # inserts the Session, its capture, and current_capture
    query: str       # returns (c.session_id, c.seq, s.id, s.current_capture) for ?1

SUPPORTED_CAPTURE_LOOKUP = CaptureLookup("session_inputs by receipt_key", …)
```

- `SUPPORTED_CAPTURE_LOOKUP` is the query a released `lf` runs today (`session_for_artifact` in `rust/loopflow-storage/src/sqlite/sessions.rs`). It is the only lookup in the script. The pre-December `session_events WHERE kind='captured'` lookup lives in the test file, where the December-shape case uses it.
- Probe IDs are module constants accepted by the `canonical_*` triggers: `session_0123456789abcdef0123456789abcdef`, `migration-probe-capture`, `42`.
- The query uses `LEFT JOIN agent_sessions s ON s.id = c.session_id` so each failure has an exact message naming the migration and the lookup: 0 rows (missing owner), >1 rows (duplicate owner), wrong `(session_id, seq)` (changed owner or sequence), `s.id` NULL or `s.current_capture` wrong (broken pointer), `sqlite3.Error` (the lookup no longer runs).
- **No retirement rule and no skip-on-missing-relation.** The contract that drops the relation the lookup reads repins `SUPPORTED_CAPTURE_LOOKUP` to the reader that replaced it, in the same diff. `_check_contract` already decides whether that drop is allowed (aged expand, `-- leaving:` mark, `-- exports:`). After a repin the seed writes the new relation, which the expand step created 30 days earlier, so the probe never goes dark. A drop without a repin fails as "the lookup no longer runs".
- The probe runs when `before` has an `agent_sessions` table. A store with Sessions that cannot take the seed or resolve the lookup fails, naming the lookup. Toy schemas with no `agent_sessions` have no Session to strand and skip.
- This gate checks the older reader. The branch's own new reader is checked by its Rust migration test in `migration_runner.rs` (`session_inputs_take_the_captures_and_keep_every_reference_to_them` is the December one, which asserted only the new reader).

## Affected surfaces

- `scripts/check_migrations.py`
  - `_apply` applies the way the production runner does (`_migration_transaction` in `migration_runner.rs`): `conn.commit()`, `PRAGMA foreign_keys = OFF`, run the SQL, then fail on any `PRAGMA foreign_key_check` row. This is the one place, for every replay. Verified in plan review: the replay connection has `foreign_keys = 1` (set by `0.12.4.001_release.sql`), and the December table rebuild fails with `FOREIGN KEY constraint failed` on a seeded store unless it is turned off first. SQLite ignores the pragma inside Python's implicit DML transaction, hence the commit.
  - `main()` builds the catalog and replays whenever `origin/main` is available, not only when there are unmerged slugs (measured 2.2s). `_check_staging` seeds once after the replay, verifies the lookup, then for each candidate: apply, `_compare`, `_check_contract`, verify the lookup again.
  - Module docstring gains one bullet for the rule.
  - No new CLI flag.
- `python/tests/test_check_migrations.py` (shallow `python-test` CI, self-contained temp repos): the cases in Pass 2.
- Docs (edited in place before implementation):
  - `rust/loopflow-storage/src/MIGRATIONS.md`: documents `--managed-python` for the always-on `origin/main` replay, the `capture lookup ok: session_inputs by receipt_key` / failure output contract, and expand/contract repin rules for `SUPPORTED_CAPTURE_LOOKUP`.
  - `scripts/README.md`: updates the `scripts/check_migrations.py` summary line.
- `.github/workflows/ci.yml`: unchanged. `migration-check` already runs the script with `origin/main` and managed Python.
- Unchanged consumers, to confirm still pass: `scripts/schema_page.py --check`, `scripts/due_removals.py`, `scripts/model_size.py` (they read schema from `Catalog.replay()`, which stays unseeded), `scripts/check_architecture.py`, `scripts/check_repo_rules.py`.

## Boundaries & security

- **Latency:** `migration-check` gains the replay on branches without a migration, about 2s inside a 10-minute budget.
- **SQLite version:** needs the managed Python (3.50.4, `RAISE` expressions), as today.
- **Security and privacy:** local in-memory SQLite replay of repository SQL, stdlib only. No network, credentials, or untrusted input.

## What goes

- Nothing is deleted. Compared with the first draft of this plan, `CaptureSeed`, `CaptureLookup.relation`/`.columns`, `retired_by(drops)`, `--verify-capture-probe`, and the per-run real-history December replay are not built.
- **Exclusions:** `single_writer_run_session_steer_move.sql` stays immutable. The runtime wake fix (Work `830d83`), live promotion rehearsal, and broader schema comparison (relaxing `_compare` for table-to-view swaps, seeding other row kinds) are out of scope.

## Passes

### Pass 1: The probe in `scripts/check_migrations.py`

- Add `CaptureLookup`, `SUPPORTED_CAPTURE_LOOKUP`, the probe ID constants, and one `_verify_capture(conn, lookup, migration)` that fails with the migration and lookup named.
- Move runner-faithful foreign-key handling into `_apply`.
- Replay and probe on every run with `origin/main`; probe after each candidate in `_check_staging`.
- Run `uv run --managed-python python scripts/check_migrations.py` on the real repo and keep the 31 existing tests green.
- Rerun the one-off real-history December script from `.lf/scratch/` and keep its output for the PR description. Do not commit the script.

### Pass 2: Regression tests

In `python/tests/test_check_migrations.py`, on temp repos whose `origin/main` carries toy `agent_sessions` and `session_inputs` tables with the seed's columns:

- December-shape cutover (a `session_events` table keeps its columns while `kind='captured'` rows move out): `_compare` is clean and the pre-December lookup fails with the migration and lookup named.
- An unrelated additive migration passes end to end through the CLI.
- A preserving expand (adds `session_captures`, copies rows, keeps `session_inputs`, marks `-- leaving: session_inputs LOO-1`) passes.
- `session_inputs` replaced by an equivalent readable view passes `_verify_capture` (called directly, since `_compare` still wants a contract for a table drop).
- Missing owner, duplicate owner, changed `session_id`, changed `seq`, and broken `current_capture` each fail with the migration and lookup named.
- Dropping `session_inputs`: fails when unaged, unmarked, or missing `-- exports:` (from `_check_contract`); fails when aged and valid but the lookup still reads `session_inputs`; passes when aged and valid and the lookup is repinned to `session_captures`. An aged unrelated contract that empties `session_inputs` fails.
- `origin/main` with `agent_sessions` but a seed the schema rejects fails, naming the lookup.

Then run `uv run python scripts/check_repo_rules.py`, `uv run --managed-python python scripts/check_architecture.py`, and `uv run python scripts/schema_page.py --check`.

## Deferred findings

- The pin is a hand copy of Rust SQL. About ten statements in `sqlite/sessions.rs` read captures by `receipt_key`; a reader change with no migration leaves the pin stale. A derived form would keep the lookup in one `.sql` file that Rust includes and the gate reads from every `origin/main` version of the last `STAGING_DAYS`. That removes the pin and the repin. It touches Rust and fits LOO-1264. Separate outcome, about a day.
- The probe covers capture ownership only. `started` and `observed` rows that move while shapes survive are the same class of miss and stay uncovered.
