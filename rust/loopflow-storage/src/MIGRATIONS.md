# SQLite Migrations

`scripts/check_migrations.py`, `leaving_guard.rs`, and `scripts/schema_page.py --check` enforce these rules in CI.
See generated `rust/loopflow-storage/SCHEMA.md` for live tables and leaving members.

## Commands

```bash
uv run python scripts/new_migration.py <name>   # one migration per Task; edit in place until merge
uv run python scripts/check_migrations.py       # immutability, staging window, SQL hygiene
uv run python scripts/due_removals.py           # leaving members ready for contract drop
uv run python scripts/schema_page.py            # regenerate SCHEMA.md
```

## Model & safety rules

- `build.rs` orders slug migrations by `origin/main` first-parent history (falling back to `migration-order.txt` + available `origin/main` commits in shallow clones). Once on `origin/main`, a migration is immutable: fix forward.
- Destructive changes are staged: mark retired members `-- leaving: <table>[.<column>] <Task ID>` in the Task that stops using them, wait `STAGING_DAYS`, then export and drop in a contract migration (`-- expand: <migration>`, `-- exports: <where>`).
- Keep backups of `~/.lf/loopflow.db` while older `lf` processes may still run during upgrades; avoid `INSERT OR REPLACE` on tables with foreign-key children or extended columns.
- `schema_migrations.reader_floor` protects older released readers until contract drops land (Task `f5981e`).
