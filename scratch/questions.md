# Open questions (LOO-1133)

Assumptions taken while nobody was in the conversation; each is reversible.

- **Which steers wake a chat.** Taken: those that start a stopped Session
  (`steers.rs::naming()`: its own, or its Task's for the Task's primary
  conversation). Task updates, Wave and Repo steers wait for its next turn.
  Jack's words: "when you steer a session directly, it should ALWAYS wake an
  idle session idly i think".
- **Antigravity chats cycle over a draft.** The chat's `lf` parent cannot
  see keys. In 1.5.20 an unsent draft disappears across SIGTERM and
  `--conversation`, even without `-i`. The plan's direct chat wake still
  takes precedence. Name the loss in the user docs when implementing it.
- **In-place cycle (2b) over viewer-follow (2a).** Chats force in-place;
  one mechanism for both. Pass 3 removes synthetic input at upgrade. A
  holder that predates cycling delivers steers at the next provider boundary
  until the conversation reopens.
- **Grace for the outgoing child.** The holder gives SIGTERM three seconds
  before reporting a failed cycle. The macOS in-place probe took 0.97 s to
  reap agy 1.5.20.
- **Idle Antigravity wake restarts `agy`.** In-TUI state not saved with the
  conversation (a shift+tab mode, a `/model` pick) is lost on a wake.
- **A held terminal with a draft defers the steer** until the next submit,
  with no retry.
- **Why unviewed held terminals refused the paste was not isolated.** If
  pass 1 falls back to repairing the paste, find it first (log each refusing
  condition in `hosted.rs::wake_idle_prompt`).
- **LOO-1103** (inline steer display in the Antigravity TUI) is delivered by
  pass 3 here. Complete or abandon it at ship-review.
- Research files from the kickoff run, if still present:
  `/tmp/agyres_53194/`, `/tmp/agy_strings_50618.txt`.
- **Receipts with multiple readers.** `delivery.sentence` joins the Session
  lines for the CLI and page dock. `delivery.sessions` lists each of those
  lines with its Session ID. The receipt reports what the Machine can see
  at the time of the read, including claims and deliveries that raced it.
- **Pending reason in the Session's list.** `lf session steers` adds the
  text reason for a held draft. The sender's receipt explains the other
  wake and wait states. The paged delivery history keeps its wire shape.
