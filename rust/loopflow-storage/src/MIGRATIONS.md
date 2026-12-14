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

When an older `lf` opens or revalidates a store whose `schema_migrations` ledger extends past its catalog, it checks `reader_floor` on the unknown tail before running any query or write:

```sql
-- In a staged contract migration (requires builds that know the expand step):
-- expand: retire_step6_remnants
-- exports: no retained rows (legacy views retired)
DROP TABLE dashboards;
```

```text
$ lf work ls
Error: this Loopflow database requires a build that knows migration `retire_step6_remnants`
(imposed by `drop_step6_remnants`, store head `drop_step6_remnants`, last migrated by lf 0.17.0 (a1b2c3d4e));
this build is lf 0.16.2 (latest known `previous_migration`). Keep loopflow.db and run `lf install`.
```

- **Additive migrations** (no `-- expand:` or `-- breaks:`) record `reader_floor = NULL`. Older builds stay admitted across additive upgrades, including live readers and writers.
- **Staged contract drops (`-- expand: <slug>`)** record `reader_floor = <slug>`. Every build that knows `<slug>` (and therefore reads none of the members marked `-- leaving:` there) keeps working; only builds older than `<slug>` fail closed at the store gate.
- **Unstaged breaking rewrites (`-- breaks: <reason>`)** record `reader_floor = <own version>`, refusing every build that lacks that migration. If a migration carries both `-- expand:` and `-- breaks:`, the stricter floor (`<own version>`) wins.
- **No carry-forward, tail-only scan:** each row records only the floor it imposes (`NULL` when additive). Builds never scan rows already in their own catalog, where long-lived stores hold legacy release-version floors (`0.14.10`–`0.15.0`). An additive migration applied after a contract or `-- breaks:` row records `NULL`; the earlier row still sits in the unknown tail and still refuses older builds.
- **Every open path enforces the gate:** read-write opens, promotion preflight, read-only and unmigrated opens, pooled checkouts after a schema change, and `lf doctor` (which reports the refusal in `migration_error` without touching the store). Refusal messages always tell callers to keep `loopflow.db` and run `lf install`.

### Limits

- **Unmarked semantic rewrites:** `scripts/check_migrations.py` detects structural drops only. A data-only rewrite that breaks older readers (such as rewriting an enum value in place) must carry `-- breaks: <reason>` explicitly.
- **`leaving_guard::STILL_READ` entries:** the floor is only as true as the `-- leaving:` mark. If a member was marked `-- leaving:` while still listed in `leaving_guard::STILL_READ`, the Task that removes the last read and deletes the `STILL_READ` entry must re-mark that member `-- leaving:` in its own migration (restarting the staging clock) so a later contract names that clean expand step. A contract that cannot name a clean expand step must carry `-- breaks: <reason>`.
