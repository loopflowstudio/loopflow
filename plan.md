# Plan: Fix SQLite < 3.53 `ALTER COLUMN` replay in migration & architecture checks

## Outcome & demo

`uv run python scripts/check_architecture.py` (and every migration-replaying script backed by `scripts/check_migrations.py`) replays the full migration history cleanly on local Python builds linking SQLite `< 3.53.0` (including SQLite `3.50.4` in cached `uv` Pythons and `3.51.0` in standard Python builds) as well as on CI's SQLite `>= 3.53.0` managed Python, without modifying immutable merged migrations.

**Headless acceptance check:**

```bash
uv run python -c "import sqlite3; print(sqlite3.sqlite_version)" && \
uv run python scripts/check_architecture.py && \
uv run pytest python/tests/test_architecture.py python/tests/test_check_migrations.py
```

On this checkout (`uv` Python 3.14.2 / SQLite `3.50.4`), `scripts/check_architecture.py` exits `0` with `Zero unexplained owners, mirrors, shims, or stale vocabulary.` and all architecture/migration tests pass, including explicit compatibility-path coverage when `sqlite3.sqlite_version_info` is `(3, 51, 0)`.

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

## Noun inventory

| Noun | Disposition | Reason / target |
| --- | --- | --- |
| `scripts/check_migrations.py::execute_migration_sql` | survives (new public helper) | Single stdlib-only migration SQL executor shared by `check_migrations.py` and `check_architecture.py`; delegates to `conn.executescript` on SQLite `>= 3.53.0` and emulates `ALTER TABLE ... ALTER [COLUMN] ... (DROP\|SET) NOT NULL` on older SQLite. |
| `scripts/check_migrations.py::_apply` | survives | Thin wrapper over `execute_migration_sql` adding migration-name `_fail` formatting for `Catalog.replay()` and `_check_staging()`. |
| `scripts/check_architecture.py::_discover_tables` | survives (reshaped) | Calls shared `execute_migration_sql` instead of duplicating raw `connection.executescript(sql)`. |
| `PRAGMA writable_schema` rewrite | deleted (never added) | Rejected by probe on `SQLITE_DBCONFIG_DEFENSIVE` SQLite builds (`3.51.0`). |
| Separate architecture-only SQL shim | collapsed | Collapsed into `check_migrations.execute_migration_sql` so `check_migrations.py`, `schema_page.py`, `due_removals.py`, `model_size.py`, and `check_architecture.py` all share one replay path. |

No migration files or SQLite schema changes are part of this task.

## Source of truth & affected surfaces

- **Canonical migration replay executor:** `scripts/check_migrations.py::execute_migration_sql(conn, sql)` (raising `sqlite3.Error` on SQL failure; stdlib-only).
- **Consumers (all covered by this single helper):**
  - `scripts/check_architecture.py` (`_discover_tables` imports `execute_migration_sql` alongside `replay_leaving_marks`; `check_repository` still catches `sqlite3.Error` into `Report.errors`).
  - `scripts/check_migrations.py` (`_apply` catches `sqlite3.Error` and calls `_fail`, preserving existing CLI diagnostics).
  - `scripts/schema_page.py`, `scripts/due_removals.py`, `scripts/model_size.py` (all call `check_migrations.Catalog.replay()`).
- **CI workflows (`.github/workflows/ci.yml`, `.github/workflows/architecture-drift.yml`):** Unchanged. Managed Python stays in place because earlier migrations still require SQLite `>= 3.48` (`RAISE(ABORT, expr)`), and CI continues exercising the native SQLite `>= 3.53` path while `pytest` explicitly exercises the `< 3.53` compat path.
- **Error / absent states:**
  - Unknown table or column in `ALTER TABLE ... ALTER [COLUMN] ... (DROP|SET) NOT NULL` raises `sqlite3.OperationalError`, matching native SQLite `3.53+`.
  - Non-`main` schema qualifiers or unsupported `ALTER COLUMN` clauses are not silently swallowed; they pass through or fail with `sqlite3.OperationalError`.
  - Failed rebuilds roll back their transaction and restore the connection's original `foreign_keys` and `legacy_alter_table` pragmas in `finally`.

## Boundaries & security

- **Latency / scale:** Fast path (`sqlite_version_info >= (3, 53, 0)` or no `ALTER ... (DROP|SET) NOT NULL` match in `sql`) invokes `conn.executescript(sql)` directly with zero per-statement overhead across the 184 other migrations. Table rebuild runs only for the matching statements on SQLite `< 3.53` against an in-memory DB (< 5 ms total).
- **Correctness boundaries:**
  - Statement splitting scans outside `--` comments, `/* ... */` comments, `'...'` / `"..."` / `` `...` `` / `[...]` tokens, and verifies boundaries with `sqlite3.complete_statement`, so `CREATE TRIGGER ... BEGIN ...; END;` bodies and `ALTER TABLE` text inside comments/strings are never misparsed.
  - DDL column rewriting splits top-level comma-separated items inside `CREATE TABLE (...)` up to the matching closing parenthesis (preserving trailing `WITHOUT ROWID` / `STRICT`), skips table constraints (`CONSTRAINT`/`PRIMARY`/`UNIQUE`/`CHECK`/`FOREIGN`), and removes/appends `NOT NULL` (with optional `CONSTRAINT <name>` and `ON CONFLICT <action>`) only in top-level spans outside `(...)`, strings, and comments—never corrupting `CHECK (col IS NOT NULL)` or `DEFAULT 'NOT NULL'`.
  - Copies only non-generated columns (`hidden == 0` in `PRAGMA table_xinfo`) and recreates all `index` and `trigger` definitions attached to the table.
  - Note: Apple's macOS system `/usr/bin/python3` (Python 3.9.6, lacking `tomllib`) also fails on an older migration (`0.13.10.001_release.sql`'s `RENAME COLUMN`) due to Apple's custom libsqlite3 build (`BUG_COMPATIBLE_20160819`); `check_architecture.py` already requires Python `>= 3.11` (`tomllib`) and `uv run`.
- **Security:** Operates solely on repository-local migration SQL against throwaway `:memory:` SQLite databases. No auth, secrets, network, or untrusted input; `lf security-review` is not needed.

## What goes

- Removes duplicated raw `connection.executescript(sql)` migration replay in `scripts/check_architecture.py::_discover_tables` (replaced with `execute_migration_sql` from `check_migrations`).
- Exclusions:
  - Do **not** edit `rust/loopflow-storage/src/migrations/nullable_issue_identifier.sql` (immutable merged migration on `origin/main`).
  - Do **not** edit `.github/workflows/ci.yml` or `pyproject.toml`.

## Passes

### Pass 1: Shared SQLite `< 3.53` `ALTER COLUMN` replay + tests

1. **Implement `execute_migration_sql` in `scripts/check_migrations.py`:**
   - Add `execute_migration_sql(conn: sqlite3.Connection, sql: str) -> None` and internal `_execute_migration_sql_compat(conn: sqlite3.Connection, sql: str) -> None`.
   - Implement lexical SQL statement splitting (respecting comments, quotes, and `sqlite3.complete_statement`), `ALTER TABLE [main.]<table> ALTER [COLUMN] <col> (DROP|SET) NOT NULL` matching, top-level `CREATE TABLE` column DDL rewriting, and transactional table rebuild preserving data, indexes, triggers, views, and pragmas.
   - Update `_apply()` in `scripts/check_migrations.py` to call `execute_migration_sql(conn, sql)`.
2. **Wire `scripts/check_architecture.py`:**
   - Import `execute_migration_sql` alongside `replay_leaving_marks` from `check_migrations`.
   - Call `execute_migration_sql(connection, sql)` in `_discover_tables()`.
3. **Add focused regression tests:**
   - `python/tests/test_check_migrations.py`: directly test `_execute_migration_sql_compat` (DROP/SET NOT NULL, optional `COLUMN`, quoted identifiers, idempotent DROP, missing table/column error, `CHECK (col IS NOT NULL)` and `DEFAULT 'NOT NULL'` preservation, `COLLATE NOCASE`, `ON CONFLICT`, `WITHOUT ROWID`, indexes/triggers/views/FKs, comments/strings/triggers containing `ALTER COLUMN` text, and schema parity against native `executescript` when running on SQLite `>= 3.53.0`).
   - `python/tests/test_architecture.py`: verify a migration containing `ALTER TABLE ... ALTER COLUMN ... DROP NOT NULL;` + `UPDATE ... SET ... = NULL;` passes `check_repository(repo)` both natively and with `sqlite3.sqlite_version_info` monkeypatched to `(3, 51, 0)`.
4. **Verify:**
   - Run `uv run python scripts/check_architecture.py` (SQLite `3.50.4`).
   - Run `/opt/homebrew/bin/python3.14 scripts/check_architecture.py` (SQLite `3.54.1`) if present.
   - Run `uv run pytest python/tests/test_architecture.py python/tests/test_check_migrations.py`.
   - Run `uv run ruff check scripts/check_migrations.py scripts/check_architecture.py python/tests/test_architecture.py python/tests/test_check_migrations.py`.
