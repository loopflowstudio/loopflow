# Plan: Replay `ALTER COLUMN … DROP NOT NULL` on SQLite < 3.53 in the migration & architecture checks

## Outcome & demo

`uv run python scripts/check_architecture.py` (and every migration-replaying script backed by `scripts/check_migrations.py`) replays the full migration history cleanly on local Python builds linking SQLite `< 3.53.0` (verified on SQLite `3.50.4` in cached `uv` Pythons; `3.51.0` is covered by the same version gate) as well as on CI's SQLite `>= 3.53.0` managed Python, without modifying immutable merged migrations.

**Headless acceptance check:**

```bash
uv run python -c "import sqlite3; print(sqlite3.sqlite_version)" && \
uv run python scripts/check_architecture.py && \
uv run pytest python/tests/test_architecture.py python/tests/test_check_migrations.py
```

On this checkout (`uv` Python 3.14.2 / SQLite `3.50.4`), `scripts/check_architecture.py` exits `0` with `Zero unexplained owners, mirrors, shims, or stale vocabulary.` and all architecture/migration tests pass, including the fallback path with `sqlite3.sqlite_version_info` patched to `(3, 51, 0)`.

This checkout is a shallow clone, so `scripts/check_migrations.py` itself stops at `migration order requires full history` before any replay; CI covers the full-history gate.

## Root cause & probe findings

- Commit `12a89269` (`#2273`) merged `rust/loopflow-storage/src/migrations/nullable_issue_identifier.sql` onto `origin/main` (immutable history). It executes:
  ```sql
  ALTER TABLE tasks ALTER COLUMN issue_identifier DROP NOT NULL;
  ALTER TABLE tracker_items ALTER COLUMN identifier DROP NOT NULL;
  ALTER TABLE pm_items ALTER COLUMN identifier DROP NOT NULL;
  ```
- Rust bundles SQLite `3.53.2` (`libsqlite3-sys 0.38.2`), and CI's `setup-uv` downloads a recent managed Python linking SQLite `>= 3.53` (where `ALTER COLUMN ... DROP/SET NOT NULL` was added). Local developer machines commonly run cached `uv` Pythons (`3.10.19`–`3.14.2` link SQLite `3.50.4`) or local Python `3.51.0` builds, which reject `ALTER COLUMN` with `near "ALTER": syntax error`. (Note: the brief's parenthetical about CI running an older SQLite is inverted; CI runs `>= 3.53` via `--managed-python` / `UV_PYTHON_PREFERENCE: only-managed`.)
- **Probes run and rejected approaches:**
  1. *Stripping `ALTER COLUMN ... DROP NOT NULL`* fails immediately on `nullable_issue_identifier.sql` with `NOT NULL constraint failed: tasks.issue_identifier` because earlier migrations seed `tasks` rows and the migration immediately runs `UPDATE tasks SET issue_identifier=NULL ...`.
  2. *Editing `sqlite_master` via `PRAGMA writable_schema = ON`* fails on defensive SQLite builds (`SQLITE_DBCONFIG_DEFENSIVE`, e.g., Apple's SQLite `3.51.0`) with `table sqlite_master may not be modified`.
  3. *Pinning Python or adding `pysqlite3-binary`* breaks the stdlib-only rule for `scripts/check_migrations.py` and does not prevent local `uv` caches with SQLite `3.50.4`/`3.51.0` from failing.
  4. *Standard SQLite table rebuild* (`CREATE TABLE __lf_alter_<table>` with rewritten column DDL, `INSERT INTO ... SELECT ...` of non-generated columns, `DROP TABLE`, `ALTER TABLE ... RENAME TO`, and restoring saved indexes/triggers under `PRAGMA foreign_keys = OFF` and `PRAGMA legacy_alter_table = ON`) replayed all 185 migrations on SQLite `3.50.4` with an **identical** schema snapshot SHA-256 (`0f9573ef720e0d98`: 137 tables, 8 views, 227 indexes, 518 triggers, 0 foreign-key errors, `PRAGMA quick_check == ok`) to native SQLite `3.54.1`.
  5. *SQLite 3.54.1 grammar probe*: SQLite accepts `ALTER TABLE <table> ALTER [COLUMN] <col> (DROP|SET) NOT NULL`, treats `DROP NOT NULL` on an already-nullable column as a no-op, preserves `CHECK (<col> IS NOT NULL)`, raises `no such column` for unknown columns, and rejects `SET DEFAULT`/`DROP DEFAULT`/`TYPE`.
  6. *Narrow shim (concept review, `.lf/scratch/narrow_probe.py`)*: matching only whole-line `ALTER TABLE <table> ALTER COLUMN <column> DROP NOT NULL;`, running the SQL between matches through `executescript`, and rebuilding by **renaming the old table away first** (`RENAME TO __replay_old` → run the stored `CREATE TABLE` text with that one column's `NOT NULL` removed → copy non-generated columns → `DROP` old → re-run the saved index and trigger SQL) is about 35 lines. Over the full history it gives one schema digest (`4ce7095ead6b1bdb`, 890 objects, whitespace-normalised SQL plus `PRAGMA table_xinfo`, `quick_check == ok`, 0 foreign-key errors) on SQLite `3.50.4` (shim), `3.54.1` (native) and `3.54.1` (shim forced). Renaming first means the `CREATE TABLE` header and any `WITHOUT ROWID` / `STRICT` tail are reused untouched.

## Model

The store's engine is the SQLite that Rust bundles (`3.53.2`). A Python replay is a second engine standing in for it. Native replay on SQLite `>= 3.53` stays the reference; the fallback covers exactly the syntax history uses that older SQLite lacks, and a parity test on `>= 3.53` pins fallback == native over the real migrations. Syntax the fallback does not know reaches SQLite and fails there, with the migration name and SQLite version in the message — the fallback never grows ahead of the migrations.

## Noun inventory

| Noun | Disposition | Reason / target |
| --- | --- | --- |
| `scripts/check_migrations.py::execute_migration_sql` | survives (new public helper) | The one way either script runs migration SQL. `conn.executescript(sql)` on SQLite `>= 3.53`; below it, splits at whole-line `ALTER TABLE <t> ALTER COLUMN <c> DROP NOT NULL;` and rebuilds those tables. |
| `_execute_migration_sql_compat` | collapsed | No second entry point. One private `_drop_not_null(conn, table, column)` holds the rebuild; tests reach the fallback by patching `sqlite3.sqlite_version_info`. |
| General `ALTER COLUMN` emulator (statement lexer, `sqlite3.complete_statement`, `SET NOT NULL`, optional `COLUMN`, quoted identifiers, `main.` qualifier, `ON CONFLICT` / `CONSTRAINT <name>` handling, pragma save/restore) | deleted before it was written | History holds three statements, all one shape. Each extra form is behaviour no migration uses and a place the fallback can disagree with SQLite. |
| `scripts/check_migrations.py::_apply` | survives | Adds the migration name and SQLite version to a failure for `Catalog.replay()` and `_check_staging()`. |
| `scripts/check_architecture.py::_discover_tables` | survives (reshaped) | Calls `execute_migration_sql`; a failure names the migration and SQLite version instead of a bare `near "ALTER": syntax error`. |
| "Replay needs SQLite >= 3.53" comments (`.github/workflows/ci.yml`, `scripts/due_removals.py`) | reworded | False once the fallback lands. Managed Python stays; the comment says why: native replay is the reference, and released migrations need `>= 3.48`. |
| `PRAGMA writable_schema` rewrite | deleted (never added) | Rejected by probe 2. |

No migration files or SQLite schema changes are part of this task.

## Source of truth & affected surfaces

- **Executor:** `scripts/check_migrations.py::execute_migration_sql(conn, sql)`; stdlib only; raises `sqlite3.Error`.
- **Consumers:** `check_architecture.py::_discover_tables`; `check_migrations.py::_apply` (and through `Catalog.replay()`: `schema_page.py`, `due_removals.py`, `model_size.py`).
- **Connections:** every replay connection is a fresh `:memory:` database the script itself opened, with `legacy_alter_table` explicitly disabled. Replay starts with modern rename semantics. The rebuild restores foreign_keys to its previous value.
- **Failure states:**
  - Unknown table or column in a matched statement raises `sqlite3.OperationalError` (`no such table` / `no such column`).
  - Any other `ALTER COLUMN` form on SQLite `< 3.53` is not matched, reaches SQLite, and fails with the migration name and SQLite version. That message is the signal to extend the fallback or move the interpreter.
- **CI workflows:** flags unchanged; only the 3.53 comment is reworded.

## Boundaries

- The match is line-anchored (`^…;$`, `re.MULTILINE`). `ALTER` cannot appear inside a trigger body, so a matched line is a statement unless it sits inside a multi-line string or block comment; no migration does that, and a wrong split fails loudly on an incomplete statement.
- Column rewrite: scan the stored `CREATE TABLE` body at parenthesis depth 0, find the item whose first token is the column, remove its first `NOT NULL`. `CHECK (col IS NOT NULL)` sits at depth 1 and is untouched. A column already nullable is a no-op, as in SQLite.
- Copies only non-generated columns (`hidden == 0` in `PRAGMA table_xinfo`); re-runs the table's own index and trigger SQL. Views and other tables' triggers and foreign keys are untouched because the rename runs under `legacy_alter_table = ON` with `foreign_keys = OFF`.
- Security: repository-local SQL against throwaway in-memory databases; no review needed.

## What goes

- Raw `connection.executescript(sql)` in `_discover_tables`.
- Do **not** edit `rust/loopflow-storage/src/migrations/nullable_issue_identifier.sql` or `pyproject.toml`.

## Passes

Pass 1 complete in `145adcfc5f`. Architecture passed on 3.50.4, upstream 3.51.0 and 3.54.1. Apple 3.51.0 replayed all 185 migrations. Focused tests passed (122 plus the native parity test on 3.54.1). Full-history gate deferred to CI.

## Review targets

All five targets from the plan review are met at `145adcfc5f` (built concept review, pass 1): architecture check exits 0 on SQLite 3.50.4; one anchored pattern, no lexer; the parity test passed on uv Python 3.13.15 / SQLite 3.53.1; failures name migration and version; no stale 3.53 comment. No open targets.

## Deferred findings

- **Two replay loops and two orderings.** `check_architecture._ordered_migrations` + `_discover_tables` and `check_migrations.Catalog.ordered` + `replay` each order and apply the same files; the first tolerates a shallow clone, the second refuses one. This plan joins the executor only. Collapsing them is a separate outcome (roughly one pass: `_discover_tables` needs only table names, `Catalog` needs `origin/main` history).
- **Challenge to the brief: a floor instead of a fallback.** The alternative is no emulation: replay requires SQLite `>= 3.53`, and a failure says so with the fix command. It is five lines and keeps one engine, but every worktree's `.venv` on a Machine with an older `uv` (here `uv 0.9.22`, whose newest 3.14 links SQLite `3.50.4`) fails until someone updates `uv` and its Pythons — a Machine change a headless Run cannot make. The brief asks for the check to pass on old SQLite, so the fallback stays; the named failure message gives the floor option its useful half.
- **Note:** the fallback will need a new case each time a migration uses syntax newer than the local SQLite. That is intended: the failure names the migration and version, and the choice (extend or raise the interpreter) is made then.
- **Parity test may be skipped in CI.** The `python-test` job runs `uv sync` with no managed-Python preference; if it picks the runner's system Python (SQLite below 3.53), `test_rebuilt_schema_matches_native_migration_history` is skipped there and parity is checked only locally. Read the skip summary of the first CI run. If skipped: give that job managed Python (changes the interpreter for the whole suite) or accept parity as a local check.
- **Note:** `_drop_not_null` restores `foreign_keys` but always leaves `legacy_alter_table` OFF. Seven migrations turn it ON for a span; none has a `DROP NOT NULL` inside one. Saving and restoring it like `foreign_keys` is two lines if one ever does.
- **Note:** `_nullable` counts parentheses and commas in the stored `CREATE TABLE` text; a SQL comment holding either inside a table definition would misplace the column. Fails loudly or in the parity test; no table in history does this.

## Implementation findings

- The default-PRAGMA assumption failed. Foreign keys are on at nullable_issue_identifier.sql, enabled by an earlier migration. Preserve the setting and check it in the regression test.
- Target deletion of the rebuild and its dedicated tests on 2027-12-31 once the minimum SQLite for local replay reaches 3.53.
- Apple's 3.51.0 defaults legacy_alter_table to ON. Raw replay fails even earlier in 0.13.10.001_release.sql on ALTER TABLE "processes" RENAME COLUMN "id" TO "lfid". Starting replay with legacy_alter_table OFF passed all 185 migrations with quick_check ok and no FK errors. Both consumers now share connection setup.
- Upstream SQLite 3.51.0 was also exercised through a temporary dylib built from the 3510000 amalgamation with Homebrew Python 3.14.
