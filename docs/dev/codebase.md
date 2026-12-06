# Codebase Boundaries

Crate layout lives in `Cargo.toml`; authoritative ownership mapping lives in [Architecture Reference](reference.md).

## Design guardrails

- No collector daemon, mandatory telemetry store, or synthetic final usage receipt.
- Adding a planning fact: avoid global revision counters or generic active-attempt slots.
- Adding a read surface: keep absent, unknown, stale, and unavailable distinct; caches are never mutation authority.
- Adding process control: publish birth-validated ownership at spawn; never infer ownership from PID, tmux, Work, or parentage.
