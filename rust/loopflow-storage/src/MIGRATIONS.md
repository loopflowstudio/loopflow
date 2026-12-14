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
- `schema_migrations.reader_floor` is the forward-compatibility floor: the migration a build must know to keep using the store.

## Forward-compatibility guard (`reader_floor`)

When an older `lf` opens or revalidates a store whose `schema_migrations` ledger extends past its catalog, it checks `reader_floor` on the unknown tail before handing out a store connection. For example, this contract requires a build that knows `retire_step6_remnants`.

```sql
-- In a staged contract migration (requires builds that know the expand step):
-- expand: retire_step6_remnants
-- exports: no retained rows (legacy views retired)
DROP TABLE dashboards;
```

```text
$ lf work ls
Error: this Loopflow database requires a build that knows migration `retire_step6_remnants`
(imposed by `drop_step6_remnants`, store head `drop_step6_remnants`, last migrated by lf 0.17.0 (a1b2c3d4e)).
lf 0.16.2 knows through `previous_migration`. Keep loopflow.db and run `lf install`.
```

| Migration marker | Recorded `reader_floor` | Which builds can keep using the store? |
|---|---|---|
| No marker or only `-- leaving:` | `NULL` | All otherwise compatible builds |
| `-- expand: <slug>` | `<slug>` | Builds that know the step that retired the dropped members |
| `-- breaks: <reason>`, with or without `-- expand:` | This migration's version | Builds that know the rewrite itself |

Each row records only its own requirement. An additive migration after a contract leaves the contract's requirement in force. Builds ignore floors on known rows because older stores may carry release numbers there.

The check runs on read-write, read-only and unmigrated opens, explicit revalidation, and pooled checkout after a schema or ledger change. Promotion preflight also refuses to install a build behind the store, even for an additive upgrade. `lf doctor --json` reports a refusal in `store.migration_error` without migrating the store.

### Limits

- **Unmarked semantic rewrites:** `scripts/check_migrations.py` detects structural drops only. A data-only rewrite that breaks older readers (such as rewriting an enum value in place) must carry `-- breaks: <reason>` explicitly.
- **`leaving_guard::STILL_READ` entries:** the floor is only as true as the `-- leaving:` mark. If a member was marked `-- leaving:` while still listed in `leaving_guard::STILL_READ`, the Task that removes the last read and deletes the `STILL_READ` entry must re-mark that member `-- leaving:` in its own migration (restarting the staging clock) so a later contract names that clean expand step. A contract that cannot name a clean expand step must carry `-- breaks: <reason>`.
