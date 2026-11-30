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

Steer on this Session (comment e6f4f545, 2026-11-29 15:39), quoting Jack:
"when you steer a session directly, it should ALWAYS wake an idle session
idly i think". The Task definition now reads: "Steering a Session directly
(`lf steer <session>`) must ALWAYS wake an idle Session — including live
chats, not just work sessions." This reverses the kickoff's "chats stay
unwoken".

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

Revised 2026-11-29 by realign from `scratch/concept-review.html` and the
chat direction above. The kickoff's rule stands; its mechanism for the idle
moment did not survive the review (see "Review findings and where each
went"), and chats are now woken too.

**One rule: lf never types into agy's TUI.** Steer text reaches Antigravity
through its documented surfaces only: hook replies and launch flags. The
paste path, its screen scrape and its retry loop are deleted, and no code
remains that writes input bytes to a held terminal on lf's behalf.

Two moments, one surface each, the same two every harness has:

| Moment | Surface | What the person sees |
|---|---|---|
| Inside a turn (after a tool, at a prompt) | `PreInvocation` reply, `injectSteps: [{"userMessage": …}]` | the steer, inline, as a message |
| Idle at the prompt, or reopening with steers waiting | the process that owns the `agy` child (the holder for a work session, the `lf` parent for a chat) ends it and starts `agy [--conversation <id>] -i <steers>` in the same terminal | the same pane or terminal repaints into a turn whose input is the steer |

`Stop` stays turn-end reporting only. A steer that lands while the final
answer streams waits the second or two for `Stop`, then wakes as a visible
turn. **Chosen for review** (review Q3 → 3a). Passed over: `Stop`
`decision: "continue"`, which hides the steer as a `systemMessage` (LOO-1103's
bug again), has a continuation cap, and races `context.rs` recording
`yielded = 1` and firing `After::TurnEnd` before the hook reply is built.

### The idle cycle

1. **Claim, don't take.** The server claims every steer the Session would
   read at a boundary with `steer::claim()` (Session, Task, `update:`,
   child notices, Wave, Repo; framed by kind as hooks frame them), with a
   lease long enough to cover the start. The claimed IDs go to the new child
   in `LF_LAUNCH_STEERS`; its first `PreInvocation` stamps them delivered and
   does not inject them again. A failed start lets the lease lapse, so the
   steers are read at the next boundary or wake. `take_steers_to_start` is
   not used here: it fires only on named steers (`steers.rs::naming()`
   excludes `update:%`, notices, Wave and Repo), stamps `delivered_at` before
   the spawn, and drops observation framing.
2. **No provider thread yet** (a fresh `lf task checkout -a agy` idle before
   turn 1, `provider_thread` NULL): omit `--conversation`; the first
   `PreInvocation` records the new conversation ID as today. Steer loading
   must not sit behind `native_session.rs:133`'s
   `if provider_session.is_some()`.
3. **The child is cycled in place.** **Chosen for review** (review Q2 →
   2b, reversing the review's recommendation): the owner of the `agy` child
   swaps it inside the same PTY, so the `TerminalId`, `lf resume` and a
   Desktop pane carry on with a repaint and no reconnect. A chat has no
   holder and no viewer to redirect; its `lf` parent can only cycle in
   place, so in-place is the one mechanism that covers both launch kinds.
   Passed over: `CloseReason::Continued` with CLI/Desktop/iOS reattach (the
   review's 2a). It works for holders already running at upgrade, but it
   would be a second mechanism beside the chat's in-place cycle. Held
   terminals started before the upgrade have no cycler. Their steers arrive
   at the next provider boundary until they next start.
4. **The ended child is a wake cycle,** recorded by its owner when it
   reports the exit: not a person's quit (`session.rs::quit_by_person` reads
   0/130 as one, which would disarm recovery), not a crash (143 would race
   `recovery.rs` and count toward `starts_since_turn`). The terminal never
   closes, so `wake.rs::hold`'s 2 s replay window does not arise.

### When the server may cycle an idle agy

- last boundary is `Stop` (`session_activity.yielded = 1`) and
  `open_tools = 0`. `antigravity.rs::hook_callback` maps `Stop`'s
  `fullyIdle: false` onto `open_tools = 1`, the column Claude's background
  tasks already use, so a running subagent or background shell is never cut
  off; the `fullyIdle: true` `Stop` that follows clears it and wakes.
- no printable or editing key (text, paste, `/`, Backspace, Enter) reached
  the held terminal since that `Stop`. The flag resets on turn start and on
  `Stop`. Esc, arrows, shift+tab, focus and mouse reports do not set it; a
  `2` pressed mid-turn to approve a sandboxed command is before `Stop` and
  does not count. A terminal adopted after a server restart starts clean.
  Key classification already lives in `transport/input.rs`.
- held (draft) means the steer stays pending and `lf steer` and
  `lf session steers` say why; the person's next submit delivers it inline
  through `PreInvocation`.

Known limit: a draft typed and fully backspaced away still reads as a draft
until the next submit. In-TUI state agy does not save (a shift+tab mode, a
`/model` pick) resets on a cycle.

**`-i` text. Chosen for review** (review Q4 → 4a): a short human-readable
header and the steer text, Task updates keeping their observation framing,
long text pointed to by file, the same rendering `PreInvocation` uses. Passed
over: raw text for a single short steer, framed otherwise; two renderings for
one concept.

### Chats

Direct steers wake idle chats on every harness. **Chosen for review:** a
chat wakes for the steers that start a stopped Session today
(`steers.rs::naming()`: its own, or its Task's when it is the Task's
primary conversation); Task updates, Wave and Repo steers still wait for
its next boundary. Alternative: wake chats for everything a work session
wakes for; passed over because the direction names direct steers and a
chat in someone's terminal turning over on every settled Graph run is a
larger change than asked.

A chat stays in the person's terminal with no holder, so lf stays out of
its byte path. What it lacks today is what makes a work session wakeable:

- **Turn reports.** Chat hooks read steers (`LF_BARE_STEER`) but report no
  boundaries, so `session_activity.yielded` is never set and
  `idle_conversation_candidates` never lists it. Chat hooks report
  `Stop`/turn start best-effort, as work-session hooks do; with no server
  they record a gap and the turn goes on.
- **A reach.** Each harness publishes the same reach in a chat as in a work
  session: Claude's inbox, OpenCode's and Pi's socket, Codex's private
  app-server (a Codex chat today launches the TUI with flags and no
  app-server; it launches the way a work session does, the TUI talking to
  its app-server directly). Antigravity: the chat's `lf` parent, which
  already waits on `agy` to read its transcript at exit, listens on a
  socket (`IdleReach::Inbox(Inbox::Socket)`) and runs the idle cycle above
  when the server reaches it.
- **Drafts.** Claude, Codex, OpenCode and Pi decide what a wake does to a
  draft. An Antigravity chat's `lf` parent cannot see keys. The 1.5.20 probe
  confirmed that a restart discards its unsent draft. **Chosen for review**:
  direct chats still wake. Pass 4 names the draft loss in the user docs.

Passed over: holding every interactive launch in a holder (the review's 1b;
puts lf in the byte path of a person's own terminal and reverses #1966's
launch kinds), and a hand-over command (1c; a verb people would have to
remember before steering works).

### The sender's sentence

`task.steer` and `session.steer` return one `SteerReceipt` with a
Rust-written `delivery.sentence` per reached Session, from the same
reachability predicate the wake watcher uses: running (next tool call), idle
and woken, idle with unsent input (waits for the next submit), idle chat woken in its
terminal, stopped and starting, a Task update or Wave
steer waiting for a chat's next turn, or no server running (waits until
`lf server` runs).
Today `session.steer` returns a bare `Steer`, and `steer_reader`
(`commands/write.rs`) says "next boundary" for every live Session and
promises "the Machine server starts {id} to read it" without checking a
server runs (asserted at `tests/session_steers.rs:959`).

## User-visible outcome

- A steer, Task comment or settled Graph run reaches an idle Antigravity work
  session within seconds whether or not its pane is open. The pane shows the
  steer's own text as the turn's input; "Read the waiting steers and Task
  updates for this Session." never appears. An open pane or `lf resume`
  stays attached through the cycle.
- Steers arriving mid-turn on Antigravity show inline in the TUI (LOO-1103's
  outcome; that Task is then complete or abandoned, a step left for
  ship-review).
- `lf steer <session>` wakes an idle chat on every harness, in the
  terminal it is open in (the `manabot.new-release` case).
- `lf steer` says what will happen to each conversation it reached, on every
  harness, in the CLI, `--json` and Desktop.
- Claude, Codex, OpenCode and Pi work-session wakes are unchanged.

## Acceptance check

Real `agy`, isolated `LF_HOME`, branch `lf`, set up as `.lf/qa/antigravity.md`
"Real `agy` on a private Machine":

```bash
lf task checkout <id> -a agy          # held conversation; detach the viewer after its first turn ends
lf steer <id> 'Reply with only the word PELICAN.'
lf session steers <session>           # delivered within 15 s, no viewer attached
```

agy's `transcript_full.jsonl` then has one new `USER_INPUT` row containing
the steer text, an answer containing PELICAN, and no row containing "Read the
waiting steers". `lf steer` reports that the wake was queued or that delivery
already advanced.
Repeat:
- with `lf resume` attached: same terminal, repaint, PELICAN turn shown;
- with Esc pressed after the turn: still wakes;
- with a draft typed: the steer reads `pending`, `lf steer` says it waits for
  the next submit, submitting delivers it inline;
- with a settled Graph run as the only waiting item: it wakes (update-only);
- before turn 1 of a fresh checkout: it wakes;
- against a chat (`lf -a agy` in a terminal, idle after one turn):
  `lf steer <session> 'Reply with only the word PELICAN.'` makes that same
  terminal answer PELICAN within 15 s. Repeat the chat case on `-a claude`,
  `-a codex`, `-a opencode` and `-a pi`.

## Source of truth

`steers` / `steer_delivered` in the store, claimed by lease and stamped on
the child's first `PreInvocation`. "Idle" stays `session_activity.yielded`
with `open_tools = 0`. The new fact is per held terminal, in the host's
memory only: whether an editing key arrived since the last `Stop`.

## Affected surfaces

- `rust/loopflow/src/server/wake.rs`: `wake` for Antigravity claims steers
  and cycles the child; `Waker`, `WakeNudge`, `DEFERRED_RETRY`,
  `REDRAW_RETRY` and the deferred flag go. `hold`'s dying-terminal window
  handled.
- `rust/loopflow/src/server/recovery.rs` and the exit report: a wake-cycle
  exit is neither quit nor crash.
- `rust/loopflow-execution/src/terminal_holder.rs`: the holder replaces its
  child in the same PTY on a cycle request.
- Chats: `harness/context.rs` and `lf/commands/context.rs` report turns.
  `harness/native_session.rs` cycles the Antigravity chat's child, and
  `harness/codex.rs` opens its private app-server. The idle query reads the
  live held terminal and `claim_chat_steers` shares the naming predicate
  used for stopped starts.
- `rust/loopflow-execution/src/steer.rs`: `IdleReach::Terminal` loses
  `prompt_ready`; `WAKE_PROMPT`, `PromptReady` and `ReopenSteers` go.
- `rust/loopflow-execution/src/harness/antigravity.rs`: `hook_reply` answers
  `userMessage`; `fullyIdle` → `open_tools`; reopen and cycle pass rendered
  steers to `-i`; `LF_LAUNCH_STEERS` confirmed on first `PreInvocation`.
- `rust/loopflow-execution/src/harness/native_session.rs`: steer loading for
  a start with no provider thread.
- `rust/loopflow-execution/src/transport/{hosted,registry,input}.rs`: the
  host answers "edited since `Stop`"; nothing injects input. No client
  changes: the `TerminalId` survives the cycle.
- `lf steer`, `session.steer` and `task.steer` → `SteerReceipt`; DTO fixture
  under `tests/fixtures/dto/` and each language's fixture test; Desktop
  prints the sentence where it sends steers.
- Docs: user-facing docs drafted in `docs/sessions.md` and
  `docs/agent-api.md` (review/keep aligned with implementation). Internal docs
  still to update in passes 3–4: `rust/loopflow/src/server/README.md`
  ("Waking an idle conversation"),
  `rust/loopflow-execution/src/harness/README.md`, `.lf/qa/antigravity.md`.
- Harness contract: `every_harness_wakes_its_idle_work_session` keeps
  covering all of `HarnessKind::ALL`; Antigravity's case asserts the steer
  text is the cycled child's `-i` and the `TerminalId` is unchanged. A chat
  case per member of `HarnessKind::ALL`: an idle chat steered by name takes
  a turn.

## Absent and error states

- Agent will not end, or the start fails: the lease lapses, the steer stays
  unread, the failure is `agent_sessions.start_failure` and one `logs/lf.log`
  line; the next boundary or steer tries again.
- Draft held: steer pending; `lf steer` and `lf session steers` say why.
- Server down: steers wait; `lf steer` says so; its first reading on return
  wakes, as today.

## Operational boundary

One Antigravity wake replaces the provider process in seconds. The server
uses store changes instead of the old two-second retry. The idle query reads
the unended-agent index and looks up each candidate's held terminal by ID.

## Security and privacy

No new outbound data, credentials or endpoints. Steer text moves from a hook
reply to argv (`-i`), where it was already visible for stopped Sessions.
The TOS position is the rule above; consumer-plan use of `agy` under any
third-party launcher remains "not supported" by Google's FAQ whichever
surface is used, and that is not changed here. `lf security-review` is not
needed.

## Exclusions

- Waking chats for Task updates, Wave or Repo steers.
- Claude, Codex, OpenCode and Pi work-session delivery.
- Showing pending steers in Desktop's pane chrome.

## What goes

- `antigravity.rs::prompt_ready`, `prompt_empty` and
  `prompt_ready_accepts_only_empty_idle_prompt`.
- `hosted.rs::wake_idle_prompt`, `registry.rs::wake_idle_prompt`,
  `Command::WakePrompt`, `PromptWake`, `WakeTerminal`, `WAKE_PROMPT_TIMEOUT`,
  and `wake_idle_prompt_guards_against_drafts_typing_and_open_pastes_but_ignores_mouse_and_focus`
  (its key-versus-report cases move to the "edited since `Stop`" test).
- `steer.rs::WAKE_PROMPT`, `PromptReady`, `ReopenSteers`;
  `wake.rs::WakeNudge`, `Waker`'s redraw retries, `Watcher::deferred`,
  `wake_nudge_wakes_waiting_watcher_without_a_revision_move`.
- The `ghostty_vt` accessors added only for the scrape (`at_ground`,
  `bracketed_paste`, cursor) if nothing else reads them.
- `.lf/qa/antigravity.md` "Waking an open, idle conversation" is rewritten
  for the cycle; "Checking inline steer display" records the 1.5.20 result.

Must survive: steers are never lost and at most repeated; a steer arriving
mid-turn is delivered at the next tool boundary; a second steer during a
woken turn adds no second start.

## Review findings and where each went (concept review of `c01f8abb99`)

Pass 7's fixes are built (`b066894e7`). The re-review at `9d2e5b637f`
found, each confirmed against the code at HEAD:

| Finding | Place |
|---|---|
| f1: two clocks. `CLAIM_SECS = 15` (`sqlite/steers.rs:525`) lapses while the holder keeps a cycle armed for `2 * CYCLE_GRACE` = 20 s (`terminal_holder.rs:845`). A retry at 15–20 s re-claims, gets `CycleSkipped`, and `release_launch_steers` deletes the armed steer's `steer_delivered` row. `deliver_session_steers` (`sqlite/steers.rs:1089`) is `UPDATE`-only, matches 0 rows, and the opening `PreInvocation`'s following `steer::claim` injects the same steer again in the turn that opened with it | Pass 8 |
| f1b: between 15 and 20 s the receipt says "could not start" while the holder is still committed | Pass 8 (same fix) |
| f2: `ChatWake` (`native_session.rs:804–885`) drops only `reply` at 10 s; `replacement` stays `Some`, so later `wake.request`s are never accepted (each blocks the watcher for `TURN_START_DEADLINE`) and a later clean `/exit` respawns agy with the stale steer | Pass 8 |
| f3: `Delivery::StartFailed` (`engine/steer.rs`) prints raw `start_failure`, leaking "Waiting for a harness: "; `ops::recovery::start_failure_reason` already strips it for `lf session list` | Pass 8 |
| f3b: a late held replacement never clears `start_failure` until its turn ends; `ChatWake` clears at spawn | Pass 8 |
| f3c: a stopped Session with an old `start_failure` reports it on a fresh steer that is about to retry | Pass 8 |
| `transport/README.md:59–60` still says chats report no turn boundaries | Pass 8 (docs) |
| Q1: Antigravity chats lose an unsent draft on wake | 1a kept (built) |
| Reopened-start intake on three paths | Deferred findings |

Pass 8 fixes, from the review's recommendations:

1. `deliver_session_steers` upserts (`INSERT … ON CONFLICT DO UPDATE SET
   delivered_at = COALESCE(delivered_at, unixepoch())`), so confirming
   `LF_LAUNCH_STEERS` cannot miss. Test: a launch steer whose claim row was
   deleted is confirmed and not injected a second time.
2. One clock for a held wake. **Chosen for review:** `CycleReadiness`
   reports `Cycling` while the holder has a replacement armed, so
   `wake::cycle` neither re-claims nor releases, and the receipt says "is
   picking it up" until the replacement spawns. Passed over: a launch-sized
   lease, which hides the race behind a second constant that must outlast
   `2 * CYCLE_GRACE`.
3. The replacement's opening hook clears `start_failure` when it confirms
   launch, as `ChatWake` does at spawn. A 10 s holder timeout is not written
   as a start failure while the replacement stays armed.
4. `Delivery::StartFailed` goes through `start_failure_reason`. A stopped
   Session the server is about to retry says it is starting, not the old
   failure; `lf session steers` shows the failure once the retry fails.
5. `ChatWake` gets the holder's model: **Chosen for review** (Q2 → 2a, the
   review's recommendation). At `2 * CYCLE_GRACE` the chat's `lf` parent
   SIGKILLs the old agy and opens the replacement into the steer. Passed
   over 2b (disarm at 10 s and leave the old process running): two models
   for one Antigravity wake. Either way a later `/exit` must quit.
6. Fix `transport/README.md:59–60`.

## Passes

1. **Real agy 1.5.20 probe complete** in `38726723c`. [Results](agy-probe.md).
2. **In-place cycle and recovery verified** in `57ab143bf`.
3. **Held Antigravity wakes and inline steers implemented** in `5ac73e504`. [Results](agy-probe.md#held-work-session-acceptance).
4. **Direct steers wake live chats on all five harnesses** in `1258536a62`. [Results](agy-probe.md#direct-chat-acceptance).
5. **CLI, server and Desktop report each Session's steer delivery** in `291dcafeb3`. [Results](agy-probe.md#receipt-acceptance).
6. **Late Antigravity exits recover and waiting steers say why** in `c1661d7df` and `895cb6a29`. [Results](agy-probe.md#late-exits-and-waiting-reasons).
7. **Held wakes survive timeout, and pending receipts include active claims** in `b066894e7`. [Results](agy-probe.md#held-wake-recovery-and-receipts).
8. **One wake lifecycle on both Antigravity surfaces.** Next. Delivers the
   six fixes above. Teaches whether the slow-exit and wedged-chat paths hold
   with one clock: holder fixture with a child that exits at 16 s and a
   second steer at 15 s (steer delivered once), chat fixture with a child
   that ignores SIGTERM (replacement at 20 s, later `/exit` quits), and a
   receipt for a login-failed stopped Session.

A chat's turn reports are best-effort. When a Stop could not reach the
server, its receipt has no stored idle reading for that turn.

Done when the acceptance check passes on real `agy` and the three lagging
cases above cannot recur: an idle, unviewed Antigravity conversation answers
a steer in seconds, showing the steer itself, and an idle chat steered by
name answers in the terminal it is open in.

Demo: open an Antigravity Task conversation in Desktop, switch to another
pane, run `lf steer <ID> 'Reply with only the word PELICAN.'` from a
terminal. `lf steer` reports the queued wake or the delivery it recorded.
Switch back. The same pane shows
the steer as the turn's input and PELICAN under it. Then the same with a
bare `lf -a agy` chat in a plain terminal: `lf steer <session> …` from
another, and the chat's terminal answers.

## Deferred findings

- **Real held Antigravity wake before the first native thread.** The holder
  fixture covers this case. The real checkout ran its status turn and selected
  a conversation before the first steer could be sent.
- **Stopped starts on Claude, Codex, OpenCode and Pi, and chats,** still go
  through `take_steers_to_start` (named steers only, stamped before spawn,
  `render_complete`). Moving every reopened start onto the lease-confirmed
  `claim_launch` + `render()` removes the `native_session.rs:148`
  Antigravity branch, the `codex.rs:1209` chat branch, `take_steers_to_start`
  and `render_complete`. A separate Task, about half a day. Rename
  `LF_BARE_STEER` (batch only now) in the same change.
