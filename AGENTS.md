# Loopflow Style Guide

How we build Loopflow. Automated checks (`cargo clippy`, `cargo fmt`, `ruff`,
`scripts/check_architecture.py`, `scripts/check_repo_rules.py`, `scripts/check_migrations.py`)
enforce mechanical rules; this file keeps only judgment and domain invariants.

## Commands

```bash
uv run python scripts/test.py --list                    # suites this branch reaches
cargo test -p loopflow-execution --lib skills::catalog::  # focused Rust module
uv run pytest python/tests/test_gate_bounded.py         # focused Python file
cargo fmt
```

- Run one Cargo command at a time per checkout; leave workspace-wide clippy and full suites to CI.
- For focused tests that use the fixture CLI, set `LOOPFLOW_TEST_LF` to the absolute path of an already built `lf`. The fixture otherwise starts its own Cargo build.
- From an `lf`-launched shell, run `cargo test` with `LF_*` unset and `< /dev/null`:
  `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test … < /dev/null`
- Stop only processes you started, by PID; never `pkill` or `killall` by pattern.
- Never run `release/install.sh`, `lf install`, or `lf install promote` on the live Machine — only on a rental or container (promotion can overwrite `/Applications/Loopflow.app` even with temporary homes).
- Write design docs and plans in `.lf/scratch/`.
- If a change needs upgrade steps, add a file under `release/unreleased/`.

## Secrets

- Fetch every secret from Doppler (`doppler run -- <cmd>`). Never hardcode a key or read dotfiles.
- Never let raw secret values reach stdout, logs, or chat (`doppler secrets set NAME > /dev/null`; inspect with `doppler secrets --only-names`). Flag any leak for rotation without quoting it.

## Code & Domain Invariants

**Python:**
- Use `uv run`; prefix private functions with `_`; return `None` for not-found, raise for violated invariants.
- Type hints on public functions; omit `Args:`/`Returns:` docstrings and docstrings that restate signatures.

**Rust:**
- Return `Option<T>` for not-found, `Result<T, E>` (`thiserror` for library errors) for failures; prefer `expect("why")` over `unwrap()` outside tests.
- Conversions: `as_` (borrowed), `to_` (allocates), `into_` (consumes); no `get_` prefix.
- Newtypes for domain IDs (`struct LfProcessId(String)`), `#[non_exhaustive]` on public enums that may grow, `Derive(Debug)` on public types.
- Long deadlines (minutes/hours) use `SystemTime` (`Instant` pauses while a Mac sleeps).
- SQLite multi-statement reads use savepoints; write transactions stay at command boundaries.
- External facts in served reads go through `observe` / `observe::derived`; served mutations take a directory and `CommandIo` (never redirect process cwd, env, or fds) and use `journal::request::spawn_blocking`.

**Wire DTOs (`lf --json`, Rust and Swift mirrors):**
- Zero defaults (`Default` derive, `#[serde(default)]`, Swift init defaults, or `??` fallbacks).
- Required-nullable keys use `#[serde(deserialize_with = "Option::deserialize")]` in Rust and `decode(Type?.self, forKey:)` in Swift so absent keys fail parsing.
- Pin new wire shapes in `tests/fixtures/dto/` and test round-trips in each language.
- State sentences and predicates shared by CLI and Desktop live once in Rust and travel on the wire.

**SQLite migrations:**
- One migration per Task via `uv run python scripts/new_migration.py <name>` (edit in place until merged; immutable on `origin/main`).
- Destructive changes are staged (expand → wait → contract); mark retired members `-- leaving: <table>[.<column>] <Task ID>` and check `rust/loopflow-storage/SCHEMA.md`.
- Tables read by Work projections advance `store_revisions` via `store_revision_<table>_*` triggers; any new column joins the planning update trigger's `WHEN` clause (`planning_update_triggers_compare_every_column`).

**Harnesses & transport:**
- `lf` is never a middleman that can break a conversation; recording at turn/tool boundaries is best-effort via `store::RecordingGap`.
- Context too large for a prompt: give the agent the whole index (every file with size) and the command to read any piece; `lf` never cuts, ranks, or picks for an agent that can run commands.
- Test every user-facing harness behavior across `HarnessKind::ALL`.
- Settle permission/sandbox choices in order: agent not handcuffed → simplest → match other harnesses.

## Design & Testing

- When retiring behavior, remove its implementation, obsolete tests, and their unused helpers and fixtures together.
- Drop preconditions rather than adding guards or allowlists.
- Mock side effects, not internal wiring; never add factory traits or test-only production parameters (use closures or `#[cfg(test)]`).
- Fix root causes of flaky tests instead of retrying or widening timeouts.
- Swift UI changes run on the `desktop` or `mobile` flow (never plain `code`), compose strictly from `swift/Loopflow/Design/` controls (see `DESIGN.md`), and require inspecting rendered screenshots (`uv run python scripts/loopflow-dev.py screenshots` / Simulator) before publishing.
- Commit messages explain what changed and why in one sentence to one paragraph; no AI attribution footers.

## Voice

- Write down only what cannot be recovered later (considered direction, run observations, outside facts).
- Docs, skills, PRs, Task briefs, and memory never say `"the user"` or name who asked; exact quotes belong in `.lf/scratch/`.
- Economy over completeness: say what is needed in concrete words, hold open tension rather than resolving prematurely, and don't ask permission for reversible work.
