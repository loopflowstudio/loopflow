# Cutover status

See [Architecture Reference](reference.md) for live ownership tables, active shims, and retired vocabulary (`scripts/check_architecture.py`). Track open cutover Tasks in Linear rather than in permanent docs.

For taking, restoring, and retiring an independent pre-cutover rollback point (`lf`'s automatic `loopflow.db.backup-*` clone is not a rollback point), see `docs/dev/cutover-rollback.md`.
