If a hub and spoke hold the same Work IDs under different repository IDs,
repair offline copies with `lf repo reconcile` before rebinding. Independent
plans cannot be merged.

1. Read both IDs with `lf repo`. Stop writers on both Machines and make
   private SQLite backups. Transfer sealed copies offline on encrypted
   removable storage. Keep writers stopped through replacement.
2. Preview the hub move with `--dry-run` and the spoke copy as `--peer-db`.
   Inventory the whole target channel, including idle Work and link URLs.
   Review each `--preserve-spoke-abandonment` choice before applying when
   both copies share a completion and the spoke also has an abandonment.
3. Before the first exchange, preview `--reoffer-spoke-fields` on the spoke
   with the repaired hub and its backup. Apply only if the spoke's Wave
   parents, missing end fields and link URLs should win. Confirm each
   unqueued cancellation separately by full Work ID.
   Repeat for each hub mapping with fresh backup paths, then check any
   spoke alias before allowing its full records to upload.
4. Follow “Reconcile diverged repository IDs” in `docs/work.md` for the
   commands, verification and rollback. Keep both original stores with
   their SQLite sidecars. After replacement, refresh the Git locator with
   `lf repo --bind <target>` and run `lf machine hub sync` on each spoke.
