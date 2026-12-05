# Subplan C — Minor-Version Cutover & Delete Sweep (Tier 2)

**Scope:** Coordinated one-time upgrade of Jack's two Machines (laptop + `mini-heart`) to the new minor version (e.g., `0.15.0`), followed immediately by deleting all leftover legacy/migration scaffolding.

---

## Phase C.1 — Pre-Flight Dry Run (Zero Risk to Live Machines)
Before touching either live server:
1. Snapshot `loopflow.db` + `history.db` from both laptop and `mini-heart` into a scratch directory.
2. Run the Phase I.3 one-shot cutover migration against both snapshots locally:
   - Verify row counts & invariants across `loopflow` and `manabot` (all open Works, links, settings, memory, comments, claims, active Workspaces, active Runs, open Sessions, turns).
   - Verify 1-path-per-repo bijection (`repo_paths`) — flag and resolve any duplicate local clones beforehand.
   - Run `ANALYZE` and verify `query_plans.rs` against the migrated real DBs.
3. Run a local two-node Hub v2 sync dry-run between the two migrated DB snapshots to prove clean convergence with zero conflicts or phantom diffs.

---

## Phase C.2 — Coordinated Flag-Day Upgrade (Laptop + `mini-heart`)
1. **Pause automation & drain:** finish or pause active `deliver · land` Runs; stop `lf` servers cleanly on laptop and `mini-heart` (holding terminals or starting fresh after upgrade).
2. **Backup:** copy `loopflow.db*` and `history.db*` on both Machines to timestamped backups.
3. **Upgrade both Machines together:** install the new minor version binary + Desktop app on laptop and `mini-heart`.
4. **Run one-shot migration on both Machines** and start servers.
5. **Smoke-check live:**
   - Hub v2 convergence between laptop and `mini-heart` (`lf sync status`)
   - Open a live `Session` on `mini-heart` and attach from laptop Desktop + Ghostty/`herdr`/`rex`
   - Create a `Workspace`, run a `Flow`/`Graph` with a human stop, send a `Steer`, verify `lf work spend` attribution
   - Verify `manabot` tree, custom Skills/Flows, and Linear connector observation + outbox drain.

---

## Phase C.3 — Immediate Emit / Delete Sweep (Next Day After Cutover Holds)
Once both Machines are running cleanly on the new minor version:
1. **Drop any transitional compatibility bridges:** temporary `lf task`/`lf wave` shims (if retiring), dual-write paths, old RPC handlers, unused Swift DTOs.
2. **Collapse historical migrations:** replace the accumulated pre-cutover migration chain (`migration_runner.rs` 8.6k lines + dozens of old `.sql` files) with a clean single-file baseline schema for the new minor version.
3. **Final hygiene check:** `scripts/check_architecture.py`, `scripts/check_repo_rules.py`, `scripts/check_migrations.py`, `query_plans`, and full CI green on the spotless ~21-core-table codebase.
