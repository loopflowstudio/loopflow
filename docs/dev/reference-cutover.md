# Cutover status

See [Architecture Reference](reference.md) for live ownership tables, active shims, and retired vocabulary (`scripts/check_architecture.py`). Track open cutover Tasks in Linear rather than in permanent docs.

See [Cutover rollback point](cutover-rollback.md) to snapshot both stores and the installed build before cutover, restore them together, or retire the bundle after verification.

See [Personal settings cutover](cutover-settings.md) for the Step 6 checks and the decision to skip the bulk import.

For Step 6, [exclude all `0.16.1+a9c2ac935` writers](cutover-writers.md).
