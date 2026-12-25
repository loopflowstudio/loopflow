# Testing

Run the smallest check that answers the question; CI runs the full matrix.

```bash
uv run python scripts/test.py --list                          # suites this branch reaches
cargo test -p loopflow-execution --lib skills::catalog::      # focused Rust module
uv run pytest python/tests/test_gate_bounded.py               # focused Python file
uv run python scripts/test.py --reuse-passing --rust-filter 'test(skills::catalog::)'
```

## Rules

- Run one Cargo command at a time per checkout (concurrent builds serialize on one target lock).
- Never run `cargo test --all` locally; leave the full matrix to CI.
- From an `lf`-launched shell, unset `LF_*` and close stdin before running Rust tests:
  `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test … < /dev/null`
- When touching builtin skills/docs, run `golden_prompt` / `documented_commands`; when touching migrations/schema, run `scripts/check_migrations.py` and `scripts/schema_page.py --check`; when touching Swift, run `scripts/test_desktop.sh` or `scripts/test_ios.py`.

## macOS Traps

- `syspolicyd` stalls under rapid test-binary execution: use `cargo nextest` or focused filters rather than spawning dozens of test binaries at once.
- Nextest filterset `-` binds tighter than `|`: parenthesize unions (`(a | b) - c`).
- Shared build cache (`sccache` via `scripts/build_cache.py install`) lives in `~/.cargo/config.toml`; pass `--isolated-build` if debugging cache issues.
- `lf wt prune --builds` checks `target` beside each tracked `Cargo.lock`, or the root `target` when none is tracked. See [Pruning build output](../docs/troubleshooting.md#pruning-build-output) for other build directories and limits.
- Account routing fixtures read repo-scoped preferences; run the built binary from an empty dir with isolated `HOME` (keeping `CARGO_HOME`) if local machine routes interfere.
