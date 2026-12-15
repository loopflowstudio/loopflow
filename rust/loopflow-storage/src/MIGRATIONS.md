# SQLite Migrations

`scripts/check_migrations.py`, `leaving_guard.rs`, and `scripts/schema_page.py --check` enforce these rules in CI.
See generated `rust/loopflow-storage/SCHEMA.md` for live tables and leaving members.

## Commands

```bash
uv run python scripts/new_migration.py <name>   # one migration per Task; edit until merge
uv run --managed-python python scripts/check_migrations.py
uv run python scripts/due_removals.py           # leaving members ready for contract drop
uv run python scripts/schema_page.py            # regenerate SCHEMA.md
```

Managed Python supplies SQLite for the released migrations that use expressions in `RAISE`.

## Model & safety rules

- `build.rs` orders slug migrations by `origin/main` first-parent history (falling back to `migration-order.txt` + available `origin/main` commits in shallow clones). Once on `origin/main`, a migration is immutable: fix forward.
- Destructive changes are staged: mark retired members `-- leaving: <table>[.<column>] <Task ID>` in the Task that stops using them, wait `STAGING_DAYS`, then export and drop in a contract migration (`-- expand: <migration>`, `-- exports: <where>`).
- Keep backups of `~/.lf/loopflow.db` while older `lf` processes may still run during upgrades; avoid `INSERT OR REPLACE` on tables with foreign-key children or extended columns.
- `schema_migrations.reader_floor` protects older released readers until contract drops land (Task `f5981e`).

## Live capture continuity

An upgrade can migrate the store while older Chats are open. The gate seeds one Session and its current capture on `origin/main`. A successful baseline read prints `capture lookup ok: session_inputs by receipt_key`.

After each candidate migration, the same receipt key must resolve to exactly one unchanged Session ID and sequence. The Session must still point to that capture. Moving the row can strand the old reader even when every column survives.

```text
migration check failed: move_captures.sql broke capture lookup 'session_inputs by receipt_key': returned no owner row
```

During expand, keep the old lookup readable and test the replacement reader in `migration_runner.rs`. Mark the old relation leaving. After the staging window, update the seed and query in `scripts/check_migrations.py`'s `SUPPORTED_CAPTURE_LOOKUP` in the same diff as the contract that drops the old relation.
