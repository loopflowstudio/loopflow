# Open questions (LOO-1133)

Assumptions taken while nobody was in the conversation; each is reversible.

- **Chats are not woken.** The incident Session (`manabot.new-release`) is a
  chat, so this plan does not make that exact conversation wake while it
  stays open in its terminal; it makes `lf steer` say so at once. Waking
  chats means either holding every interactive launch (reverses #1966) or
  typing into a terminal lf cannot see. Is the sender's sentence enough, or
  should bare `lf` in an lf-created worktree start a held work session?
- **Idle Antigravity wake restarts `agy`.** In-TUI state that is not saved
  with the conversation (a mode cycled with shift+tab, a `/model` pick) is
  lost on a wake. Acceptable?
- **A typed-in terminal defers the steer** until the person's next submit,
  with no retry. A draft left in a pane nobody returns to holds its steers.
- **Why unviewed held terminals refused the paste was not isolated.** The
  plan deletes the check instead. If pass 1 falls back to repairing the
  paste, that cause has to be found first (log each refusing condition in
  `hosted.rs::wake_idle_prompt`).
- **LOO-1103** (inline steer display in the Antigravity TUI) is delivered by
  pass 2 here. Complete or abandon it at ship-review.
- Research files from this run, if still present: `/tmp/agyres_53194/`
  (saved Antigravity doc pages), `/tmp/agy_strings_50618.txt`.
