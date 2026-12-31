# Assumptions (headless)

1. **Shared helper in `scripts/check_migrations.py`**: `execute_migration_sql` lives there and `scripts/check_architecture.py` imports it next to `replay_leaving_marks`, so every replaying script shares one executor.
2. **Fallback, not a floor** (concept review): the brief asks for the check to pass on old SQLite, so the plan keeps a fallback rather than requiring SQLite `>= 3.53` with an error. The floor alternative is recorded under `## Deferred findings` in `plan.md`.
3. **Fallback covers one statement shape** (concept review): only whole-line `ALTER TABLE <t> ALTER COLUMN <c> DROP NOT NULL;`, the only form in history. Other forms fail on old SQLite with the migration name and version.
4. **Native stays the reference on SQLite `>= 3.53`** rather than running the fallback everywhere; a parity test over the real migrations pins the two together.
5. **CI flags unchanged, comment reworded**: managed Python stays (`>= 3.48` is still required and CI exercises native replay); the "needs >= 3.53" comment in `ci.yml` and the one in `due_removals.py` are reworded. This reverses the earlier "do not edit ci.yml" exclusion for the comment only.
6. Verified upstream SQLite 3.51.0 via a temporary build of sqlite-amalgamation-3510000 linked to Homebrew Python 3.14 for this command alone.
7. A real replay reaches nullable_issue_identifier.sql with foreign_keys=1 from 0.12.4.001_release.sql. Preserve that value across the rebuild so subsequent checks still enforce references.
8. Target removal on 2027-12-31 if supported Python builds then provide SQLite 3.53 or later. This is a planning assumption only.
9. Exercise the architecture table discovery directly on Apple's SQLite 3.51.0 with tomli for the Python 3.9 import. The full command uses zip(strict=True), which needs Python 3.10 or later.
10. Keep the two ordering rules and their distinct schema_migrations bookkeeping. Share the per-file diagnostic, preserving the catalog's command-line failure and the architecture report. Compare replay paths using ordered SQL directly, without synthetic merge dates.
