# LOO-1133: steers reach idle Antigravity conversations, as the steer itself

## What was asked

Task brief: "steering still doesnt seem to actually wake sessions, or at least
antigravity sessions -- unless its because manabot.new-release was an old
session".

Added by Task comment (2026-11-29 15:22): "Also fix Antigravity steering
delivery so steers do not all appear as the generic `WAKE_PROMPT` ("Read the
waiting steers and Task updates for this Session.") pasted into the TUI, and
instead arrive directly/automatically like Claude and Codex. Check overlap
with unstarted Task LOO-1103 (inline display of Antigravity hook
steers/updates)."

Added by Task comment (15:22): "Constraint: Antigravity TOS appears to
prohibit being directly driven by Claude or Codex (or third-party
harnesses/agents puppeting it). Keep the wake/steer delivery design careful
about TOS compliance." and "stay within supported user-facing/hook mechanisms
rather than anything that looks like Claude/Codex directly driving
Antigravity."

## What the Machine showed (2026-11-29, store `~/.lf/loopflow.db`, lf 0.16.0+ef2e7c8d3)

Three separate things are wrong. Only the first is about that one Session.

1. **`manabot.new-release` is a chat, and chats are never woken.**
   `session_b1297902…` ("Release 0.2.x & 0.3.0", agy) was started by bare `lf`
   in a zsh on 2026-11-24: no Task, no `held_terminal_id`, `LF_BARE_STEER` in
   its environment. Its age is not the cause; a chat started today behaves the
   same on every harness (`docs/sessions.md`: "Chats are never woken while
   idle"). Its three named steers waited until someone typed there:
   saved 11-27 10:32 → read 17:25; saved 11-27 14:49 → read 17:25; saved
   11-29 15:10:00 → read 15:18:51. The sender (an agent in the MTG-523
   conversation, relaying direction) was told nothing about the wait.
   A *stopped* chat steered by name is started in a held terminal
   (`server/wake.rs::start_stopped`); a live idle one gets nothing.

2. **Held Antigravity work sessions that nobody is viewing do not wake until
   their pane is opened.** Steer-to-delivery lag today for held agy Sessions
   is 0–8 s in 30 of 37 deliveries. The rest:
   - LOO-1128 conversation (`2cd44b6b…`): Task updates saved 09:59 and 10:01,
     wake paste at 15:22:16 (5.4 h). Idle since 09:02:49 per agy's transcript.
   - `616ae857…`: saved 07:28, paste 11:45:24; the person typed
     `/ship-review` there at 11:46:17.
   - MTG-523 conversation (`88316cd8…`): saved 11:13 and 11:15, paste
     11:25:59; the person typed at 11:26:22. Again 14:54 → 14:59.
   Each late paste lands seconds before the person's first keystroke, so
   attaching a viewer is what made the terminal "ready". The server
   (pid 35480, up since 11-28 09:11) started all three, so this is not a
   restart or an old launch. `logs/lf.log` has nothing: `WakeTerminal::NotReady`
   and `Absent` are silent, and the watcher retries every 2 s forever.
   The refusing condition is one of the nine in
   `transport/hosted.rs::wake_idle_prompt` plus
   `harness/antigravity.rs::prompt_ready` (a screen scrape of `───`/`>`/`───`
   and `? for shortcuts`). A probe of real agy 1.5.20 in a private PTY (no
   prompt sent) shows the startup idle screen does match the scrape, focus
   reports change nothing (agy never enables mode 1004), so the cause is in
   the post-turn or unviewed state and was not isolated. The design below
   removes the check instead of repairing it.

3. **When a wake does work, the conversation shows a line nobody wrote.** The
   transcript gains `USER_INPUT` "Read the waiting steers and Task updates for
   this Session." and the steer itself arrives as a `SYSTEM_MESSAGE`
   (`hook_reply` → `injectSteps[].systemMessage`), which the TUI does not
   draw. That is LOO-1103's subject.

## What agy 1.5.20 offers (docs: antigravity.google/docs/hooks.md, and the same text embedded in the binary)

- Hook events: `SessionStart`, `PreToolUse`, `PostToolUse`, `PreInvocation`,
  `PostInvocation`, `Stop`. No idle, timer or notification event. "Hooks run
  synchronously and block the agent loop"; only `type: "command"`.
- `injectSteps` step types: `systemMessage`, `userMessage` (plain string),
  `ephemeralMessage` (deprecated), `errorMessage`. `.lf/qa/antigravity.md`
  already records that on 1.5.17 a hook `userMessage` "did appear in the
  terminal and wrote a `USER_INPUT` row with source `SYSTEM_SDK`".
- `Stop` reply: `decision: "continue"` "to block the stop and re-enter the
  loop"; `reason` is "Injected as a system message if continuing". Capped
  "after a configurable number of consecutive continuations". Its input
  carries `fullyIdle` and `continuationActive`.
- Nothing documented lets a local program submit to a running TUI: no socket;
  `agy acp` is its own process; Remote Control is a cloud tunnel with no API;
  `agentapi send-message` is documented for the Antigravity App only.
- Terms (antigravity.google/terms): "Using third party software, tools, or
  services to access the Service (e.g. using OpenClaw with Antigravity OAuth)
  is a breach of this Agreement." FAQ: "Wrapping `agy` inside third-party
  coding agents or applications, or automating account rotation, is not
  supported under consumer plans." No Google text separates hooks or launch
  flags from synthetic keystrokes; reported bans name third-party tools or
  proxies using Antigravity OAuth and quota, none name the unmodified binary.

## Design (choices made here are marked **Chosen for review**)

**One rule: lf never types into agy's TUI.** Steer text reaches Antigravity
through its documented surfaces only: hook replies and launch flags. This is
the line the TOS comment asks for, drawn so it cannot be crossed by accident:
the paste path, its screen scrape and its retry loop are deleted, and no code
remains that writes input bytes to a held terminal on lf's behalf.

Three moments, one surface each:

| Moment | Surface | What the person sees |
|---|---|---|
| Inside a turn (after a tool, at a prompt) | `PreInvocation` reply, `injectSteps: [{"userMessage": …}]` | the steer, inline, as a message |
| Turn ending with steers waiting | `Stop` reply, `decision: "continue"`, steer as `reason` | the turn goes on with the steer |
| Idle at the prompt | lf ends the idle `agy` and continues the same conversation with the rendered steers as its opening prompt (`agy --conversation <id> -i <steers>`) | the pane restarts into a turn whose input is the steer |

**Chosen for review: idle wake is "continue with the steers", not a paste.**
It is the path a stopped conversation already takes when steered by name
(`start_stopped` → `session.continue`; `.lf/qa/antigravity.md` "Steering a
quit conversation": the steer is "the next `USER_INPUT` row"). An idle
conversation becomes the same case one step earlier: stop it, then start it.
Reopening with waiting steers (`ReopenSteers::PromptHook`, today
`-i WAKE_PROMPT`) passes the rendered steers the same way, so all three
entries to an idle agy conversation read identically and `WAKE_PROMPT` has no
caller left.

When the server may end an idle agy:
- its last recorded boundary is a `Stop` (`session_activity.yielded = 1`),
  and that `Stop` said `fullyIdle` when the field is present, so no
  background task or subagent is cut off;
- no keystroke has reached the held terminal since that turn began (the host
  relays viewer input and already separates keys from mouse and focus
  reports in `transport/input.rs`). Anything typed, a draft or an open menu,
  leaves the steer for the person's next submit, where `PreInvocation`
  delivers it inline. A host that adopted the terminal after a server restart
  has no input history and treats it as typed-in until the next turn.
No screen is read. An unviewed terminal has no keystrokes, so finding 2's
cases wake at once.

Passed over:
- *Repair the paste* (find the refusing condition, log it, paste the steer
  text instead of `WAKE_PROMPT`). Smaller diff and keeps the process, but it
  is the scrape's third round (#2045, the 1.5.17 mode-hint fix, now this),
  it stays silent when agy's screen changes, and agent-written text typed
  into the TUI is the thing the TOS comment rules out.
- *Hold the `Stop` hook open as a long poll.* Pure hook, but the turn never
  ends: the pane reads as working, typing queues behind a blocked hook, and
  hook timeouts and the continuation cap end it anyway.
- *Have the model arm a background `lf` waiter each turn* (agy wakes the
  agent when a background command finishes). Depends on the model re-arming
  every turn, non-daemon background tasks hold the person's queued messages,
  and `lf` fails inside agy's command sandbox.
- *Remote Control or `agy acp`.* Cloud-routed with no API; and a second
  process that cannot join a live TUI.

**Chosen for review: chats stay unwoken; the sender is told at once.**
`lf steer <session>` (and the Task and `--json` forms) answers with one
sentence per reached Session, written once in Rust and carried on the wire:
running ("reads it after its next tool call"), idle and woken, stopped and
starting, or, for a live chat, "open as a chat in a terminal; it reads this
when someone next types there. Quit it and this steer starts it in a held
terminal." An agent relaying direction then reports the wait in the same
turn instead of the person finding it nine minutes or seven hours later.
Passed over:
- *Run every interactive launch in a holder* so chats wake like work
  sessions. It reverses #1966's four launch kinds (three weeks old) and the
  2026-11-05 direction that lf stays out of the byte path of a person's own
  terminal.
- *Restart an idle chat in place from its `lf` parent.* lf does not see a
  chat's screen or input, so it cannot tell an empty prompt from a draft.
- *`TIOCSTI` into the chat's tty.* Synthetic keystrokes, blind to drafts,
  disabled on many Linux kernels.

## User-visible outcome

- A steer, Task comment or settled Graph run reaches an idle Antigravity work
  session within seconds whether or not its pane is open. The pane shows the
  steer's own text as the turn's input; "Read the waiting steers and Task
  updates for this Session." never appears.
- Steers arriving mid-turn on Antigravity show inline in the TUI (LOO-1103's
  outcome; that Task is then complete or abandoned, a step left for
  ship-review).
- `lf steer` says what will happen to each conversation it reached.
- Claude, Codex, OpenCode and Pi wakes are unchanged.

## Acceptance check

Real `agy`, isolated `LF_HOME`, branch `lf`, set up as `.lf/qa/antigravity.md`
"Real `agy` on a private Machine":

```bash
lf task checkout <id> -a agy          # held conversation; detach the viewer after its first turn ends
lf steer <id> 'Reply with only the word PELICAN.'
lf session steers <session>           # delivered within 15 s, no viewer attached
```

agy's `transcript_full.jsonl` for the conversation then has one new
`USER_INPUT` row whose content is the steer text, an answer containing
PELICAN, and no row containing "Read the waiting steers". `lf steer` printed
that the conversation was idle and woken. Repeat with a viewer attached and a
draft typed: the steer reads `pending` and `lf steer` says it waits for the
next submit; submitting the draft delivers it inline. Repeat against a chat
(`lf default -a agy` in a worktree): `lf steer <session>` prints the chat
sentence and nothing is started.

## Source of truth

`steers` / `steer_delivered` in the store, claimed and stamped as today.
"Idle" stays `session_activity.yielded`. The new fact is per held terminal,
in the host's memory only: whether a key arrived since the current turn
began.

## Affected surfaces

- `rust/loopflow/src/server/wake.rs`: `wake` for a held-terminal harness
  stops the agent and continues the Session with its steers; `Waker`,
  `WakeNudge`, `DEFERRED_RETRY`, `REDRAW_RETRY` and the deferred flag go.
- `rust/loopflow-execution/src/steer.rs`: `IdleReach::Terminal` loses
  `prompt_ready`; `WAKE_PROMPT` and `PromptReady` go.
- `rust/loopflow-execution/src/harness/antigravity.rs`: `hook_reply` answers
  `userMessage`; a managed `Stop` with steers waiting answers
  `decision: "continue"`; reopen passes rendered steers to `-i`.
- `rust/loopflow-execution/src/transport/{hosted,registry,input}.rs`: the
  host answers "typed since the turn began" and nothing injects input.
- `lf steer` and its `--json` receipt gain the per-Session sentence; DTO
  fixture under `tests/fixtures/dto/` and each language's fixture test.
  Desktop prints the same sentence where it sends steers.
- Docs: `docs/sessions.md` ("Steer and wake idle conversations"),
  `rust/loopflow/src/server/README.md` ("Waking an idle conversation"),
  `rust/loopflow-execution/src/harness/README.md`, `.lf/qa/antigravity.md`.
- Harness contract: `every_harness_wakes_its_idle_work_session` keeps
  covering all of `HarnessKind::ALL`; Antigravity's case asserts the steer
  text is the continued conversation's opening prompt.

## Absent and error states

- Agent will not end, or the continue fails: the steer stays unclaimed, the
  failure is `agent_sessions.start_failure` and one `logs/lf.log` line, as
  for a stopped Session today; the next boundary or steer tries again.
- Typed-in terminal: steer pending; `lf steer` and `lf session steers` say
  why.
- Server down: steers wait; its first reading on return wakes, as today.
- A server-ended agy must not read as a crash (no recovery restart racing the
  continue, no `starts_since_turn` count) nor as ended by the person (which
  would stop recovery from ever restarting it).

## Operational boundary

One wake costs an `agy` exit and start (seconds) and one process, no polling:
the 2 s deferred retry loop is removed, which also ends the store reads it
caused for every busy terminal. The idle-candidate query is unchanged.

## Security and privacy

No new outbound data, credentials or endpoints. Steer text moves from a hook
reply to argv (`-i`), where it was already visible for stopped Sessions.
The TOS position is the rule above; consumer-plan use of `agy` under any
third-party launcher remains "not supported" by Google's FAQ whichever
surface is used, and that is not changed here. `lf security-review` is not
needed.

## Exclusions

- Waking live chats, on any harness.
- Claude, Codex, OpenCode and Pi delivery.
- Showing pending steers in Desktop's pane chrome.

## What goes

- `antigravity.rs::prompt_ready`, `prompt_empty` and
  `prompt_ready_accepts_only_empty_idle_prompt`.
- `hosted.rs::wake_idle_prompt`, `registry.rs::wake_idle_prompt`,
  `Command::WakePrompt`, `PromptWake`, `WakeTerminal`, `WAKE_PROMPT_TIMEOUT`,
  and `wake_idle_prompt_guards_against_drafts_typing_and_open_pastes_but_ignores_mouse_and_focus`
  (its key-versus-report cases move to the "typed since the turn began"
  test).
- `steer.rs::WAKE_PROMPT`, `PromptReady`; `wake.rs::WakeNudge`, `Waker`'s
  redraw retries, `Watcher::deferred`, `wake_nudge_wakes_waiting_watcher_without_a_revision_move`.
- `ReopenSteers::PromptHook` if both variants now do the same thing.
- The `ghostty_vt` accessors added only for the scrape (`at_ground`,
  `bracketed_paste`, cursor) if nothing else reads them.
- `.lf/qa/antigravity.md` "Waking an open, idle conversation" is rewritten
  for the new path; "Checking inline steer display" records the 1.5.20 result.
Must survive: steers are never lost and at most repeated; a steer arriving
mid-turn is delivered at the next tool boundary; a second steer during a
woken turn adds no second start.

## Passes

1. **Prove the three surfaces on real agy 1.5.20** (could sink the plan).
   Shows: a `PreInvocation` `userMessage` is drawn inline and read by the
   model; a `Stop` `decision: "continue"` re-enters the loop with the reason
   visible to the model, and what the cap is; an idle held `agy` ends cleanly
   on the signal chosen, `session.continue` with steers in `-i` picks the
   same conversation up, an attached viewer (`lf resume`, and a Desktop pane)
   follows to the continued conversation without the person doing anything,
   and recovery neither double-starts nor gives up on it. If a viewer cannot
   follow a restart, the restart happens inside the same held terminal (the
   holder replaces its child) rather than in a new one; if agy cannot be
   ended and continued without losing conversation state, this plan is wrong
   and the paste is repaired instead, with every refusal logged.
2. **Antigravity delivery through hooks and continue**: the table above, the
   typed-since-turn-began fact, deletion of the paste path, harness contract
   test, docs and QA notes.
3. **The sender's sentence**: `lf steer` output and wire field for every
   harness and launch kind, DTO fixtures, Desktop.

Done when the acceptance check passes on real `agy` and the three lagging
cases above cannot recur: an idle, unviewed Antigravity conversation answers
a steer in seconds, showing the steer itself.

Demo: open an Antigravity Task conversation in Desktop, switch to another
pane, run `lf steer <ID> 'Reply with only the word PELICAN.'` from a
terminal. `lf steer` prints "idle; woken". Switch back: the pane shows the
steer as the turn's input and PELICAN under it.
