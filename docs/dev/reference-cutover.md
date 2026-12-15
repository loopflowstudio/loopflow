# Cutover status

Follow [Cutover verification](cutover-verification.md) to check a migrated store before recovery, tracker sends and Hub sync start.

See [Architecture Reference](reference.md) for live ownership tables, active shims, and retired vocabulary (`scripts/check_architecture.py`). Track open cutover Tasks in Linear rather than in permanent docs.

See `docs/dev/cutover-rollback.md` to snapshot both stores and the installed build before cutover, restore them together, or retire the bundle after verification.
