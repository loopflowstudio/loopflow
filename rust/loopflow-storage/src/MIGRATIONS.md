# SQLite Migrations

`scripts/check_migrations.py`, `leaving_guard.rs`, and `scripts/schema_page.py --check` enforce these rules in CI.
See generated `rust/loopflow-storage/SCHEMA.md` for live tables and leaving members.

## Commands

```bash
uv run python scripts/new_migration.py <name>                   # one migration per Task; edit in place until merge
uv run python scripts/check_migrations.py                       # immutability, staging window, SQL hygiene, order prefix
uv run python scripts/check_migrations.py --write-package-order # refresh migration-order.txt from origin/main
uv run python scripts/due_removals.py                           # leaving members ready for contract drop
uv run python scripts/schema_page.py                            # regenerate SCHEMA.md
```

## Model & safety rules

- `build.rs` takes slug order from one of two sources: full `origin/main` first-parent history, or `rust/loopflow-storage/migration-order.txt` (used in Git-free source archives and shallow checkouts; shallow checkouts do not append slugs from partial history). Slugs unlisted by the file are treated as unmerged and ordered by name. When a mid-cycle shallow build fails to apply unlisted slugs, run `git fetch --unshallow` or pass `LOOPFLOW_MIGRATION_ORDER=/path/to/order.txt`.
- Ordinary PR CI verifies that `rust/loopflow-storage/migration-order.txt` exists and is an exact prefix of `origin/main`'s first-parent slug order, so migration PRs do not edit it and do not collide in the merge queue. Release planning (`scripts/ci_release.py plan`) requires exact completeness at the cut commit; preview with `uv run python scripts/check_migrations.py --write-package-order` and `git diff --exit-code rust/loopflow-storage/migration-order.txt`.
- Once on `origin/main`, a migration is immutable: fix forward.
- Destructive changes are staged: mark retired members `-- leaving: <table>[.<column>] <Task ID>` in the Task that stops using them, wait `STAGING_DAYS`, then export and drop in a contract migration (`-- expand: <migration>`, `-- exports: <where>`).
- Keep backups of `~/.lf/loopflow.db` while older `lf` processes may still run during upgrades; avoid `INSERT OR REPLACE` on tables with foreign-key children or extended columns.

## Reader compatibility

On open or revalidation, `lf` checks `schema_migrations.reader_floor` for unknown migrations. Each non-null floor names a migration the build must know. Known rows can contain legacy release numbers, so their floors are ignored.

| Migration marker | Recorded floor |
|---|---|
| No marker or only `-- leaving:` | `NULL` |
| `-- expand: <slug>` | The named expand step |
| `-- breaks: <reason>`, even with `-- expand:` | The migration itself |

For example, a contract with `-- expand: retire_step6_remnants` can drop `dashboards` once staging ends. Builds that know the expand step can still read and write. Later additive migrations leave that requirement in force.

- Mark incompatible data rewrites with `-- breaks: <reason>`. CI detects structural drops only.
- If a retired member is in `leaving_guard::STILL_READ`, repeat its `-- leaving:` mark when removing the last read and the exception. This restarts staging. Name that migration in the contract or use `-- breaks:` if no such step exists.

Plain readers, including unmigrated opens, check only reader floors. Pooled readers repeat that check when the ledger changes. Validated readers and writers also check the schema and pending migrations.

Before applying any migration that sets a `reader_floor`, [`lf install` fences the server](../../../docs/server.md#updates-and-disabled-background-access). The server and direct `agy` chats recheck the floor before stopping a live provider.

`lf doctor --json` reports refusals in `store.migration_error`. Promotion rejects a candidate behind the store even after an additive upgrade.
