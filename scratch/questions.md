# Open choices (made headless, for review)

- A conversation reopened mid-run replays the current run's step lines
  (receiver dedups by key); no `posted_through` cursor or migration.
  Alternative passed over: show only steps after reopening (needs the cursor).
- Codex shows no in-pane step line (`None`); OpenCode gets step-end lines
  only if its TUI renders synthetic text. Alternative passed over: Codex via
  `thread/inject_items`, model-visible and needing a cursor.
- Claude gets a live status line (chained after the person's own
  `statusLine`) reading a step file the server writes. Alternative passed
  over: no status line, steps only in Desktop and the settle update.
- Docs name Claude's step file `step-line` in the conversation's capture
  directory and list OpenCode as `None` until its TUI probe passes.
- `StepDisplay::Log` carries the socket path rather than a `Reach`: only an
  extension socket takes posts, so the server has no unsupported branch.
- Step lines carry the full run id (docs abbreviate it as `lfp_3f…`).
- `server::wake::tests::holder_input_racing…` fails under `cargo test` threads
  beside the other two `check_antigravity_wake` cases (same `feedface…` holder
  Place); passes alone and under nextest. Already on main; not filed.
