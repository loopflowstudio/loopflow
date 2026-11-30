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
- **Grace for the outgoing child.** Ten seconds for the holder's cycle reply.
  A later clean exit is recorded as a failure so recovery can start the
  conversation. A chat still opens the replacement when its child exits.
  The macOS in-place probe took 0.97 s to reap agy 1.5.20.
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
- **Receipts with multiple readers** (review Q3 → 3a). One or two Sessions
  print their lines; three or more summarize counts by state.
  `delivery.sessions` keeps every line. The receipt reports what the Machine
  sees at the time of the read.
- **Pending reason in the Session's list** (review Q2 → 2a, supersedes the
  draft-only note). `SessionSteerPage.waiting` carries the reason for every
  hold, in text and `--json`. This is a wire change; settle before ship.
- **Antigravity chat drafts** (review Q1): 1a kept, the built behavior.
- **Wedged agy after a wake** (review of `080ee23ba9`, Q2 → 2a). The cycle
  stays committed past `CYCLE_GRACE`; the signalled child is SIGKILLed at a
  second deadline and replaced in the same pane. Alternative 2b hands input
  back to the old process and loses Wave/repo panes on a late exit.
- **Claims after a skipped cycle.** A holder refusal before SIGTERM releases
  only that attempt's claims. The next hook can read them immediately. A
  timeout leaves the claims with the armed replacement.
- **Wedged Antigravity chat** (review of `c01f8abb99`, Q2 → 2a). `ChatWake`
  SIGKILLs at `2 * CYCLE_GRACE` like the holder. Alternative 2b disarms at
  10 s and leaves the old agy running.
- **Held wake clock** (review of `c01f8abb99`, f1). `CycleReadiness::Cycling`
  rather than a longer launch lease.
- **Holder protocol upgrade.** Revision 4 reports the armed replacement.
  Terminals from older holders stay attached and read steers in their hooks
  until reopened. Revision 3 holders can still finish cycles already armed.
- **Stopped start receipt.** Use the existing wake watcher's cursor to
  recognize a newly queued retry. The Session's pending page shows the
  recorded failure after the watcher tries the launch.
- **Armed chat wake and the old exit code** (review of `e4c041003f`, f1).
  Any exit after SIGTERM opens the steer except Ctrl+C or a lost
  attachment, as in the holder. A `/exit` typed in the same instant as a wake
  reopens into the steer.
- **Registry callers.** This pass treats the unpublished Rust registry's
  start type as internal to the workspace. The holder's JSON is the
  compatibility surface for processes already running.
- **`lf task checkout -a agy` says "--agent has no effect"** (QA at
  `0e00692edd`) while it starts the Task's conversation on agy. Pre-existing
  (`bin/lf.rs:1952`, `may_launch_agent`); outside this Task.
- **A chat wake can cycle agy under its folder-trust dialog** (QA). agy runs
  `-i` turns beneath the unanswered dialog, so lf sees a finished turn and
  the replacement shows the dialog again. The steer was delivered; left as is.
