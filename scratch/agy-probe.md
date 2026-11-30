# Antigravity 1.5.20 wake probe

November 29, 2026. Ran the installed `agy` in disposable workspaces and
PTYs. Prompts went through `-i` and workspace hooks. Continuation used
`--conversation`. The one typed draft stayed unsubmitted.

- An idle `agy` handled SIGTERM and exited with status 0 in 0.11–0.21 s
  across the initial, resume, and resumed-turn processes. A fresh PTY
  showed the first prompt about 0.23 s after starting the resumed process.
- A separate Mac probe left the master open. After the first process
  exited, the old slave descriptor answered `ENOTTY` to `tcsetattr`.
  Reopening the same slave device gave the replacement process its
  controlling terminal via `setsid` and `TIOCSCTTY`. On that PTY, exit
  took 0.97 s, the next input painted 1.27 s later, and the turn settled
  6.32 s after SIGTERM. Keep the master and reopen the slave after exit.
- `agy --conversation <id> -i <text>` kept the conversation ID. Its first
  prompt displayed both lines verbatim. The transcript recorded one
  `USER_INPUT` with source `USER_EXPLICIT`. The model answered
  `CEDARQUARTZ`, a word provided only in the earlier process's turn.
- `PreInvocation` injecting `userMessage` displayed the full hook text on
  screen. The model answered `ZIRCONMOTH` as the hook requested. The
  transcript recorded a `USER_INPUT` with source `SYSTEM_SDK`. The
  following `Stop`'s `lastUserInput` was the hook message. Match stops to
  their conversation and process, since that field can change inside a
  turn. Send only the steer text as `userMessage` and keep the context
  block in a `systemMessage`. Account for `SYSTEM_SDK` in the transcript
  reader, which currently treats each `USER_INPUT` as a turn start.
- A sandboxed `sleep 18` started with `WaitMsBeforeAsync: 100` produced
  `Stop(fullyIdle: false)` after the model's initial reply. After the
  command finished, agy invoked the model again at `invocationNum: 0`
  and reported `Stop(fullyIdle: true)`.
- The visible draft disappeared after SIGTERM and `--conversation`
  without `-i`. A direct Antigravity chat wake therefore discards the
  draft under the chosen design. Held work sessions still need the
  input guard.

Current chat endpoints from launch code. Claude sets
`crossSessionInbound: "accept"` only on managed launches. OpenCode and Pi
only open a wake socket for a work session. Codex opens the private
app-server only on managed launches. Antigravity reaches only a held
terminal today. Bare chat hooks read steers from the store and omit
server turn reporting.

Relevant source paths are `harness/context.rs`, `harness/codex.rs`, and
`harness/antigravity.rs` in `rust/loopflow-execution/src/`.
[CLI command reference](https://antigravity.google/docs/cli/reference/),
[hooks](https://antigravity.google/docs/hooks.md).

## Held work session acceptance

November 29, 2026. Antigravity 1.5.20, branch `lf`, isolated Machine and
repository. The unattended PELICAN turn finished in 6.08 s. KINGFISHER
finished in 7.07 s with the original viewer attached after Esc. Both turns
kept the TerminalId and conversation ID, changed the provider PID, and wrote
the steer once as the opening `USER_INPUT`. Neither wrote the former
trigger prompt. With a draft the PID stayed put and the steer remained
undelivered. Submitting it displayed HERON inline and wrote a
`SYSTEM_SDK` input in the same turn. A Graph settling at an interactive
step also opened a turn with its Task update as input.

Thirteen focused tests passed, including the CLI holder and reopen fixtures,
the five-harness work-session contract, inline transcript attribution, and
the indexed steer and idle reads. The contract includes a holder with no
provider thread. Real CLI verification of that case remains deferred.
Opening the prepared Task with an empty request still ran its status turn
and selected a conversation before the first steer. The existing CLI steer
reply still reports “reads it at its next boundary”. The receipt is pass 5.

## Direct chat acceptance

November 29, 2026. Branch `lf`, private Machine and plain terminals. One
`lf steer <session>` opened a turn in the same terminal on every installed
harness. All five kept the Session and provider conversation and recorded
delivery.

| CLI | Model | Steer to reply |
|---|---|---:|
| Antigravity 1.5.20 | Signed-in Gemini | 6.31 s |
| Claude Code 2.1.332 | Signed-in Claude | 2.05 s |
| Codex 0.172.0 | Signed-in Codex | 2.16 s |
| OpenCode 2.0.32 | Scripted local model | 0.70 s |
| Pi 1.6.0 | Scripted local model | 0.44 s |

OpenCode and Pi hit the free usage limit on the hosted endpoint and were
rechecked with their installed TUIs against a local model. The five-harness
server and launch contracts, Antigravity CLI wake and held terminal
regression, and the indexed store reads passed. The sender still says
“reads it at its next boundary” until pass 5.

With a visible unsent draft, Antigravity replied in 9.88 s in the same
terminal and conversation. The provider PID changed. The old draft stayed
in terminal scrollback and was absent from the new input and native
transcript after pressing Enter.

## Receipt acceptance

November 29, 2026. Real Antigravity chat on a private Machine. A repository
steer reported “is an idle chat and reads it on the next turn.” A direct
steer reported “is an idle chat queued to wake in its terminal.” The next
turn settled 8.05 s after the direct steer. The Session and native
conversation were the same, the provider PID changed, and
`lf session steers --json` recorded delivery of the ID in the receipt.

With 10,000 finished and 300 unfinished synthetic Session rows, five CLI
saves with receipts had medians of 489 ms for a repository steer and
457 ms for a direct Session steer. The fixture exercised the SQLite
candidate reads and CLI overhead with the Machine server absent.

Twenty-five focused Rust checks passed, including the receipt schema,
indexed reads, draft hold, the two five-harness wake contracts, and the
held and chat Antigravity CLI fixtures. Twenty-six headless Swift checks
passed, including Desktop's review-page receipt and server protocol fixtures.

## Late exits and waiting reasons

Twenty-nine focused Rust checks and 78 Swift DTO and protocol checks
passed. The holder fixture released a child to exit with status zero
after the cycle timeout. The existing reader got exit status 1. The chat
fixture released its child after the recorded timeout and saw the same
invocation reopen the conversation and deliver the steer. The unviewed
work-session fixture also answered in the same terminal.

Real Antigravity 1.5.20 woke in the same chat terminal and conversation,
with recorded delivery and the unsent draft absent from the new composer
and transcript. The run took 14.20 s including the draft check. Two new
real work-session probes did not reach their first idle turn within 25 s
and 30 s. The second still showed the initial Task status turn, before the
probe would send a steer. The earlier real work-session readings are above.

On a private store with 10,000 historical Sessions and 3,000 unrelated
steers, five offline CLI page reads had a median of 83 ms. The SQLite
plan test found indexed reads with both cold planning and the recorded
Machine statistics.

## Held wake recovery and receipts

Eleven focused tests passed. One holder child exited after the ten-second
reply and one ignored SIGTERM until SIGKILL. In both cases the original
reader saw the replacement and the replacement received the queued input.
The CLI launch fixture used the Antigravity stand-in and confirmed delivery
of an unattended steer in the same Session, terminal and conversation.
A paste that reached the holder after relay readiness left the steer
claimable by the next hook.

Five offline `lf session steers --json` reads had a 35.1 ms median with
10,000 historical Sessions and 3,000 unrelated steers. Each showed one
pending steer and "is picking it up". The SQLite plan check used the same
data scale with both cold planning and recorded Machine statistics.

## Armed wakes and retry receipts

Sixteen focused tests passed. The holder fixture saved a second steer after
the first claim expired. The original claim stayed in the store and the
replacement opened with only the original steer. A hook fixture removed the
claim before opening and confirmed delivery without returning the steer as
inline input. The Antigravity stand-in passed both unattended work-session
and direct chat wakes. The chat that ignored SIGTERM reopened under the
same invocation and then quit on `/exit`. The stopped-start fixture
reported the login failure and showed a new steer queued for reopening.
The SQLite plan check passed with 10,000 Sessions and 3,000 unrelated steers.

Five offline `lf session steers --json` reads had a 66.9 ms median with
10,000 Sessions and 3,000 unrelated steers. Each showed one pending steer
and printed `could not start for the steer (codex has no usable login on
this Machine)` for the seeded stopped Session.

## Chat wake exits

Four CLI checks passed with the Antigravity stand-in and an isolated Machine.
After raw SIGTERM and after a SIGTERM handler returned 143, the replacement
took the steer in the same terminal, Session and conversation. Ctrl+C after
the child acknowledged SIGTERM ended the original chat with exit 130. The
wedged child reopened after the force-kill deadline, and its process group
had no live members. The two existing bare-terminal hangup checks and four
documentation checks also passed. Real `agy` verification for this pass is
deferred to the next probe or review.

## QA after the compress at `0e00692edd`

November 29, 2026. Real Antigravity 1.5.20, branch `lf`, private Machine,
repository under the home directory. Every check used one held Task
conversation (TerminalId `69ccc6fc…`, conversation `3cbe8d9b…`) or a plain
PTY chat.

| Case | Steer → reply | Result |
|---|---:|---|
| Held, no viewer | 3 s | PELICAN; new PID, same terminal and conversation |
| Held, viewer attached, Esc | under 10 s | KINGFISHER drawn in the open view |
| Held, unsent draft | held | PID kept; "will read it when you submit your draft"; submit showed HERON inline |
| Graph settles at `demo` | 3 s | the Task update was the turn's input |
| Second steer during a woken turn | inline | one cycle; `SYSTEM_SDK` input; "DONE WREN" |
| Chat, untrusted folder | 6 s | OSPREY beneath agy's trust dialog |
| Chat, trusted folder | 6–7 s | OSPREY in the same terminal; Ctrl+C twice ended it, no reopen |

No transcript row held "Read the waiting steers". `logs/lf.log` held no
warning or error.
