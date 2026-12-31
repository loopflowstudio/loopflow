# Assumptions (headless)

1. **Shared helper in `scripts/check_migrations.py`**: `execute_migration_sql` lives there and `scripts/check_architecture.py` imports it next to `replay_leaving_marks`, so every replaying script shares one executor.
2. **Fallback, not a floor** (concept review): the brief asks for the check to pass on old SQLite, so the plan keeps a fallback rather than requiring SQLite `>= 3.53` with an error. The floor alternative is recorded under `## Deferred findings` in `plan.md`.
3. **Fallback covers one statement shape** (concept review): only whole-line `ALTER TABLE <t> ALTER COLUMN <c> DROP NOT NULL;`, the only form in history. Other forms fail on old SQLite with the migration name and version.
4. **Native stays the reference on SQLite `>= 3.53`** rather than running the fallback everywhere; a parity test over the real migrations pins the two together.
5. **CI flags unchanged, comment reworded**: managed Python stays (`>= 3.48` is still required and CI exercises native replay); the "needs >= 3.53" comment in `ci.yml` and the one in `due_removals.py` are reworded. This reverses the earlier "do not edit ci.yml" exclusion for the comment only.
6. **`3.51.0` is not run here**: the only 3.51.0 on this Machine is Apple's `/usr/bin/python3` (3.9.6), which cannot run `check_architecture.py` at all. Verified floor is `3.50.4`.
