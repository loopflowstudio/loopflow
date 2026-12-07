# Plan: Catch migrations that strand live Session capture readers

Builds on `.lf/scratch/session-capture-migration.md` for Task `a56a9f`.

## Outcome & demo

Candidate migrations checked in CI can no longer silently strand older live Chats by moving, deleting, duplicating, or renumbering current capture rows while keeping the old table and column shapes intact. `scripts/check_migrations.py` seeds one admitted Session, one current capture with a known `(receipt_key, seq)`, and `agent_sessions.current_capture` on the pre-migration schema, applies each candidate migration the way the production runner does (`PRAGMA foreign_keys = OFF` during DDL, `PRAGMA foreign_key_check` after), and requires the supported reader lookup (`session_inputs WHERE receipt_key=?1` joined against `agent_sessions`) to resolve the exact same `(session_id, capture_seq)` pair before and after—unless a valid aged staged contract explicitly retires that lookup path.

Headless acceptance demo:

```bash
uv run python scripts/check_migrations.py --verify-capture-probe && uv run pytest python/tests/test_check_migrations.py
```

Proves on the real repository that:
1. Committed `single_writer_run_session_steer_move.sql` stays immutable, passes schema-only `_compare` (`drops=[]`, `breaks=[]`, identical `session_events` columns), passes the post-migration `session_inputs` lookup, and fails the pre-December `session_events WHERE kind='captured' AND receipt_key=?1` lookup with both the migration name and lookup named.
2. An additive candidate migration against current `origin/main` passes the `session_inputs` lookup before and after.
3. Synthetic tests pass additive changes, preserving expand migrations, equivalent view projections, and aged `-- leaving: session_inputs` contracts, and reject missing, duplicate, changed-owner, changed-sequence, broken-`current_capture`, and premature/unmarked/unrelated contract failures with migration and lookup named.

## Source of truth & affected surfaces

- **Canonical gate:** `scripts/check_migrations.py` (stdlib-only Python; owns migration immutability, `origin/main` replay, `_compare`, and `_check_contract` with `STAGING_DAYS = 30`).
- **Lookup model (one concept, one type):**
  - `CaptureLookup(name, relation, columns, query, seed_sql)` and `CaptureSeed(session_id, receipt_key, seq)` with canonical probe IDs (`session_0123456789abcdef0123456789abcdef`, `migration-probe-capture`, `42`) accepted by `canonical_agent_sessions_*` and `canonical_session_inputs_*` / `canonical_session_events_*` triggers.
  - `PRE_DECEMBER_EVENTS_LOOKUP` (`session_events WHERE kind='captured' AND receipt_key=?1`, used for the December negative case) and `SESSION_INPUTS_LOOKUP` (`session_inputs WHERE receipt_key=?1`, pinned for all new migrations).
  - Ownership query uses `LEFT JOIN agent_sessions s ON s.id = c.session_id` and returns `(c.session_id, c.seq, s.id, s.current_capture)` so every failure mode produces an exact diagnostic naming both the migration and the lookup:
    - 0 rows → missing owner
    - >1 rows → duplicate owner
    - `(c.session_id, c.seq) != (expected_session, expected_seq)` → changed owner or sequence
    - `s.id is None` or `s.current_capture != expected_seq` → missing Session row or broken `current_capture` pointer
    - `sqlite3.Error` → lookup SQL error
- **Staged contract interaction:**
  - In `_check_staging`, `Catalog.replay()` stays unseeded so `scripts/schema_page.py`, `scripts/due_removals.py`, and `scripts/model_size.py` remain unaffected.
  - Before applying candidate migrations, if `before` schema has `agent_sessions` and `session_inputs`, seed once on `conn`. (Minimal toy schemas in existing unit tests that lack `agent_sessions`/`session_inputs` skip the capture probe without weakening real-repo enforcement because `origin/main` always carries both tables.)
  - Before each candidate `_apply`, call `conn.commit()` before `PRAGMA foreign_keys = OFF` (SQLite ignores `PRAGMA foreign_keys` inside Python's implicit DML transaction, which broke table rebuilds in our probe on `single_writer_run_session_steer_move.sql`), apply SQL, restore `PRAGMA foreign_keys = ON`, and fail on any `PRAGMA foreign_key_check` rows.
  - Run `_compare(before, after)` and `_check_contract(...)` before checking the post-migration lookup. Skip the post-migration `SESSION_INPUTS_LOOKUP` only when `drops` just passed `_check_contract` (valid `-- expand:`, `-- exports:`, `>= STAGING_DAYS`, active `-- leaving:` mark) AND `SESSION_INPUTS_LOOKUP.retired_by(drops)` is true (`table session_inputs`, `view session_inputs`, or `column session_inputs.{session_id,seq,receipt_key}`). Unrelated aged contracts still run the lookup and fail if they break `session_inputs`.
  - `_compare` keeps requiring a staged contract to replace a table with a view (older writers still `INSERT` into tables); `check_capture_readability` itself runs plain `SELECT` SQL so it accepts either a table or an equivalent readable view projection.
- **Affected surfaces & consumers:**
  - `scripts/check_migrations.py` — adds capture-readability contract, wires it into `_check_staging`, adds `--verify-capture-probe` (runs the real committed December negative case + current `origin/main` additive check; fails if `origin/main` is absent).
  - `.github/workflows/ci.yml` (`migration-check` job, which has `fetch-depth: 0` and `origin/main` and runs stdlib-only Python) — invokes `uv run python scripts/check_migrations.py --verify-capture-probe`.
  - `python/tests/test_check_migrations.py` (runs in `python-test` CI on shallow checkouts without `origin/main`) — exercises all positive, negative, projection, and staged-contract cases on self-contained temp repos plus `--verify-capture-probe` error handling without `origin/main`.
  - Unchanged consumers verified compatible: `scripts/schema_page.py`, `scripts/due_removals.py`, `scripts/model_size.py`, `scripts/check_architecture.py`, `scripts/check_repo_rules.py`.

## Boundaries & security

- **Latency:** Replaying the 152 pre-December migrations and 156 head migrations in `--verify-capture-probe` adds ~5s to `migration-check` (currently ~8s inside a 10-minute budget). Shallow `python-test` unit tests stay sub-second per test.
- **SQLite version:** Matches existing `migration-check` requirement (`UV_PYTHON_PREFERENCE: only-managed`, SQLite 3.50.4 supporting `RAISE` expressions).
- **Security and privacy:** Pure local in-memory SQLite (`:memory:`) replay of repository SQL migrations using stdlib only; no network, credentials, secrets, or untrusted input. `lf security-review` is not needed.

## What goes

- No files, symbols, tests, or fixtures are deleted in this Task.
- **Explicit exclusions:** `rust/loopflow-storage/src/migrations/single_writer_run_session_steer_move.sql` stays immutable; the runtime wake fix (Work `830d83`), live promotion rehearsal, and broader schema comparison (such as relaxing `_compare` for table-to-view swaps) are out of scope.

## Passes

### Pass 1: Seeded capture-readability probe in `scripts/check_migrations.py`

Proves the core mechanism against the real repository history first (can prove the plan wrong immediately if triggers, FKs, or SQLite transactions misbehave).

- Add `CaptureSeed`, `CaptureLookup`, `PRE_DECEMBER_EVENTS_LOOKUP`, `SESSION_INPUTS_LOOKUP`, `seed_session_capture`, `verify_capture_lookup`, `check_capture_readability`, and `_verify_capture_probe` to `scripts/check_migrations.py`.
- Wire seeded capture verification, transaction-safe `PRAGMA foreign_keys` toggling + `PRAGMA foreign_key_check`, and `retired_by(drops)` contract retirement into `_check_staging`.
- Add `--verify-capture-probe` CLI flag and update the module docstring concisely.
- Verify `uv run python scripts/check_migrations.py --verify-capture-probe` passes on the real repo and `uv run pytest python/tests/test_check_migrations.py` keeps all 31 existing tests green.

### Pass 2: Full regression test suite and CI wiring

- Add focused tests to `python/tests/test_check_migrations.py`:
  - December-shape cutover (identical `session_events` columns, `kind='captured'` moved to `session_inputs`): schema diff clean, post-migration `session_inputs` lookup passes, pre-migration `session_events` lookup fails naming migration and lookup.
  - Unrelated additive migration on `agent_sessions` + `session_inputs` passes end-to-end via CLI.
  - Preserving expand migration (adds `session_captures`, copies rows, keeps `session_inputs` readable, marks `-- leaving: session_inputs LOO-1`) passes end-to-end via CLI, with both `session_inputs` and `session_captures` lookups resolving `(session_id, seq)`.
  - Equivalent readable projection (`CREATE VIEW session_inputs AS SELECT ...`) passes `check_capture_readability`.
  - Failure modes: missing owner, duplicate owner, changed `session_id`, changed `seq`, and broken `agent_sessions.current_capture` each fail with both the migration name and lookup named.
  - Staged contract retirement: dropping `session_inputs` fails when unaged, unmarked, or missing `-- exports:`; passes when aged `>= STAGING_DAYS` with `-- leaving: session_inputs`, `-- expand:`, and `-- exports:`; an aged unrelated contract (`waves.name`) that breaks `session_inputs` still fails.
  - `--verify-capture-probe` fails cleanly when `origin/main` is unavailable.
- Update `.github/workflows/ci.yml` (`migration-check` step) to run `uv run python scripts/check_migrations.py --verify-capture-probe`.
- Run `uv run python scripts/check_migrations.py --verify-capture-probe`, `uv run pytest python/tests/test_check_migrations.py`, `uv run python scripts/check_repo_rules.py`, and `uv run python scripts/check_architecture.py`.
