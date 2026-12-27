### Upgrade Loopflow readers before opening the store

Stop older Loopflow processes and back up `~/.lf/loopflow.db` before opening
the store with this release if you may need to roll back:

```bash
cp ~/.lf/loopflow.db ~/.lf/loopflow.db.bak
```

Unlinked Work and Asana Tasks no longer store synthetic identifier placeholders
(`lf-<hex>`, `work:<id>`) in SQLite; display labels are derived at read time,
and only real external ticket keys (such as Linear `LOO-123`) are persisted.
Existing display labels, Linear keys, and `lf-<hex>` selectors keep working.

The automatic migration clears existing placeholders and raises the store's
reader floor, so older binaries fail closed instead of reading `NULL`
identifiers (`lf doctor --json` reports this in `store.migration_error`).
Upgrade every `lf` binary and Loopflow app reading this store together. In a
multi-Machine setup with Asana, upgrade peer Machines as well so an older peer
does not sync a legacy `lf-<hex>` identifier back.
