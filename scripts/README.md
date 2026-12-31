# Scripts

Prefer runnable scripts over command lists in prose.

## Core checks & tools

| Script | Purpose |
| --- | --- |
| `scripts/test.py` | Branch-scoped test planner and runner (`--list`, `--reuse-passing --rust-filter`) |
| `scripts/check_architecture.py` | Verifies `docs/dev/reference.md` map (main + `history.db`), leaving/contract ratchets, `ops/` seams, and `--behavioral` guards |
| `scripts/check_repo_rules.py` | Repository lints (DTOs, protocol revision bumps with `--base`, empty `__init__.py`, workflows, Swift, CSS, boundaries) |
| `scripts/check_dependency_age.py` | Enforces the 14-day minimum release age across `uv`, Cargo, SwiftPM, and Actions diffs (`--base`) and verifies resolver cooldown configs (`.github/CI.md`) |
| `scripts/check_migrations.py` | Migration immutability, ordering, and staged removal checks |
| `scripts/schema_page.py` | Generates and checks `rust/loopflow-storage/SCHEMA.md` |
| `scripts/new_migration.py` | Creates or prints this branch's migration file |
| `scripts/due_removals.py` | Lists leaving schema members due for contract drop (`install` uses LaunchAgent for Keychain) |
| `scripts/build_cache.py` | Installs Machine-local `sccache` config in `~/.cargo/config.toml` |
| `scripts/loopflow-dev.py` | Builds/runs `Loopflow Dev.app`, GhosttyKit artifacts, and hermetic offscreen UI `screenshots` |
| `scripts/diff_screenshots.py` | Compares two PNG screenshot trees byte-for-byte with 8-bit diagnostics and `--write DIR` magenta diff sheets |
| `scripts/test_network.py` | Runs tests without external network (macOS Seatbelt cannot nest; Linux uses `unshare --net`) |
| `scripts/cutover_rollback.py` | Takes, verifies, restores, and retires an independent WAL-safe cutover rollback bundle (`docs/dev/cutover-rollback.md`) |

## Traps

- Set `UV_LOCK_TIMEOUT=0` when invoking `uv` inside another `uv run`.
- Omit `--cache-dir` on macOS Docker bind mounts (APFS/VirtioFS lock contention).
