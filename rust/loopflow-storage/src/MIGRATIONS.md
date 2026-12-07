# SQLite Migrations

`scripts/check_migrations.py`, `leaving_guard.rs`, and `scripts/schema_page.py --check` enforce these rules in CI.
See generated `rust/loopflow-storage/SCHEMA.md` for live tables and leaving members.

## Commands

```bash
uv run python scripts/new_migration.py <name>                  # one migration per Task; edit in place until merge
uv run --managed-python python scripts/check_migrations.py     # immutability, staging window, capture probe, SQL hygiene
uv run python scripts/due_removals.py                          # leaving members ready for contract drop
uv run python scripts/schema_page.py                           # regenerate SCHEMA.md
```

`check_migrations.py` replays `origin/main` whenever it is available, so use `--managed-python` (SQLite 3.48+ for `RAISE` expressions) when the host Python links an older SQLite.

## Model & safety rules

- `build.rs` orders slug migrations by `origin/main` first-parent history (falling back to `migration-order.txt` + available `origin/main` commits in shallow clones). Once on `origin/main`, a migration is immutable: fix forward.
- Destructive changes are staged: mark retired members `-- leaving: <table>[.<column>] <Task ID>` in the Task that stops using them, wait `STAGING_DAYS`, then export and drop in a contract migration (`-- expand: <migration>`, `-- exports: <where>`).
- Keep backups of `~/.lf/loopflow.db` while older `lf` processes may still run during upgrades; avoid `INSERT OR REPLACE` on tables with foreign-key children or extended columns.
- `schema_migrations.reader_floor` protects older released readers until contract drops land (Task `f5981e`).

## Live capture continuity

An upgrade can migrate `~/.lf/loopflow.db` while older Chats are still open. Keeping old table and column shapes is not enough if a migration moves, deletes, duplicates, or renumbers current capture rows.

```bash
$ uv run --managed-python python scripts/check_migrations.py
capture lookup ok: session_inputs by receipt_key
no unmerged migration
```

If a candidate migration strands the supported reader, the check fails with the migration and lookup named:

```text
migration check failed: move_captures.sql broke capture lookup 'session_inputs by receipt_key': returned no owner row
```

- **What runs:** whenever `origin/main` is available, `check_migrations.py` replays `origin/main`, seeds one admitted Session with a current capture at a known `(receipt_key, seq)`, and runs `SUPPORTED_CAPTURE_LOOKUP` (`session_inputs by receipt_key`) before and after each candidate migration. Both reads must resolve the same single `(session_id, seq)` and `agent_sessions.current_capture`.
- **Expand migrations:** a migration that copies or reshapes captures must keep the supported lookup resolving (keep the existing `session_inputs` rows readable and mark `-- leaving: session_inputs <Task ID>`, or provide an equivalent readable projection). Verify the branch's new reader separately in `rust/loopflow-storage/src/migration_runner.rs`.
- **Contract migrations:** after `STAGING_DAYS`, the contract migration that drops the old capture relation repins `SUPPORTED_CAPTURE_LOOKUP` (`seed_sql` and `query`) in `scripts/check_migrations.py` to the replacement relation in the same diff. Dropping the relation without repinning fails the probe.
