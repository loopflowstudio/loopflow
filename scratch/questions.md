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
- Claude's step file is `$LF_HOME/steps/<agent process>` (`LF_STEP_LINE`
  in the provider's env), not the capture directory the plan named: the
  server knows the agent process, not the capture key. Removed when the
  conversation leaves the open list (pass 4 sweeps the directory, so a
  restart no longer leaves files behind).
- The person's `statusLine` is read once at launch (local project → project →
  user settings) and embedded in lf's; editing it mid-conversation shows after
  the next launch. Passed over: an `lf` subcommand rereading settings every
  10 s.
- OpenCode settled `None` from its 2.0.32 bundle: the TUI draws a
  `session.synthetic` only with a `description`, and each one reaches the model
  as a user-role message next turn. Passed over: `Log` with step ends only (the
  plan's "if the probe passes" option); no live TUI run was made.
- Pi's step renderer is an inline `{render, invalidate}` component, not
  `pi-tui`'s `Text`: the import failed every node-run Pi fixture. The pass-1
  real-Pi draw used `Text`; the inline one is unprobed in a live Pi.
- `StepDisplay::Log` carries the socket path rather than a `Reach`: only an
  extension socket takes posts, so the server has no unsupported branch.
- Step lines carry the full run id (docs abbreviate it as `lfp_3f…`).
- `server::wake::tests::holder_input_racing…` fails under `cargo test` threads
  beside the other two `check_antigravity_wake` cases (same `feedface…` holder
  Place); passes alone and under nextest. Already on main; not filed.
- A finished run's Claude status bar shows the run's outcome until the next
  run starts. Passed over: clear the step file at settle.
- Pi's log also gets the run-end line, repeating the settle message's
  outcome once. Passed over: send the run end to Claude's gauge only.
- A Graph run whose process died without writing its end shows the settle
  message's ending in the log and Claude's bar within a minute, worded
  `unknown at <step>`. Passed over: leave the log at the last step (settle
  message only); the word `stopped`, which claims how the run ended.
- A conversation opened after a Graph run ended shows nothing of that run
  (pass 6); Desktop and `lf task status` keep the ending. Passed over: the
  ending line only; replaying the whole run as before.
- A killed run (no written `ended_at`) is shown to every open conversation,
  including one opened after the kill, ending `unknown at gate`, until the
  next run starts (pass 7, review question 1 option a). Passed over:
  recovery writing the end in this Task (b); skipping by in-memory `posted`
  (c), which a server restart undoes.
- A killed run's end line carries no duration (`unknown at gate`): its real
  end time is unknown until recovery writes `ended_at` (deferred).

## Ship review choices

- Ship the replay rule for a killed run. LOO-1001 owns recording its end.
- On an automatic retry, keep the previous run's ending in Pi scrollback and
  let Claude's bar follow the replacement run. LOO-1209 tracks that choice.
  Both display choices are open for a person to revisit.
