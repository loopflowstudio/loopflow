# Surfaces

Your Tasks and conversations live in `lf`, not in a window. Open
them wherever you already work: Loopflow Desktop, Rex, cmux, Herdr, tmux, or
any plain terminal.

For presentation modes, sibling tabs, and workspace layouts, see
[Workspaces](workspaces.md).

## Open Work anywhere

```bash
lf open loopflow://loopflow/task/LOO-12       # attach LOO-12's conversation here
lf open --work LOO-12 --tab                   # attach in a sibling tab
lf open --work LOO-12 --focus                 # reveal its existing view
lf open --work product                        # open the Wave's conversation
lf open --work product --workspace            # open the Wave's Task overview
lf open --work LOO-12 --host desktop          # open in Loopflow Desktop
```

- Direct CLI calls attach in the current terminal (including inside Rex). Agent
  tool calls default to a sibling tab and never attach inside their own tool
  output.
- Multiple views of the same conversation can be open at once, and every view
  can type. `--focus` reveals an existing view without opening a new one (or
  reports **Not open**).
- `--host desktop|rex|cmux|herdr|tmux|terminal` picks the host explicitly; a
  failure never silently falls back to another host.
- `loopflow://<repo>/task/<ID>` links carry no local path or hostname, so they
  work on any machine that has the repo. Add optional
  `?path=<repo-relative>&line=<n>` (`line` requires `path`; rejects `..`,
  absolute paths, control characters, and `0`) to jump directly to a file or
  line—for example,
  `loopflow://loopflow/task/LOO-12?path=src/parser.rs&line=42`. Generate a
  Markdown link with `lf --work LOO-12 open --link --format markdown` (paste
  into PRs, Slack, or notes; installing `lf` registers the `loopflow:` URL
  handler on Mac, and Loopflow for iPhone registers `loopflow:` and resolves
  links through the paired Machine).

The Desktop presentation command opens a source file or selects lines for review
(for review pages, use [`lf page show`](#review-pages)):

```bash
lf desktop files src/parser.rs
lf desktop files src/parser.rs:24-31 --mode diff
```

A path opens in **Read** by default. Desktop keeps the prior reading position
in Files’ jump history and keeps drafts, Undo and terminal focus. During
active editing or Diff review in a visible pane, the path appears in **Open & Scratch** with a
dismissible `Presented <path> · Open` bar. Dismissing it keeps the file in the
rail. Presenting from a zoomed conversation reveals the file beside it and
keeps keyboard focus in the terminal. An unattached Desktop returns exit status 4.

`lf session rename SESSION 'Resume repair'` updates the
terminal title via standard OSC sequences, plus native cmux tabs/workspaces and
tmux windows. Rex and Herdr users can configure title display in those apps'
own settings.

## Review pages

Review skills compile self-contained HTML pages under `.lf/scratch/`. For
example, `tech-review` opens a map of internal seams and public interfaces and
links ranked decisions back to the map nodes they cover. You can
annotate and answer from any host.

```bash
lf page show .lf/scratch/ship-review.html                  # shows in your browser or Desktop Files
lf page show .lf/scratch/ship-review.html --print          # print the local URL without opening a window
lf page show .lf/scratch/ship-review.html --host browser   # force browser (or --host desktop)
```

| Where you work | `lf page show` does | `⌘↩` sends |
|---|---|---|
| Browser beside Rex or any terminal | Opens `http://127.0.0.1:<port>/<token>/f/<path>` and prints it | `steer.send` (for Task, Wave, standalone Session, or repo pages) through `lf server`; the dock prints the server's delivery line |
| Loopflow Desktop | Opens the page in **Files** quietly (`lf desktop files`), and renders pages referenced by `lf page build` / `lf page show` (and historical `lf page open`) as inline selectable cards in **Chat** | Notes, choices, and answers from either the inline card or the full page join **Diff** line comments in Desktop's shared pending notes and go with your next message |
| Headless Graph step (`lf -b` / auto) | Prints the local URL and exits without popping a browser window | Desktop's file watcher shows a quiet **Updated** notice if the Task is open; open the URL or file when ready |
| Offline (`file://` or stopped server) | Double-click the file | Copies the same one-line message to the clipboard |

On the page:

- **Highlight to comment.** Drag across any text (including across inline
  `<code>` spans) to open a floating pill (**Comment (c)** · **Flag** ·
  **Copy**), or press `c` while selected. Saved notes appear as warm-underlined
  highlights (hover to **Edit** or **Delete**), and the top-right **Comments**
  button opens a slide-over sidebar listing all notes in document order with
  click-to-jump, edit, and delete.
- **Diff and file line notes.** Hover any `<lf-diff>` or `<lf-file>` row and
  click `+` (or the line number) to comment on that line; `Shift+click` a
  second line to anchor a multi-line range (`<path>:<start>–<end>`). Line notes
  highlight their rows and join the **Comments** sidebar.
- **Focus panels, architecture maps, and sibling links.** Click any `<lf-map>`
  node or `data-show` trigger (or press `Enter`/`Space`) to
  switch `data-panel` views in place. Active non-default selections sync to the
  URL hash (`#node:work`, `#view:api&node:run`), and relative links to sibling
  pages in the same scratch directory (such as `tech-topics.html#topic:1` and
  `tech-map.html#node:cli`) open in Desktop Files. In a browser, open each
  page with `lf page show` because a loopback token only serves its own file.
  Notes stay anchored to their enclosing panel even while it is hidden. Line
  notes include the panel heading in `⌘↩` replies (``§ <panel> · <file>:<lines>``).
  Clicking a note in the **Comments** sidebar or a chip in the dock switches
  panels to reveal the target.
- **Choices and questions.** Click single-select choices (`Fix here`,
  `File Task`, `Drop`), multi-select options, or type into numbered question
  fields. Every selection queues into one reply.
- **Send once (`⌘↩`).** All queued notes, line ranges, choices, and answers
  format onto one line identically across hosts:
  ``(1) `.lf/scratch/ship-review.html` § <section> › "<quote>" <words> (2) …``
  In a browser, the bottom composer dock shows each queued item as a removable
  chip (click to jump, `×` to remove), an optional overall direction input, a
  toggleable steer preview, and the server's delivery sentence, clearing the
  queue only on success (even when a headless Graph worker built the page,
  `steer.send` reaches the Task's active work or primary interactive Session).
  In Desktop, the browser dock stays hidden so Desktop's comments strip and
  conversation input remain the single queue; drafts survive switching to code
  files (including for [Tasks on another Machine](#a-task-on-another-machine))
  and clear when sent. Side-by-side HTML diffs in **Diff** stay read-only.
- **Direct action buttons.** A button wired to a Loopflow operation (for
  example, **File Task now**) is separate from the reply queue. Clicking it
  shows the operation kind and fields inline in the browser or in a native
  confirmation sheet in Desktop. Confirm to run it and replace the button
  with an in-place receipt
  (`Filed LOO-1200`). It never enters the browser dock or Desktop's comments
  strip; if you also send queued notes with `⌘↩`, a short
  `[already ran: work.create → LOO-1200]` suffix rides along so the agent does
  not repeat it. Offline, clicking the button adds `Run: …` to the reply for
  clipboard copy.

Drafts are keyed by file path and build hash: reloading the page keeps them,
and rebuilding the page starts clean. In a browser, run `lf page show` again
after rebuilding. In **Chat** on Mac and iPhone, a compiled
page referenced by a turn's `lf page build` or `lf page show` (or historical
`lf page open`) call renders as an
inline card built from the page's `#lf-page` stamp (`controls`) without parsing
HTML. Picking an option in the card writes to the same saved selection state as
the full page—so choices made inline appear selected when you click **Open full
page**, and the reverse—and adds the note to your next message. Pages built
without `controls` in their stamp, missing files, or files larger than 256 KiB
appear as plain links. If `lf server` stops or restarts while a
page is open in a browser (or a stale URL fails to reconnect), the page shows a
banner (`Loopflow server disconnected — run lf page show <path>`) and `⌘↩`
falls back to copying. Browser loopback serves checkouts
on this Machine; for peer-owned Tasks, open the page in Desktop. Hand-written
`.lf/scratch/*.html` files without the page kit keep opening as plain pages with no
dock. Passing a raw `*.page.html` source to `lf page show` exits with the
`lf page build` command instead of serving uncompiled tags.

To author or customize review pages and components, see
[Build and customize review pages](orchestration.md#build-and-customize-review-pages)
or run `lf help page`.

## Loopflow Desktop

Desktop opens the saved Work tree and Machine reports immediately. An
**as of** time shows when each cached report was current. Desktop then follows
`work.ls` and `machines.state` on your local server. If a Machine becomes
unreachable, its last report stays visible with the reason. Controls that
require that Machine become available again when it reports live. When any
Machine reports low disk space or a cleaner issue (including an unreadable
cleaner receipt), Desktop shows that Machine's one-line notice in the strip
above All Work, Ready, and Work Pages with the Machine label trailing, and hides
the strip once every Machine is live and healthy.

```text
┌────────────────────────────────────────────────────────────────────────────────────┐
│                                                        3 waiting · 2 moving · mini │
│ Search                ⌘K    ┌──────────────────────────────┐ ┌───────────────────┐ │
│ Waiting 3  Working 2        │ Wire server  Act▾ Chat│TUI … │ │ All Work/Delivery │ │
│                             ├──────────────────────────────┤ │ Wire server       │ │
│ ▾ platform                  │ Added retry backoff and ran  │ │ Brief             │ │
│                             │ the transport suite.         │ │ ▸ Proof-of-work   │ │
│ ▾ platform                  │ ▸ Checkout changes · 3 files │ │   receipts · 4    │ │
│   ● wire-server     mini    │                              │ │                   │ │
│     Wire server transport   │                              │ │ Run, Workspace,   │ │
│   ● delivery                ├──────────────────────────────┤ │ Sessions,         │ │
│     Ship PR landing         │ Waiting│Working  1/3     › ⌃ │ │ Settings & Spend  │ │
│ ▸ billing                   │ Message …                    │ │                   │ │
│                             │ [+]     Claude · opus ▾  [↩] │ │                   │ │
│ Recent ⌃⇥ · Next waiting    └──────────────────────────────┘ └───────────────────┘ │
└────────────────────────────────────────────────────────────────────────────────────┘
```

- **Sidebar tree and quiet status.** The sidebar lists your attended Work under
  its parent hierarchy (unattended ancestors appear as quiet group rows so
  collapse and status rollup keep working; with none attended, the sidebar
  reads **Nothing attended.**). Each row shows its short name (or title when
  unnamed), its muted full title underneath when a short name is set, and the
  owning Machine right-aligned for remote Work (omitted for this Mac). Healthy
  rows carry no trailing status words. A single leading color dot marks state
  from live Machine reports: **red** for stopped Work (failed or interrupted
  Run, or CI incident), **amber** for a checkpoint addressed to you or a
  blocked PR landing, and a quiet static dot while a live Run is moving with
  no open reply or stop. Pausing Work clears its red dot on that Machine.
  Expanded parents show only their own state. Collapsed parents roll up the
  highest-priority descendant dot and show a subtle marker when they contain
  the active Work. Hover any dot for the full status sentence and Machine.
  Visit any Page to inspect it, click **Attend** to attend it in the sidebar,
  or hover its row and click **×** to unattend it (under an attended parent,
  checkpoints route back to that parent).
- **Sidebar filters.** **Waiting** carries the live waiting count and lists
  that exact set: every Work across live reports ready for a reply (a
  checkpoint addressed to you or a blocked PR landing, matching `lf ready`) or
  with a stopped Run or CI incident, including Work you aren't attending yet.
  Checkpoints addressed to a parent's Session stay out of Waiting. **Working**
  lists live running Runs outside Waiting. When multiple Machines are
  registered, a **Machine** menu filters by Machine (hidden on single-Machine
  setups). Clearing both filters returns to your attended Work tree.
- **All Work and Ready.** **All Work** (`M`) shows the full Work tree plus
  unbound Sessions and Workspaces; search by title, ID, or Area, or select
  **Active only**. **Not started** requires Work history. You can bind a local
  unbound Session to its Work from its Page. **Ready** lists Work with a
  checkpoint or blocked landing to answer across Machines, with provider waits
  above the tree.
- **Top bar telemetry.** The seamless title bar stays quiet except for trailing
  telemetry (`N waiting · M moving · <Machine>`, omitting zero counts;
  `<Machine>` names the active selection’s Machine or this Mac). Only live
  reports count. When the sidebar is collapsed (**⌘\\**), a sidebar toggle
  appears at the leading edge of the title bar.
- **Recent visits.** Click **Recent** in the sidebar footer, or hold **Control**
  and press **Tab** to cycle through recent destinations across Repos and
  Machines, even from a terminal or web view. Release **Control** to open the
  highlighted Page or press **Esc** to cancel.
- **Next waiting.** Click **N waiting** in the top bar, click **Next waiting** in
  the sidebar footer, or press **⌘⇧U** to visit replies first (checkpoints
  addressed to you and blocked PR landings), then stopped Work (failed or
  interrupted Runs and CI incidents). Jumping to an open checkpoint focuses
  the composer; other jumps focus the Work Page. Only live Machine reports
  count—terminal prompts stay inside their Session's Chat pane as
  **Waiting in terminal** and never pull **⌘⇧U** into **TUI**.
- **Visit history.** Press **⌘[** and **⌘]** (or swipe horizontally with two
  fingers) to step Back and Forward, restoring the pane and scroll position.
  Web views keep their gestures, as do native panes with room to scroll in that
  direction.
- **Batch triage and scoped Undo.** **⌘-click** to toggle rows or **⇧-click**
  to select a range in the sidebar. A quiet bottom bar offers **Unattend**,
  **Pause**, **Complete**, and **Clear**. **Unattend** stops attending each
  selected Work on its Machine (`work.attend(attended: false)`), lets any idle
  unviewed Task conversation shut down cleanly, and removes the Work from the
  sidebar without abandoning its branch or PR. Press **⌘Z** to undo
  the most recent **Unattend** or **Complete** batch when focus is not inside a
  text field, terminal, or web view. Undo Complete reopens the Task's planning
  state. Loopflow manages its checkout and execution separately.
- **Drop onto any sidebar row.** Drop text, a URL, a file, or an image onto a
  Work row to stage it in the visible Chat draft, or in the bottom input line
  when no editable Chat is visible. Choose **Open** in the confirmation to see
  the draft. File and image references point to this Mac. Text and web links
  work on any Machine.
- **Work Pages.** A Page shows the brief, children, Runs, Checkpoints,
  Workspaces, and Sessions. Executable Work also shows **Proof-of-work
  receipts**, which refresh when execution changes. Open **Memory** from the
  Work Page header to search, edit, promote, or retire local and inherited
  [work memory](work.md#memory). Expand **Settings & Routing** to see which
  scope selected a Skill’s Agent and how much it cost. Unpriced spend appears
  as `—`.
- **Session panes.** Sessions open in [**Chat**](#chat-and-tui-in-a-session-pane)
  beside the sidebar, with the Work Page companion on the right when both are
  shown. Only the focused pane lifts onto the lit stage sheet. The pane strip
  holds the **Activity ▾** menu (activity mode and **Live tail**), a single **Chat │ TUI** switch, and `…` to choose
  **Page + Session**, **Session**, or **Page**, inspect viewers, or open a
  terminal in Ghostty, Herdr, or Rex. Switching Work, choosing **Page**, or
  returning to **Chat** detaches terminal viewers that are no longer shown.
  Desktop retries a transient attachment failure once. Quitting Desktop leaves
  Sessions on their Machines so they enter
  [idle shutdown](sessions.md#idle-shutdown-and-resident-cap) once unviewed and
  idle.
- **Command Bar and Waiting ↔ Working slip.** The focused Session pane's
  Command Bar starts with a one-line **Waiting ↔ Working** slip. Switch between
  **Waiting** and **Working** Work, step through items with `›`, and click the
  title to open that Work.
- **Answer and Steer.** Press `1`–`9` on the keyboard to answer the focused
  pane’s inline Checkpoint card, or send a message to the Session from Chat. The
  bottom input line appears when a steer receipt is active or no live
  interactive Session pane is visible (it stays hidden under an active **TUI**
  pane so the TUI model dock is not doubled). Choose **Page** to steer a parent
  Work’s subtree. **Steer instead** previews the Sessions in reach and names any
  unconfirmed Machines. A steer receipt tracks delivery and offers **Take it
  back** while retraction is available. If another Checkpoint reply wins, you
  see the answer and keep your draft at its original generation.
- **Notifications.** Enable notifications in **Settings → General** and allow
  them when macOS asks. The first live report after launch or reconnection
  establishes a baseline for that Machine. After that, each newly waiting Work
  outside the focused Work gets a notification with its status sentence.
  Click it to open the Work in Desktop.

| Key | Does |
|---|---|
| **⌘K** | Focus the **All Work** filter by title, ID, or Area |
| `M` | Switch to **All Work** |
| **⌘\\** | Toggle the sidebar |
| **⌃Tab** / **⌃⇧Tab** | Open the hold-release recent switcher across Work, Sessions, and Workspaces |
| **⌘⇧U** | Jump to the next waiting Work (replies → stopped) |
| **⌘[** / **⌘]** | Step Back / Forward across Repos, Machines, panes, and scroll positions |
| **⌘1–9** | Open the 1st–9th visible sidebar target (works while the sidebar is hidden) |
| **⌘W** | Unattend the current attended Work (routing its checkpoints to any attended parent). On All Work, Ready, or a Page you aren't attending, close the window. |
| **⌘Z** | Undo the last sidebar **Unattend** or **Complete** batch (when not typing in a text field, terminal, or web view) |
| **⌘⇧G** | Switch the focused interactive Session pane between **Chat** and **TUI** |
| `1`–`9` | Choose a Flow Checkpoint option in the focused inline card or bottom input line in served order |
| `Enter` / **⌘Enter** | Send a Steer immediately (`Enter`) or after the current turn (**⌘Enter**) |
| **⌘,** | Open [Settings](#settings) |

### Repository windows

Open a repository window for the Task workspace and Dashboards.

- **Sidebar (⌘1–9):** your [Working Tasks](#working-tasks-in-the-sidebar) in
  shared order (dragging reorders them for Wave views and CLI lists too).
  Opening an active Task whose local checkout is missing recreates the checkout
  automatically (posting a Notice only if checkout fails; completed Tasks keep
  a read-only note).
- **Paused Tasks.** Selecting a paused Task on Mac or iPhone shows its conversation
  without starting a provider.
  Tap ▶ to resume the interrupted step. At review, at a landing stop with Auto off,
  or at the end, ▶ lifts the hold and keeps the Task there. At **Waiting: land**,
  turn on Auto to land or choose a step from **Start from**.
  The chip beside ▶ shows **Pausing…** or **Unpausing…** while the Machine answers.
  `lf run` resumes from the saved position.
  The Auto switch can be turned off during a hold.
- **Task workspace:** three resizable panes: `session` (conversation — **TUI**
  when a live terminal is attached, or directly in [**Chat**](#chat-and-tui-in-a-session-pane)
  when no terminal is open here, with **⌘⇧G** switching in place), `shell`
  (at the Task's worktree), and `browser` (**Brief**, **Diff**, **Files**, Graph
  log, local dev URLs). The focused pane sits on a lit stage above the quieter
  desk, shifting with focus with subtle Force Touch feedback (instant and
  silent under Reduce Motion). Use **⌘⌃←** / **⌘⌃→** to cycle visible Browser tabs
  without moving typing focus. **⌘⌥L** switches between the Session and the
  Browser, or the Shell if the Browser is hidden. Background
  **Browser** and HTML review panes never steal typing focus when they load or
  reload; click one to focus it. **Files** opens files read-only by default with one-key
  **Edit** (⌃⌘E), checkout-wide **⌘P** fuzzy find and **⇧⌘F** grep, **⌘F**
  in-file find (sharing **⌘E** selections with Chat and Terminal), **⌘-click** / `gd` jump to definition with **⌘[** / **⌘]** jump
  history, line and review-page comments shared with **Diff** (⌘↩), and quiet
  update notices for writes in the scratch directory.
- The Sidebar and Browser slide in and out while the conversation takes its
  new width in one step. In narrow Files panes, the file browser slides over
  the document. macOS Reduce Motion skips the slides.
- **Proof-of-work receipts in Changes:** the top of **Changes** (inside the
  scroll stream, collapsible to one summary line; also mounted directly on
  executable Work Pages in the primary Desktop window) lists recent verification
  commands observed across the Work's Sessions (such as `cargo test`,
  `swift test`, `pytest`, or `ruff`). Each receipt shows the command as run,
  up to 240 characters, with its outcome, duration, and time. A command
  without recorded exit evidence can show **Running** while it is live.
  Pipelines show **Unknown** because the exit code belongs to the pipeline.
  If a checkout interval with changes ends after a passing check, the receipt
  is marked **Stale — edited since**. With no recorded checks, the strip reads
  **No verification commands recorded**. An unreadable transcript names why
  beside any partial receipts.
- **Dashboards:** saved side-by-side grids of Tasks selected by query. Each
  tile is headed by the Task's sidebar row, with the sentence saying where its
  workflow stands.
- **One row for a Task:** the sidebar, a Dashboard tile, the title bar, the
  Task's own page and the Portfolio show the same status word for a Task, and
  the same line when it needs someone. The Portfolio's Now list holds the
  Tasks that need someone; one that waits only to be started is in the
  backlog. Click the row anywhere and the Task opens.
- **Wave and repository views:** the scope's conversation beside its
  [backlog](#the-backlog) and Task tiles below; a Task with auto on carries an
  Auto badge on its tile.
  Every pane zooms and hides on hover; the header's `Show…` menu restores
  hidden parts.
- **Memory:** Open **Memory** in a repository window's toolbar or the Portfolio's
  Wave detail. The panel follows the selected repository, Wave, or Task. Search
  local and inherited [work memory](work.md#memory) by text, and use a
  note's **Actions** menu to edit it, promote it to its owner's parent, or retire
  it. The panel shows pending sync, and the composer shows where the note
  travels.
- **⌘K:** jump to a repository, Wave, Task, or Graph. Session actions apply to
  the focused Session. **Graph processes** appears for a started Task on screen,
  and **Sort by status** appears for a visible Working Tasks sidebar.
- **⌘,:** [Settings](#settings) for appearance, shortcuts, phone access,
  Machines, and scoped configuration files.

### A Task on another Machine

Open a Task that runs on mini, a pool Machine or a rental, and its workspace
is mini's: **Files** browses and saves mini's working copy, **Changes** and
**Diff** show mini's uncommitted work, **Shell** starts in mini's checkout, and
**Session** attaches to the conversation running there. The workspace header
and each terminal name the Machine. Desktop asks your local Loopflow server,
which reaches mini over SSH; Desktop itself runs no `ssh`. A checkout of the
Task left on your Mac from before it moved is never shown in its place.

| When | Desktop shows |
|---|---|
| The Task has no checkout yet | **Not started** in Files, Changes and Shell |
| mini doesn't answer | An error naming mini, with **Retry**; never an empty diff or a shell on your Mac |
| The Task moves to code-1 | The header names code-1 and Files and Changes reload from it. Shells and Sessions already open stay on mini, labelled, until they end; **New shell** starts one on code-1 |
| You have unsaved edits when it moves | Save writes them to code-1 if the file there is unchanged since you opened it; otherwise Desktop shows both versions and keeps your edit |

Save and open Dashboards from the CLI too:

```bash
lf desktop view 'state:available'
lf desktop dashboard query attention 'state:available or state:blocked'
```

Queries support `wave:`, `task:`, `kind:task|wave`, and
`state:open|available|busy|blocked|error|unstarted|idle|active|moving|backlog|working|done|auto`
(`auto`: an open Task with auto on), combined with whitespace (AND), `or`, and parentheses.

### Chat and TUI in a Session pane

In the primary Desktop window, every Session opens in **Chat** by default
without attaching a terminal—including prepared or cached-while-waking
Sessions. Click **TUI** in the pane strip (or press **⌘⇧G**) on a live
interactive Session to attach its terminal lazily, and click **Chat** to
return. In repository windows, an interactive Session with no saved mode opens
in **Chat** when it has no terminal on this Mac (preparing a hidden Work does
not connect a terminal or change that default), or restores its saved mode
(initially **TUI**) when a terminal is ready to show, with **⌘⇧G** also working
from a companion Shell or Browser pane. Selecting a Task whose conversation has
never started or is dormant shows its brief, PR, Run status, and any saved
transcript without starting a provider; boards can show existing Task chats
without preparing new Sessions in the background, and sending a message from
Chat (or switching to **TUI** in a repository window) starts or wakes the
provider. Choosing **TUI** connects the terminal, hides the composer, and keeps
only a slim bottom dock for the harness and model switcher (under the **Waiting
↔ Working** slip in the primary window). Returning to **Chat** saves **Chat** as
the pane's mode, restores your draft, syncs your reading place, and detaches
Desktop's terminal viewer (cancelling any attach still in progress), with
keyboard input going to Chat.

Leaving a Work or closing its Session pane in the primary window detaches its
viewers. Returning to a repository Work in **TUI** mode reattaches automatically.
Chat can still read the saved transcript after the provider goes idle.
[Idle shutdown and resident cap](sessions.md#idle-shutdown-and-resident-cap).

In repository windows, the strip shows the Work title and the Chat/TUI switch. Hover to reveal
**Zoom**, **Close**, and **Hide**. Click the title to switch Sessions,
open a companion pane, or choose **Refresh session** or **Reset session**.
The strip shows **Waiting**, **Error**, or **Stale** when there is something to act on.
On Mac, rest the pointer for about 700 ms over Chat/TUI, a Browser tab with a
shortcut, or a Chat action such as Copy or Cite to see its keys. Moving the
pointer or scrolling dismisses the hint immediately.

- **Load earlier** reads previous pages, including earlier provider threads.
  Expanding or collapsing a work summary, thought, tool row, or **Load more**
  preview keeps everything above the tapped trigger pinned in place—expanding
  while following latest pauses auto-follow instead of snapping back down, and
  **Load more** continues the text from where its button sat. Switching between
  Chat and TUI syncs your reading place in both directions: scrolling up in Chat
  and switching to TUI scrolls TUI to the matching passage in recent scrollback,
  and scrolling elsewhere in TUI and returning to Chat lands on that turn (or
  returns to your exact Chat offset if you stayed put). Focusing or switching to
  a scrolled-up TUI leaves it where you left it instead of snapping to the
  bottom. Each Session remembers its reading place locally across Desktop
  restarts (a newer Mac–iPhone handoff still takes precedence; if the saved item
  has aged past the loaded tail, Chat opens detached with **Latest**). Primary
  Desktop windows open each Session back in **Chat**; repository windows also
  restore their saved Chat-or-TUI mode. Headless Sessions always
  open in Chat and still restore their reading place. Expanded rows, draft,
  attachments, stash, and steer receipts also survive pane zoom, hide, and Work
  switches. If every Desktop window showing a Chat is minimized or covered,
  Chat stays connected and draws the newest transcript when you return.
- Switch transcript **Activity** between **Grouped**, **Full**, and **Essential**
  in the pane’s **Activity ▾** menu, **Settings → General**, the **View → Activity**
  menu, **⌘⇧D**, or `v` while reading (the setting applies across Sessions and
  persists across restarts). **Full** shows expanded thoughts in dimmer secondary text and every
  tool call as its own row. **Grouped** (the default) collapses consecutive
  thoughts and settled non-edit work—reads, commands, and `other` tools—into one
  inline summary line with the covered time when every item has timing (for
  example, `Thought · 4 commands · 2 reads`, or `4 reads · 0.3s` with
  overlapping spans counted once; timing is omitted when unmeasured, such as on
  Antigravity). File edits, failed or interrupted calls, and pending or running
  tools keep their own rows, and a running tool joins the summary behind it once
  it settles. **Essential** hides thoughts and settled non-edit tools while
  keeping file edits and failed, interrupted, pending, or running calls visible.
  Individual tool rows summarize what the tool is doing or did from the
  Machine’s normalized `effect`, `status`, `subject`, and `duration_ms`
  ([Live bounded transcripts](telemetry.md#live-bounded-transcripts))—for
  example, `Reading src/parser.rs` → `Read src/parser.rs · 18ms`, or
  `Running cargo test` → `Ran cargo test · 1.8s` (multi-line commands show their
  first non-empty line). File paths and fetched web URLs appear as clickable
  underlined links. Expand a row with details to see its input and output.
  Unknown and MCP tools stay `other` (with `mcp__<server>__<verb>` and
  underscored names split with spaces for display), and Codex `exec` calls
  invoking `tools.apply_patch` appear as edits in every activity mode.
- **Live tail** shows up to eight monospace lines from the held terminal at the
  bottom of an interactive turn. For example, a test result can appear there
  while the provider is still writing its reply. The committed transcript
  replaces the preview in place. Find, Cite, Copy, and reading handoffs use the
  committed rows.
- Toggle **Live tail** in the pane’s **Activity ▾** menu (or the pane strip in
  repository windows) or choose **Toggle live tail** in the Chat command list
  (`?`). It defaults to on in every activity mode and remembers
  your choice per device. Turning it off stops the watch immediately.
  The preview clears when the turn, terminal, or connection ends. After a
  terminal resize it waits for the next transcript update. OpenCode's
  side-by-side layout suppresses the preview because the sidebar shares rows
  with the conversation. Headless Sessions show only the transcript.
- Human prompts sit on a quiet tinted surface with a leading ink spine, and wide
  panes align the header title, transcript, prompts, code blocks, and composer
  on the same 720 pt reading column. Hover or focus a code block to reveal
  **Copy code**. Hover a turn to reveal **Copy**, **Cite** when it has a reply,
  and its recorded start time (`HH:MM`, `Yesterday`, or date) at the
  top-trailing corner without shifting text; scrolling hides it until you move
  the pointer.
- In the primary window, click a local file reference to reveal it in Finder.
  In repository windows, a checkout file opens in **Files** at the cited line.
  Remote paths there resolve on the Task’s Machine. Safe local documents
  outside the checkout are revealed in Finder. Bare and Markdown `loopflow://`
  links in prose jump directly to the target Work, Session, or
  `?path=<file>&line=<n>` location, and matching PR references open the diff or
  pull request.
- Chat collapses the prompt of a continued or retried turn behind
  **Continued automatically** or **Retried after step failed**. Open the
  disclosure to see the prompt and any recorded retry reason.
- Open the composer’s **+** menu and choose **Continue on iPhone** (or press `h`
  while reading an interactive Session) to save your reading position and
  pending draft text without touching the running terminal. See
  [Pick up between Mac and iPhone](#pick-up-between-mac-and-iphone).

#### Checkpoints, review cards, and turn diffs

```text
▸ Checkout changes observed between snapshots · 3 files · +18 −2

│ Checkpoint · ship-review                             Steer instead
│ [ 1 Continue ]
```

- **Inline Flow Checkpoints.** When the Work has a waiting Checkpoint addressed
  to you and the Session pane accepts input, the Checkpoint card swaps into the
  composer slot (and unmounts if you switch to **TUI**; ended headless Sessions
  show no Checkpoint card). Press `1`–`9` (or click/tap an option) to answer
  the Machine's served options in order—today `1` is **Continue**, and further
  options bind automatically when served. Any unsent composer draft stays intact
  across the swap. Choose **Steer instead** to send direction, or select
  **Answer Checkpoint** from the composer's **+** menu to return to the card.
  While offline or waking the Machine on Desktop, the
  option reads **Hold answer** (`Held for generation N until Machine answers`
  with **Cancel**) and submits once on the first live reading. If another device
  or Session already settled `(run_step_id, generation)`, the held answer drops
  without retrying and reports the winner
  (`Your held answer was not applied. <answerer> settled generation <n> from <machine>.`).
  On iPhone, checkpoint replies require a live reading from the owning Machine
  (no offline hold). An unconfirmed reply shows **Reply unconfirmed** and never
  retries automatically.
- **Inline `lf page` cards.** When a turn runs `lf page build` or
  `lf page show` (or historical `lf page open`) on a compiled `.lf/scratch/*.html` page whose `#lf-page` stamp
  includes `controls`, Chat shows its choices inline as flat selectable rows
  beside **Open full page** (opening an offline review sheet in the primary
  Desktop window and on iPhone, or **Files** in a repository window). Picking an
  option adds the same pending note to your next message and syncs selection
  state with the full page.
- **Per-turn checkout diff cards.** After turns where tracked or untracked
  checkout files changed between turn-boundary snapshots, Chat inserts a
  collapsed card labelled **Checkout changes observed between snapshots · N
  files · +A −D** (intervals without a matching turn appear in time order;
  empty intervals show no card; changes are never attributed to a specific agent
  because the checkout is shared). Expand the card to inspect hunks with
  token-level intraline highlights. Select a line, then Shift-click a second
  line on Mac or touch and hold it on iPhone and choose **Extend range**.
  Write a note and choose **Pin note**. It joins the pending notes from
  **Diff** and review pages. After the Machine saves the message, the note
  shows **Sent HH:MM**. If a snapshot was skipped (non-Git directory, missing checkout,
  or untracked budget exceeded), the card reads **Snapshot skipped: \<reason\>**.
  Sessions without a Task checkout show the summary header only. In the
  primary Desktop window, this also applies to companion Sessions on a
  Machine other than the Work’s checkout Machine.
- **Fork a turn.** An expanded card with a captured end snapshot offers
  **Fork**. It files a child Work of the Session's Work, starts its checkout at
  the HEAD the turn was captured on, and restores the captured tree there as
  uncommitted changes, with no new commit in the child's history. The child's
  brief names the source Work, Session, capture time, snapshot, and starting
  HEAD. The card then reads **Forked into \<id\>**; select it to open the
  child. The source Session and checkout are untouched. The child checkout must
  be clean, so a restore that finds changes fails and the card shows why. In the
  primary Desktop window, **Fork** appears for local Sessions on this Mac
  (remote Machine Sessions omit it for now).

#### Compose, cite, and run local commands

The 2-row resting composer aligns with the transcript rail and grows to five
lines as you type (with a short `Message …` or `Steer …` placeholder). Its
bottom control row puts a **+** insert menu on the left (`@` files, `#` Work,
`$` Skills, `!` local shell, plus **Restore stash** and **Continue on iPhone**
or **Continue on Mac** when available), and groups the compact
[harness and model switcher](#switch-harness-or-model) on the right beside the
send controls.

While a turn or headless Session is running, a `Steer │ Queue` switch appears
beside the Send/Stop button so `Enter` submits using the selected mode:
**Steer** by default (delivers after a tool call or at the next turn) or
**Queue** (waits until the current turn finishes). Press `⌥↩` (`Option+Enter`)
to send with the alternate mode for that message, or open **Settings → General**
(**⌘,**) to change the default. In an idle interactive Session, `Enter` is
**Send** (waking an ended Session automatically if needed). `Shift+Enter`
inserts a newline. For example, type
`Compare @README.md with #LOO-12 using $debug`.
Each completed reference stays editable at the caret and travels as typed.

- **Format as you type.** Markdown styles bold, italic, code, headings, and
  quotes. Syntax markers dim until the cursor enters the span. Drafts over
  16,384 UTF-16 units use plain text. `Shift+Enter` on Mac or `Return` on
  iPhone continues bullets, checkboxes, numbered lists, and blockquotes.
  Press it on an empty marker to leave the list or quote, or after an opening
  code fence to insert its closing fence and type between them.
- **Complete a reference.** `@` searches files in a local or remote Task checkout
  with the same ranking as **⌘P**. `#` searches Work and pull requests in
  repository windows. In the primary Desktop window, it searches tracked
  Work and the Session checkout’s pull request. `$` searches Skills in a local
  checkout. You can type any reference by hand. Use `↑` and `↓` to choose,
  `Tab` or `Enter` to accept, and `Esc`
  to dismiss.
- **Attach command output.** Start the draft with `!`, for example `!git status`.
  `Enter` runs the command in the Session’s local checkout without spending an
  agent turn. **Cancel** stops it. The shell reads from `/dev/null` and times out
  after 15 seconds. Its removable chip includes the exit code and up to 64 KiB
  of combined output, with truncation marked. For a remote checkout, the
  composer names the owning Machine (and points to the Shell tab in repository
  windows).
- **Quote a reply.** Select a passage and click **Cite in composer**, or choose
  **Cite** from the turn’s context menu for the whole reply. Click the quote
  chip to jump to its source while that turn is loaded.
- **Park or recall a draft.** **⌘S** stashes text and attachments together.
  **Restore stash** swaps the saved draft with whatever you have typed since.
  In an empty composer, `↑` recalls your last sent prompt with the cursor at
  the end, even while the transcript is catching up. Recall requires the full prompt.
- **Paste and attach images.** Styled text pastes as plain text. Pastes over
  32 KiB become removable attachments unless you press **⌘⇧V** to insert them inline.
  Paste or drop images on Mac, iPhone, or iPad. The composer shows
  **Attaching image…** while it saves each file under `.lf/scratch/attachments/`
  in the Session’s checkout. Each removable chip shows the filename and size.
  Images keep their paste or drop order. You can send when the imports finish.
  Errors appear in the toolbar and clear on the next edit or attachment attempt.
  Chat keeps PNG and JPEG, converts TIFF to PNG and other formats to JPEG, and
  turns rotated images upright. The limit is 64 megapixels and 25 MiB in a local
  Mac checkout or 20 MiB on iPhone, iPad, and remote Mac checkouts.
  Attachments precede your message as file paths for images, fenced text for
  pastes and shell output, and blockquotes for citations.
- **Check delivery.** Submitting shows quiet **Sending** or **Queueing** status
  immediately until the Machine’s receipt lands (for example,
  `Saved <steer ID> · "LOO-12" already received it`), with subtle Force Touch
  confirmation on supported Macs (skipped under Reduce Motion). The eight newest saved
  steers in the Session update live and keep their last receipt during an outage.
  **Steer failed** shows the Machine’s reason and restores the draft and chips
  if the composer is empty. For **Delivery unconfirmed**, **Resend** reuses the
  original request ID and delivery mode, even if you changed the default.
  The Machine that saved the steer remembers its receipt for one day.
  Resending after a Task moves can save a second steer on the new Machine.

#### Switch harness or model

Interactive Sessions use one unified **Harness & Model** switcher in Desktop
Chat (in the composer’s bottom row beside the send controls), Desktop **TUI**
(in a slim bottom dock with no composer), and iPhone Chat (opening a native
sheet from the composer row). Panes narrower than 640 pt and iPhone show the
model name alone. Headless Sessions hide the switcher.

```text
Switched to anthropic/claude-sonnet-4-6 · same process, draft kept
[ + ]                    Pi · anthropic/claude-sonnet-4-6 ▾  [ Send ↩ ]
```

Opening the switcher lists harnesses in fixed order (**Claude**, **Codex**,
**Antigravity**, **OpenCode**, **Pi**) with each harness’s models discovered on
the Session’s owning Machine (cached per Machine so opening stays immediate).
When a catalog exceeds 16 models—such as Pi’s—a filter field appears at the top
of the menu; navigate with `↑`, `↓`, `Return`, and `Escape`. Uninstalled
harnesses appear muted as **Not installed**, and a discovery failure shows its
reason inline with **Retry**.

The caption on each harness tells you what happens when you pick a model.

- **live · same process** applies the model immediately and shows a receipt.
- **model change restarts** and **restarts process** open a confirmation.
  Press `Return` to restart or `Escape` to keep the current agent. If a turn
  is running, **Switch after turn** waits for it to finish.
- **Applies at next start** appears in the header for a stopped Session. A pick
  takes effect on the next open or wake.

Your composer draft survives each switch. If a switch fails, the current model
stays selected and the error appears above the composer or in the TUI dock.
The switcher is disabled while offline. For thread continuity and per-harness
support, see [Switch agents mid-conversation](sessions.md#switch-agents-mid-conversation).

#### Find and navigate by keyboard

Select a symbol or error in **Files**, **Terminal**, or **Chat** and press
**⌘E** (**Use Selection for Find**, also `lf desktop do use-selection-for-find`)
to copy it to macOS’s shared Find pasteboard without touching your clipboard.
Press **⌘F** in any of the three panes to open Find with that selection.
Editing the query shares it with other panes and macOS apps. Clearing the field
keeps the last shared query available elsewhere.

In a focused Chat pane, **⌘F** opens a compact floating pill over the
transcript to search prose, thoughts, tool inputs and outputs, and folded
work summaries in the current activity mode. Drag the handle to any viewport
corner. Find opens at the top right until you move it and remembers your
choice. Snapping is instant under Reduce Motion. Step through matches
(`2 of 10`) with `Enter` and `Shift+Enter`. A collapsed disclosure opens only while it holds the active match
and closes again when you move on or close Find, leaving manually opened
disclosures unchanged. When earlier pages or truncated outputs are not loaded
yet, a miss reads **No matches in the loaded transcript**; only a complete
window reads **No matches**.

With the transcript focused, use these shortcuts.

| Key | Does |
|---|---|
| `1`–`9` | Answer an open Flow Checkpoint option in served order |
| `j` / `k` | Move focus to the next or previous turn |
| `PageUp` / `PageDown` / `Home` / `End` | Scroll the focused transcript |
| `o` | Toggle disclosures in the focused turn |
| `c` | Cite the focused (or latest) agent turn in the composer |
| `y` | Copy the focused turn as Markdown |
| `G` | Jump to the latest turn |
| `/` | Focus the composer |
| `h` | Save the reading position for iPhone (interactive Sessions) |
| `v` or **⌘⇧D** | Cycle activity (**Grouped**, **Full**, **Essential**); **⌘⇧D** works from the composer too |
| `?` | Open the Chat command list (`Enter` runs the selected action; **⌘K** stays Navigate) |
| `Esc` | Close the nearest layer (command list → completion picker → Find → cite pill → composer focus → turn focus) and return focus to the previous target—composer or transcript, with `PageUp`/`PageDown` and `j`/`k` working immediately |

Chat shortcuts (**⌘F**, **⌘S**, **⌘⇧D**, and single-key reading keys) apply only
when a Chat-mode Session pane has focus, so **Files** keeps its own **⌘F** and
**⌘S**. Sheets, popovers, and **⌘K** capture keyboard input while open so keys
never reach a background composer or terminal, and closing a sheet restores the
previous focus. Chat actions other than the bare `h` shortcut also appear in
**Settings → Shortcuts** and `lf desktop actions`.

#### Headless Sessions

Graph steps and standalone batches open directly in **Chat**. Find every
headless Session in the Task detail page’s **Headless Sessions** section.
The Task actions menu (**⌘/**), Dashboard menu, and Session pane switcher show
all running headless Sessions and the five most recently ended.
Split panes can show different transcripts side by side and restore them after
a Desktop restart. Choose an interactive Session in the switcher to return to
its conversation.

The pane strip shows the title and any distinct skill (for example,
**implement · Fix paging**). Use the composer to send direction and follow its
delivery receipt. Saved receipts stay visible and dismissible after the Session
ends.

#### Transcript states

| Condition | Chat shows |
|---|---|
| Interactive Session before its first message | Blank canvas above the active composer (send a message or switch to **TUI**) |
| Provider blocked on a terminal prompt (interactive only) | **Waiting in terminal** banner with **Open TUI** |
| Running headless Session before its first message | **No conversation yet** (`Waiting for this Session to start.`) |
| Ended headless Session | **Ended · read-only** footer, with `This Session ended with no recorded messages.` if the ended transcript is empty; prior receipts stay visible |
| Transcript source missing or expired | **N recorded turns** with the Machine's reason |
| Transcript unreadable while the Machine answers | Last good rows with **Retry**. The composer stays available while active |
| Stream disconnects or Machine unreachable | Last good rows stay visible with their time and the live tail clears. The draft is kept and **Retry** reconnects. Steering is disabled. A recorded **Ended** state stays visible |
| Returned after disconnect or Mac sleep | One quiet catch-up hairline summarizing new turns, commands, edits, and failures (silent if nothing landed) |
| Opening a Session on another Machine (before first live reading) | The cached transcript appears under **Waking Machine…**. With no cache, the notice appears in the empty canvas. **Hold** queues one message to send on the first live reading. **Cancel** returns the text and attachments to the composer. After 30 seconds, **Machine is still waking** offers **Try again** and keeps the message held. If the read fails, the message returns to the composer and the stale notice offers **Retry**. Pasting or dropping an image during the wait asks you to wait for the Machine to wake |
| Task runs on another Machine | Live transcript, cached instant open, live tail, paging, `@file` completion, image paste and drop (up to 20 MiB), steers, drafts, and reading handoffs follow the Task to its Machine. `!cmd` points to the Shell tab (**⌃\`**). **TUI** stays one toggle away for interactive Sessions |

### Links in terminal panes

Hold **⌘** over a link in a Session or Shell pane to see the link cursor, and
**⌘-click** to open it — including in full-screen TUIs that capture the mouse.
Errors appear in Desktop's bottom Notice bar. Links still work with the pane
strip hidden or while a disconnected terminal shows its last screen.

| Link | Opens in |
|---|---|
| `https://…`, `http://…`, `mailto:…` | Default browser or mail app |
| A `loopflow://` Work address from `lf open --work LOO-12 --link` | The Work Page in the primary Desktop window |
| A file in the Task's active checkout, such as `file:///…/scripts/test.py#L42` or `#L42-L50` | **Files** in Read mode at the linked line or range |
| Local folder or local document outside the pane’s active Task checkout | Revealed in Finder on this Mac |
| Another URL scheme, such as `slack://…` | A confirmation sheet shows the target before opening it |

A checkout file opens beside the terminal and leaves keyboard focus there.
Desktop enters the Task from a Dashboard tile and restores the split from a
zoomed terminal.

File paths must be absolute, exist, and contain no parent-directory segments.
A file link can include a line or range as `#L<n>`, `#L<n>-L<m>`, or `#L<n>-<m>`. Remote file URLs can name the
remote host and must point to a file inside the Task's active checkout.
Repository and Wave Sessions, and local shells left behind when a Task
moves, reveal local documents and folders in Finder. Desktop refuses
to open apps, scripts, Terminal profiles, and executables. It also refuses malformed links
and targets containing control characters or bidirectional text controls.

New held terminals drop the launching shell's
[terminal-host variables](dev/environment.md#terminal-host-context) and set
`TERM_PROGRAM=ghostty` so programs detect hyperlink support without claiming
the pane that started them. Each attaching viewer records its own host
placement so `lf open --focus` can find the view and agents can open sibling
tabs in the viewing multiplexer. `lf page show` from the conversation opens
Files in the Desktop app viewing it. Reattach from a terminal such as tmux and
pages open in the browser.

### Changes show at once

Actions in Desktop (Complete, Abandon, Reopen, Claim, Unassign, Pause, Move, Rename)
update the UI on the click, including for remote Machines and the phone. If the
Machine refuses, the row returns and a single bottom Notice explains why
(auto-dismissing after 6 seconds; **Complete** posts a Notice with **Undo**,
which reopens the Task).

Completing a parent with open children asks before writing. In Desktop,
**Complete Task…** opens a dialog naming the open children: when any open
descendant would be abandoned, **Complete & Move Children to \<ancestor\>** (or
**Complete & Move Children to Top Level**) is the default action and
**Complete & Abandon Children** is destructive; when every open descendant
already has a merged PR, **Complete & Finish Children** is the default with
**Complete & Move Children to …** beside it. On iOS, swiping a parent left and
tapping **Complete** keeps the row in place and asks between **Move Children
Up** and **Abandon Children**. **Reopen Task** works on both done and abandoned
Tasks.

If the Machine pauses briefly, edits still show immediately and flush once it
reconnects. After ~10 seconds offline, mutation controls disable until the
connection returns. See [Connect clients](server.md) for connection recovery.

### Working Tasks in the sidebar

Mac and iPhone show two groups within Working. **Active** holds the ordinary
working rows. Turning auto off moves a Shipping Task to Active immediately
if its Graph still has a landing ahead. It returns to Shipping after landing
when only automatic steps remain.
**Shipping** holds Tasks with auto on and Tasks on a landing Graph with no human
step left before landing. Graphs such as `research` stay Active unless auto is on.
Paused Tasks stay in Active with an Idle row when their conversation has no
activity, and stay out of Portfolio Now. Each group keeps the shared Working order.

In the default order, open the second Working Task and send a prompt. Its row
stays second as the conversation turns Busy and then Available again.

Drag a row in the repository sidebar or the Working Tasks grid to save its
position on this Machine. Wave views, `lf work ls`, and the
phone feed follow the same relative order. Working Tasks start newest first,
with canonical Task ID breaking ties. New arrivals appear above rows you’ve
arranged. Sidebar and phone rows show the current Graph step beside the status
when the Machine reports it.

Turn on **Sort by status** in a repository or Wave sidebar, or from **⌘K**,
to sort within each Working group by Blocked, Error, Available, Idle and Busy. A Task with both
busy and available conversations sorts as Busy. Each group follows the shared
Working order.
Sending a prompt updates the open Task’s status, but its row stays in the
group it occupied when you opened it or turned sorting on. Other rows can
move above or below it. Leaving the Task or changing the filter releases
its group. Turn sorting off to restore the shared order and drag rows in
the repository sidebar. The Working Tasks grid uses the shared order, and
saved Dashboards use their own arrangement.

A drop shows immediately. If another window has already reordered the list,
the Task still lands on the side of the target you chose. A refused drop
restores the last confirmed order in both lists and shows a Notice.

In **⌘K → Sidebar shows**, choose **Working tasks**, **Available**, or **Busy**.
Filters use current activity. A Task with both available and busy
conversations appears in both filters. **⌘1–9** and **⌃Tab / ⌃⇧Tab** follow
the visible rows. The open conversation stays selected if its row leaves the
filter.

### The backlog

Open a Wave and its open work nobody is running is one ranked list, the next
work first. Click a row and its brief opens under it; nothing starts until you
press Start.

```text
Product
demo-20260924  Objective ›                                               New
[All 46] Mine 1  Available 43                                        Search…
1 selected  [Start with feature ▾]  Claim  Edit  Move ▾  Abandon…  6 of 46 ↑ ↓
☑ ⌄ LOO-452  Customize terminal chords                 claimed by you      ···
             Let people rebind chords per repository and drive them from…
             Show all 412 words
☐ › LOO-456  Keep briefs readable on narrow windows                        ···
☐ › LOO-753  Retry provider launches        Infrastructure, claimed by Ana ···
☐ › LOO-781  Trim the launch prompt         Idle, at demo, PR #1902        ···
```

A claimed row says whose it is: "claimed by you" or "claimed by Ana". An
unclaimed row says nothing; the **Available** count already does. A row shows
its Wave when it isn't the one you're looking at. Most rows have never run. A
Task someone started and nobody holds now is here too, and says where it
stands: the status word its sidebar row would show, then its step and its PR.
A Task that is blocked or waiting adds a line with the reason. The backlog
doesn't run a started Task: its button reads **Open**.

**Objective ›** expands the Wave's objective and shows its linked tracker
Project, status, and sync, as on the Portfolio page.

- **Find.** Search matches titles and briefs. **Mine** is what you've claimed;
  **Available** is everything not claimed by someone else. Changing the filter
  or the search deselects the rows it hides, so an action reaches only rows
  you can see.
- **Select.** Click, the checkbox, ↑↓, ⌘-click, ⇧-click and ⇧↑↓ select. One
  selected Task shows its brief, cut at nine lines past 900 characters, and
  its chevron points down; click the chevron to close it. Several selected
  show none. ⌘A selects all and Esc clears.
- **Act.** The toolbar says what it acts on, "3 selected" or "Nothing
  selected", then acts on it. `···` at a row's end and right-click open the same actions: Open, Start, Claim,
  Edit brief, Move to another Wave or to the top, Move up/down, Copy ID and
  Abandon…. Abandon lists the Tasks it will remove and names the ones with a
  PR before it writes. The narrowest window drops the position and ↑↓ first.
- **Order.** Drag rows, press ⌘↑↓, or use Move ▾ › To top. The order is the
  Task's rank in its area, the same one `lf work ls --work product` prints and
  Linear shows. Over a whole repository, order belongs to each Wave, so
  reordering is off there.
- **Claim without starting.** Claim makes a Task yours so nobody else takes it;
  it runs nothing. Claiming a started Task picks it up where it stopped: it
  leaves the backlog for Working.
- **Undo.** ⌘Z undoes a reorder, a claim or a brief edit. If someone changed
  the brief since your edit, undo leaves it and says so. Start and Abandon
  aren't undone; an abandoned Task keeps its ID and history and can be reopened.

| Key | Does |
|---|---|
| ⌘↩ | Start, or open a started Task |
| C | Claim |
| E | Edit the brief |
| ⌘⌫ | Abandon… |
| ⌘↑ ⌘↓ | Move the selection up or down |

#### New Task

Press ⌘N anywhere, or **New** in a backlog, and say what you want:

```text
What do you want?

  Let people rebind chords per repository

In Product ▾, running feature ▾, Product's default

explore   ☺   plan   build   ship-review   ☺   deliver
You take part after explore and ship-review.

                                        Cancel   File   Start ⌘↩
```

The sheet opens on the Wave you were looking at. The first menu moves the Task
to another Wave or to the repository; the second picks its workflow, from
[the same list Start offers](#start-picks-a-workflow). After the comma is whose
choice the workflow is: the default of the Wave or repository named before it,
your own default, or "for this Task only" once you pick another. Pick the default again to go back.

The workflow shows its steps in order, with a marker where you can review
the finished work. The sentence below names those stops. A workflow with no
breakpoints reads “Runs on its own.” Change the menu and both lines update.

- **Start** (⌘↩) files the Task and runs it.
- **File** runs `lf work create` without `--run`: the Task lands in that
  Wave's backlog, selected, and nothing starts.
- **Cancel** (Esc) closes the sheet.

If the Task can't be filed, the sheet stays open with what you typed, "Not
filed." and the Machine's reason. If it is filed and its run doesn't start, the
request stays on screen with "Not started.", the error, **Try again** and
**Discard**.

#### A Task that has not started

Open a filed Task and it says what Start will do, in the sheet's words:

```text
[▶]   [Run: explore ▾]   ☺   plan   build   ship-review   ☺   deliver    Auto ◯   ✓

Not started

It will run feature, Product's default.
You take part after explore and ship-review.

[Start]   Start with… ▾
```

**Start** runs that workflow. **Start with…** lists the others; picking one
starts the Task on it. When the Machine would refuse the run, Start is off and
its tooltip says why. The brief beside it names the Task. In a Dashboard tile
it is one line: "Not started" and **Start**.

#### Start picks a workflow

Start runs a Task's Graph, which Desktop calls its workflow. The button names
the one it will run: `Start with feature`, the Task's own, else its Wave's, else
the repository's. ▾ lists the others, each with its description and how many
times it stops for you:

```text
✓ feature                 Explore, build and deliver                 2 stops
  code                    Build and deliver                          1 stop
  redesign                Rethink a started Task                     1 stop
  research                Investigate and report, with no PR         1 stop
  More ›
  Run without stopping
  deep-clean              Delete what an area no longer needs        never stops
  incident                Restore first, then fix the cause          never stops
  optimize                Move one number                            never stops
  quick                   Build a small, clear change and land it    merges without asking
  task-design             Draft the Task design                      never stops
```

Several Tasks whose workflows differ show the split,
`Start 3: feature 2, code 1`, and the menu opens with "Each Task's own
workflow"; clicking Start runs each on its own. Pick a workflow below it to run
all of them on that one. Workflows under "Run without stopping" never wait for
you; one that lands the PR before any stop, like `quick`, reads **merges without
asking** (`lf work auto off` still holds before `land`). **More ›** holds the pieces other
Graphs include, such as `build` and `deliver`, and Graphs with no
`description:` ([describe a Flow](orchestration.md#describe-a-flow)). A
Graph that runs for a Wave is not offered for a Task. The
[New Task](#new-task) sheet's workflow menu and an unstarted Task's
**Start with…** are this list.

Start reaches unstarted Tasks only. Select a started Task and the button reads
`Open`, with no ▾: it goes to the Task, where its step, its PR and what running
it would do are shown. A selection of both counts the unstarted,
`Start 2 with feature`, and the tooltip says "1 started Task: open it to
continue". Several started Tasks and nothing else leave Start off. When the
Machine would refuse every unstarted Task selected, Start is off and its
tooltip says why.

Starting several starts each one in the click. A Task the Machine refuses comes
back with its own Notice, and the others stay started. Started Tasks leave the
backlog and appear in the sidebar.

#### When the list is empty

Every empty list says why in one line and offers one step beside it: **Mine**
with nothing claimed offers **Show available**, a search with no match offers
**Clear search**, and an empty Wave or repository reads "Nothing is waiting in
this repository." beside **New**. When a read fails, the last rows you saw stay and
a Notice says so. A list too large to load at once says
`Partial: searching the 200 loaded`.

### When nothing is there, or something failed

A pane with nothing to show says what happened in a title, adds one sentence,
and puts the next step on a button:

| You see | Next step |
|---|---|
| **No planned Work in this repository.** Say what you want built, or talk it through first. | **New Task ⌘N**, **Open the repository conversation** |
| **Conversation not open.** | **Open conversation** |
| **Choose Work.** Pick a Task or a Wave in the sidebar, or press ⌘K to find one in any repository. | |
| **Selected Work is unavailable.** The latest plan does not include it. Its workspace and conversations are kept. | **Read the plan again** |
| **Nothing needs action.** No live or stopped work across these Waves. | **Show roadmap** |
| **This dashboard is no longer available.** | **Show working Tasks** |
| **No activity in this window.** Work creation, runs, PRs and steers appear here. | |

A repository with no Waves, no Tasks and no conversation opens on the first
row alone. **Open the repository conversation** starts the conversation and
brings the repository's page: the terminal, the backlog and its Tasks.

A failure names what failed, shows the Machine's message as it came, and keeps
**Retry**:

```text
This repository did not open

fatal: not a git repository (or any of the parent directories): .git

[Retry]
```

The message is selectable, so it can be pasted into a conversation. A state gets a button only for something Desktop can do from
there; one with no next step has none. In a dashboard tile the same state is
one line: its title and its button.

### Settings

Press **⌘,** to open Settings. Search for a pane, label, configuration key,
alias, description, Chat, Typography, Notification, Navigation preference, or
keyboard shortcut. Select a result with ↑/↓ and Return to reveal the
control. A switch in the results edits the destination shown beside it.

**General**, **Appearance**, **Shortcuts**, **Agents**, **Machines**, and
**Mobile** hold personal preferences. **General** includes Task Files autosave,
the Chat busy-send default (**Steer** vs **Queue**), **Activity**
(**Grouped**, **Full**, **Essential**), **Find position**, and **Live tail**.
Enable macOS **Notifications** for live waiting boundaries. Use **Machines** to
check connections and set the plan hub. **Open ~/.lf/config.yaml** opens the
global file for settings such as Machine pools and SSH forwarding.

**Project & Wave Config** holds agent overrides, Context, Git & Release, and
Machine placement. Pick a repository or Area from your Work tree (`work.ls`),
or use **Choose Checkout…** to select another directory.
**Applies to** selects a checkout or Area. **Save in** selects your file or
the shared file. Saving the first setting creates the file. **Open file…**
opens the current settings document in its associated app. If shared Wave
settings come from `GOAL.md`, Open shows the goal and **First change saves to**
shows the path to `config.yaml`. Once an edit creates the YAML file, Open shows it.
A dot beside the pane means the selected file declares a setting. Switching to
a personal pane keeps the checkout and destination ready for your return.

Expand **Skill or Graph step** to see launch settings for that target.
**Inspect general work** returns to all settings. A step needs an `id:` before you can save its
preferences. Git & Release applies to the repository. While viewing a Wave,
**Inspect repository settings** returns to its checkout. Opening a search result
selects general work or the checkout when the setting requires it.

**In effect** appears when the selected file declares a setting or another
source supplies a value beyond the built-in default. For example, open
**Project & Wave Config** on a checkout where the shared file sets
`context.diff: true` and your file sets it to `false`. Choose **Shared
repository settings**. The switch shows **On**. **In effect** still shows
**Off · My repository settings**. Expand it to see the candidates and paths.

- **Reset** removes a simple control’s declaration immediately. Clearing a text
  or number field also resets it. YAML editors preview removal with **Reset…**.
  For additional documents, **Save empty list** clears inherited entries. Reset lets them
  apply again.
- **Move to Shared Repository…** appears when the shared slot is empty. From
  a private Wave you can move to your repository settings. Review the YAML
  changes and the projected result before confirming. If either file changes
  the preview, review it again. **Finish interrupted move…** completes a
  partial move. If the declarations have diverged, **Dismiss pending move**
  keeps the current contents of both files.
- Switches and pickers save immediately. Text fields save on Return or focus
  loss. Escape discards the text. YAML editors have **Apply** and **Cancel**.
  **Undo** or **⌘Z** restores a saved edit even after switching destinations.
  If the declaration changed on disk, use **Refresh** to review it before
  retrying. A rejected edit leaves its field editable. An unavailable scope
  keeps the last reading visible and pauses edits. If the local server
  restarts, Settings reconnects automatically and enables edits when fresh
  values arrive.
  Settings and the CLI share the same [configuration files](config.md).

**Appearance** selects themes, sets **Interface density** (**Compact** by
default, or **Comfortable** for roomier strips, padding, and controls at the
same text size; also in the **View** menu), adjusts **Content size**
(`11–20 pt`, default `13 pt`) and **Code size** (`11–18 pt`, default `12 pt`)
independently across transcripts, Work pages, Markdown blocks, and code views
(keeping pane headings larger than content text and chrome sized to density),
or opens the color editor.
**Shortcuts** lets you record and reset keys for Desktop and repository actions.
Built-in app and editor shortcuts appear alongside them. Custom bindings are
saved by action name so they survive default-key updates. When two actions
share a key in the same window and scope, both rows show a conflict warning.
Pane-over-window sharing such as **⌘[** for window Back and Files’ Previous
File Location displays `Also used by <Title>`. Newly captured shortcuts include
Command, Control, or Option to keep them clear of typing.
**Mobile** shows a green dot and pairing code when
[phone access](server.md#phone-access) is ready. While **Machines** is open,
it checks up to four registered identities at once and distinguishes
connection errors from ended rentals.

## Loopflow for iPhone

Loopflow for iPhone opens on **Working**, listing open Tasks from `work.ls`
alongside live execution state from `machines.state`. The **Show** menu filters
the Task list, including **Ready for you**.

Tap **Ready** beside **Working** for checkpoints addressed to you and blocked
PR landings across the paired Machine and its registered peers. Tap a row to
read the question, answer it, or open a reported Session's transcript in Chat.
Your reply pins the reporting Machine and shows as **Sending** immediately. If
another device answered first, you see its winning answer. A refused reply
restores the draft and shows the Machine's message. If a reply drops before
confirmation, it shows **Reply unconfirmed** with **Check status** and queries
the origin Machine automatically when the link returns—resolving to the
recorded answer, clearing if the step moved on, or re-enabling the buttons
without ever auto-resending.

If a Machine goes offline, Ready keeps its last report with an **as of** time
and enables replies only when it receives a live report again. The Session
transcript in Ready is read-only. Open a Task in Working to use the composer
or its checkout.

Open a Task on your iPhone or iPad over Tailscale. A Task with a conversation
opens in **Chat**. Until it has one, it opens in **Changes**. Reading, steering,
and switching Tasks preserve the grid size of the terminal on your Machine.
[Connect your phone](server.md#phone-access).

- **Move between panels.** While viewing a Task, use the bottom **Tasks · Chat ·
  Checkout** tab bar (which stays beneath the software keyboard) or swipe right
  to the Task list and left to the checkout (**Changes**, **Files**, **Shell**).
  From the list, tap a tab or swipe left from the trailing edge to return to the
  selected Task. Swiping a row keeps its usual actions. Panels keep their scroll
  positions, and a swipe in progress keeps its place when you rotate.
- **Switch Tasks.** Tap the top-leading **Overview** grid button or the active
  Task pill in the header, pinch inward on the transcript, or press **⌘O** to
  open **Session Overview**. It shows conversations under the list’s current
  filter, repository, and Wave. Each tile carries a top status bar, with the
  Task title, a Machine badge for remote Tasks, and a lit stage surface on the
  active Session. An open stream supplies a live snippet. A saved snippet shows
  its time today or its date on earlier days. Cards without either show the
  Graph step when available. Tap a tile to open its Chat.
- **Task workflow actions.** The top header stays one calm row; open its `···`
  menu for **Run** / **Continue** / **Pause**, **Turn Auto on/off**, **Attend /
  Stop attending**, **Complete**, **Start from…**, and **Abandon** (along with
  any refusal reason) alongside Chat activity, **Live tail**, and Session
  switching. **Auto** runs through checkpoints and merges without waiting;
  **Attend** routes checkpoints to you.
- **Read a conversation.** Switch activity between **Grouped**, **Full**, and
  **Essential** in the Chat `···` menu (or **⌘⇧D** with a hardware keyboard). Scroll
  up or start a text selection to pause auto-follow. **Answering** shows the prompt for the
  reply you’re reading. Tap **Latest** to resume following and see new output. Drag down to
  dismiss the keyboard. Tap a long reply or tool output to expand it.
  **Load earlier** reads older pages across provider threads. Chat keeps up to
  eight earlier pages until you leave the Session or background the app. For
  further interactive Session history, open the terminal. Toggle **Live tail**
  in the Chat `···` menu or choose **Toggle live tail** in **⌘K** with a hardware
  keyboard. The phone caches only committed transcript rows.
  [Chat activity modes and live tail](#chat-and-tui-in-a-session-pane).
- **Browse details.** Tap a transcript path to see its diff or, for an unchanged
  file, its contents. Bare and Markdown `loopflow://` links in prose—and
  `loopflow://` links opened from other apps—resolve on the paired Machine and
  route to the target Task, Session, or `?path=<file>&line=<n>` file reference
  (if no Machine is reachable, a Notice explains why and the current pane
  stays). Files, directories, and diffs from the checkout open in
  the same sheet. **Whole file** opens the source from a diff. **Back** returns
  one page. **Close** or a downward drag on the sheet header dismisses it.
- **Checkpoints, review cards, turn diffs, and proof receipts.** Task Chat on
  iPhone renders the same inline Flow Checkpoint card (tap an option or press
  `1`–`9` with a hardware keyboard, or toggle **Steer instead** without losing
  your draft) gated on the same live Machine report as **Ready**—cached
  checkpoints are not surfaced for answering while offline or waking, replies
  pin the reporting Machine, and an unconfirmed reply resolves via **Check
  status** or automatic reconnect readback without auto-resending. Task Chat
  also renders inline `lf page` cards with **Open full page** in an
  offline sheet, collapsed per-turn **Checkout changes observed between
  snapshots** diff cards with intraline highlights and line-range notes, and
  collapsed provenance disclosures (**Continued automatically**, **Retried after
  step failed**). **Changes** shows the collapsible **Proof-of-work receipts**
  strip at the top of its scroll stream with exact verification commands and
  **Stale — edited since** markers when edits follow a passing check.
- **Switch Sessions within a Task.** The Chat `···` menu lists interactive
  Sessions, running headless Sessions, and the five most recently ended.
  **All Sessions…** opens the full headless list. A headless Session streams
  in the sheet while the parent Chat keeps its history and scroll position.
- **Switch harness or model.** Tap the model in the composer’s bottom row to
  open the [Harness & Model sheet](#switch-harness-or-model).
- **Steer without opening a terminal.** Below the transcript, the composer
  accepts typed or iOS-dictated text with the same live inline markdown styling
  and smart list, blockquote, and code-fence continuation on `Return`. It offers
  the **+** menu for references and handoff, and submits an explicit Session
  steer (with a `Steer │ Queue` switch during a turn or running headless Session,
  and **Send** when an interactive Session is idle). Once the Machine confirms
  it, the steer ID and delivery sentence appear beside the message. The eight
  newest saved steers in the Session update as they are received, keeping
  their last receipt while offline. Text drafts survive panel switches,
  backgrounding, and app relaunches. An ended headless Session shows
  **Ended · read-only** and keeps its receipts.
- **Paste or drop images.** Paste screenshots, Photos selections, Safari images,
  or image files into the composer. You can also drag in images on iPhone or iPad.
  The phone uploads each image to the Session’s Machine over Tailscale. While the
  Machine wakes or reconnects, the composer says **Wait for a live transcript.**
  Image chips stay on this device for the current app session.
- **Unconfirmed steers never auto-replay.** Each submission is saved on the
  phone with its Task and request ID before sending. If the link drops or a
  reply is lost, it stays marked **Delivery unconfirmed** across reconnects and
  relaunches: tap **Resend** to retry with the same request ID or **Dismiss**
  to clear it. The Machine that saved a steer remembers its receipt for one
  day. Resending after the Task moves can save a second steer on the new
  Machine. A rejected first send restores your draft.
  Switching to another paired Machine blocks resending steers saved under the
  previous pairing until you reconnect it, and forgetting a Machine deletes its
  cached transcripts, drafts, and unconfirmed steers from the phone.
- **Read while disconnected.** The line above the panels says **Reconnecting**
  and shows when the visible data was last read, if known. A longer outage
  shows **Retry**. Chat and Files keep their cached contents. The live tail clears,
  and Chat disables **Send**, **Steer**, and **Resend** until the link returns.
  If the last reading has no recorded end, Chat says **Was working as of HH:MM:SS** or
  **Nothing here says it stopped**.
- **Read a Session with missing history.** An empty interactive Session opens
  directly above the composer. A running headless Session awaiting its provider
  thread shows **No conversation yet**. An empty ended headless Session
  says **This Session ended with no recorded messages.** Missing or expired
  transcripts show the recorded turn count. **Transcript unreadable** offers
  **Retry**.
- **Use the raw terminal.** For an interactive prompt or provider picker,
  choose **Use terminal here** in the Chat `···` menu and confirm the grid
  takeover. For the
  checkout’s shell, choose **Shell**. If a forwarded attach ticket expires in
  flight, the phone fetches a fresh ticket and retries attach once without
  starting the Session or replaying input. Drag down to dismiss the keyboard.
  Scrolling keeps it dismissed. Returning to Chat, leaving the terminal’s
  panel, opening Overview, switching Tasks, or backgrounding the app closes
  the terminal link.
- **Tasks on another Machine.** The paired server routes Chat, Changes, Files,
  and Shell to the Machine running the Task. When the Task moves, the live
  transcript and live tail follow it. While waiting for the first live reading
  over a connected link, Chat shows its cached tail under **Waking Machine…**.
  **Hold** queues one message to send when the live reading arrives. **Cancel**
  returns it to the composer. After 30 seconds, **Machine is still waking** offers
  **Try again** and keeps the message held. If the read fails, Chat keeps its
  cached rows, returns the message to the composer, and offers **Retry**.
  Relaunching the app before the Machine answers restores the text as a draft.
  If the Machine
  answers that the conversation is missing, Chat shows **Session not found** with **Retry**
  (and **Use terminal here** in the Chat `···` menu on interactive Sessions).
- **iPad and hardware keyboards.** On iPad, Loopflow uses the same full-width
  three-panel deck as iPhone (and Continuity between Mac and iPad labels the
  device as `iPhone`). Shortcut hints stay hidden on touch-only devices; when a
  hardware keyboard is connected to iPhone or iPad, hints appear and these
  shortcuts are active:

  | Key | Does |
  |---|---|
  | `1`–`9` | Answer an open Flow Checkpoint option in served order |
  | **⌘[** / **⌘]** | Move left or right across the three panels (Task list · Chat · Checkout) |
  | **⌘O** | Open the Session Overview grid |
  | **⌘F** | Find in the loaded transcript |
  | **⌘⇧D** | Cycle transcript activity (**Grouped**, **Full**, **Essential**) |
  | **⌘S** | Stash or restore the current draft |
  | **⌘K** | Open the Chat command list |
  | **⌘↩** | Send or steer from the composer |
  | `↑` | Recall your last sent prompt (in an empty composer) |

### Pick up between Mac and iPhone

Open the composer’s **+** menu and choose **Continue on iPhone** on Mac (or
press `h` with the transcript focused in an interactive Session). Chat saves
any pending draft text and records the bottom-most visible item together in one
atomic request pinned to the owning Machine; if the Task moved or another
device edited the draft first, the handoff returns a conflict and leaves your
local draft untouched. The action
becomes available once an item is visible. To hand off in the other direction,
choose **Continue on Mac** in the Chat `···` menu or the composer’s **+** menu
on the phone. Both actions leave the running terminal and its grid untouched.

Open the same Session on iPhone. If the handoff is newer than the last
transcript the phone received, Chat scrolls once to the marked item. An open
Chat follows a new handoff as it arrives. The mark works inside a folded
**Grouped** work summary or a hidden **Essential** item. It appears only while
the item is in the loaded window.

```text
─────── Read on Mac up to here ───────
  (newer turns and tool runs below)

Mac is drafting (38 chars) · Continue here
[ Message …                               ]
```

Tap **Continue here** to move the text into the phone’s composer. If it already
contains text, Chat asks before replacing it. The Mac clears its confirmed
copy if you haven’t edited it, even if the phone sends it before the Mac wakes.
Attachments and stashed drafts stay on their device.

An ended headless Session stays read-only. You can read its transcript and any
catch-up summary, but can no longer share a draft or send a reading handoff.

Each Session has one shared draft. Typing saves it after a short pause, and
sending or emptying the composer clears it immediately. Other devices see the
holder and character count until they claim it. The owning Machine keeps drafts
and handoffs in memory and prunes them on writes after 24 idle hours. Requests
follow a Task when it moves Machines, but its saved position and draft stay on
the previous Machine. Local composer text survives a disconnect or server
restart. Desktop, iPhone, and the Machine server need compatible protocol
versions for Chat and steers.

After a disconnect, Mac sleep, or iPhone suspend, Chat counts committed activity
past the last received item. A relaunched iPhone uses its cached transcript and
receipt time. Switching to another Mac app keeps the transcript live.

```text
While away (4 min): 2 turns finished, 3 commands ran, none failed.
```

The summary counts finished or interrupted turns, commands, file edits, failed
tools, and omitted records. An empty interval stays quiet. If the last received
item has aged past the loaded window, Chat reports that limit. When both rules
appear, Chat scrolls to the reading handoff.

## Script Desktop

`lf desktop` is Desktop's pane and window API, the equivalent of tmux's or
cmux's CLI:

```bash
lf desktop run 'cargo test -p loopflow'           # new shell tab in this Task's worktree
lf desktop wait -p shell:2 --for 5m               # wait and exit with that command's status
lf desktop capture -p shell:2 --trim | tail -3    # read terminal output
lf --work LOO-12 desktop send -p session 'also cover the timeout path'   # draft text, not sent
lf desktop do toggle-chat -p session              # flip an interactive Session pane between TUI and Chat (⌘⇧G)
lf desktop do chat-find -p session                # open in-thread Find in Chat (⌘F)
lf desktop browse http://localhost:5173
lf desktop move -p browser --destination session --axis vertical
lf desktop goto 2                                 # same as ⌘2
lf desktop capture -p backlog                     # the Wave's backlog as text: counts, then rows in order, each with who claimed it
lf desktop zoom --on -p backlog                   # zoom a pane; --off restores
```

Without `--work` or `-p`, commands act on the terminal they ran in. `--work`
selects the base view. `-p` targets a pane
(`session`, `shell`, `browser`), Wave view part (`backlog`, `tiles`), tab
(`shell:2`), or Dashboard tile (`3`, `LOO-12`, `TILE/PANE`). `lf desktop state`
lists every part. `send` types without submitting; `send-key enter` submits.

## Build your own view

Every surface, including Desktop, tmux plugins and custom GUIs, reads the
same `--subscribe --json` streams (NDJSON, one line on every change until stdin
closes):

```bash
lf work ls --subscribe --json
lf work show LOO-12 --subscribe --json
lf memory ls --subscribe --json
lf session ls --subscribe --json
lf session transcript <id> --subscribe --json
lf repo tracker --subscribe --json
lf desktop view ls --subscribe --json
```

Each line is `{"answers": null, "unavailable": null, "body": {…}}`, where
`body` matches `--json` alone (send `{"id": 1, "args": {…}}` on stdin to update
filters; see [Work](work.md#see-where-everything-stands)).

**Work list rows** from `lf work ls --json` carry saved planning in `task`,
the local execution reading in `execution` (the same Work entry as in
`lf machine state --json`), and the last published PR in `pr`. A claim on
another Machine appears in `runs_on`. Its execution is unobserved here, so
`lifecycle` is null for that open Work and it does not match a local
`--state` filter. Closed pages wrap the same rows in `{ "tasks": […], "next": … }`.

**Session record shape** (`lf session ls --json`):

```json
{"id": "session_…", "title": "Search transcripts", "provider": "claude", "interactive": true,
 "state": "active", "availability": "available", "work": "task_…",
 "cwd": "/src/loopflow.loo-12",
 "turn": {"id": "5b0c…", "state": "ended", "started_at": "2026-11-10T16:25:37Z",
          "ended_at": "2026-11-10T16:27:51Z", "model": "claude-opus-5-5",
          "usage": {"input_tokens": 41200, "cached_input_tokens": 38000, "output_tokens": 1100}}}
```

`availability` is `"available"` when ready for your next turn and `null` while
working. Raw provider sessions started outside `lf` appear with `"raw": true`
and their provider conversation ID.

`lf session transcript <id> --subscribe --json` streams replacement pages.
Clients reading the same conversation share its cached tail. Each page holds
up to 64 items and 256 KiB. For paging, text chunks, and the JSON contract, see
[Live bounded transcripts](telemetry.md#live-bounded-transcripts).

One-shot helpers for custom hosts (these work without macOS or Desktop):

```bash
lf desktop view show 'wave:product'       # resolve a Dashboard query for your own host
lf --work LOO-12 open --link --json       # target, fallback command, and route
lf desktop events --json                  # stream Desktop window and pane changes
lf help desktop --all --json              # full schema of every Desktop command
```

Programs running in a Desktop shell can also emit OSC 7501 (Rex's Program
Status protocol) to mark a pane available when waiting for input.
A live interactive Session that reports a finished turn is Available once
its last working report clears. Typing dismisses finished and error reports.

## Reference

| `lf desktop` exit | Meaning |
|---|---|
| 0 | Done |
| 1 | Failed, or Desktop API version mismatch (update Desktop) |
| 2 | Bad arguments or query |
| 3 | Target missing or ambiguous; nothing changed |
| 4 | Desktop unreachable (not running or not macOS) |

Run `lf desktop actions` for every verb and shortcut. Full flags:
[`lf open`](lf-reference.md#lf-open), [`lf page`](lf-reference.md#lf-page),
[`lf desktop`](lf-reference.md#lf-desktop).

Next: [Telemetry](telemetry.md): cost, context budgets, transcripts, and
health checks.
