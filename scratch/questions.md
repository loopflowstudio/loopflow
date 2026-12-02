# Open choices (made headless, for review)

- Claude gets a live status line (chained after the person's own `statusLine`)
  instead of scrollback lines: Claude 2.1.334 has no supported way to add a
  line without a turn. Alternative passed over: hook `systemMessage` at the
  next boundary (free but silent until someone types).
- Posts reach only conversations open when the step moved; a reopened
  conversation starts its cursor at launch rather than replaying the run.
- Where a harness can only post model-visible text (OpenCode, possibly Codex),
  only step ends are posted, to bound the next turn's input.
