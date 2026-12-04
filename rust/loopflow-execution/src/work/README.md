# Work Queries & Dashboards

Query syntax lives in `lf desktop view --help` and `docs/surfaces.md`; promotion lives in `docs/work.md`.

## Ownership invariants

- Rust owns query evaluation and portable Dashboard arrangements; Swift never reimplements query filtering.
- Each Mac caches its own pane layouts locally under `desktop-cache/pane-layouts/`.
- Mutations use optimistic concurrency (`--revision`).
- Incomplete reads preserve earlier members rather than conflating an error with an empty result.
- Exit codes: `2` syntax error, `3` missing or ambiguous target.
