# Cutover status

Before switching either Machine, [snapshot both stores and the installed
build](cutover-rollback.md#pre-cutover-checklist). Follow [Cutover
verification](cutover-verification.md) to check both migrated stores before
recovery, tracker sends and Hub sync start. If verification fails, [restore
both Machines](cutover-rollback.md#rollback-procedure) before either resumes.
After a successful cutover, [verify and retire the bundles](cutover-rollback.md#verification-and-retire).

See [Personal settings cutover](cutover-settings.md) for the Step 6 checks and the decision to skip the bulk import.

For Step 6, [exclude all `0.16.1+a9c2ac935` writers](cutover-writers.md).

See [Architecture Reference](reference.md) for live ownership tables, active shims, and retired vocabulary (`scripts/check_architecture.py`). Track open cutover Tasks in Linear rather than in permanent docs.
