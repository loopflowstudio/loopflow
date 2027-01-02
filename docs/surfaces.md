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
lf open --work product --workspace            # open the Wave's overview (Wave tab + started Tasks)
lf open --host rex --scope loopflow/product   # same Wave overview from any directory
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
  handler on Mac, and Loopflow Mobile registers `loopflow:` and resolves
  links through the paired Machine).

`lf session rename SESSION 'Resume repair'` updates the terminal title via
standard OSC sequences, plus native Rex window labels, cmux tabs/workspaces,
and tmux windows; Repository, Wave, and Task Run status update live
([Live tab titles](workspaces.md#live-tab-titles)). Herdr users can configure
title display in Herdr's own settings.

## Review pages

Review skills compile HTML pages under `.lf/scratch/`. For
example, `tech-review` opens a map of internal seams and public interfaces and
links ranked decisions back to the map nodes they cover. You can
annotate and answer from any host.

```bash
lf page show .lf/scratch/ship-review.html                  # opens in your browser
lf page show .lf/scratch/ship-review.html --print          # print the local URL without opening a window
lf page show .lf/scratch/ship-review.html --host browser   # force the browser
```

| Where you work | How the page opens | How to reply |
|---|---|---|
| Browser beside Rex or any terminal | `lf page show` opens and prints `http://127.0.0.1:<port>/<token>/f/<path>` | `⌘↩` uploads marked screenshots and calls `steer.send` through `lf server`. The dock shows the delivery result. |
| Loopflow Desktop or Mobile | Open a card in **Chat** or a full page in **Companion → Review** | Send answers and notes with your next **Chat** message or Desktop **Steer**. In Desktop **TUI**, click **Insert** to paste them into the prompt. |
| Headless Graph step (`lf -b` / auto) | Prints the local URL and exits without popping a browser window | Open the URL or file when ready |
| Terminal or stand-in Session | `lf ready` shows the path and `lf work show <ID>` lists open controls | [Pass reply lines](orchestration.md#answer-review-page-controls) directly to `lf run … --reason - <<'EOF'` |
| Offline (`file://` or stopped server) | Double-click the file | `⌘↩` copies the text reply and reports any omitted images |

A checkpoint links to the last compiled page in the Run’s Workspace that
the immediately preceding Flow step showed with `lf page show`. Opening a
page from a separate terminal or chat leaves that link unchanged.

Desktop and Mobile list unanswered checkpoint pages under the Workspace
hosting the Run. An amber dot appears only while the Run is **Waiting** for
your answer. In Desktop **Brief**, choose **Open full page**.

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
- **Zoom an image.** Click or tap an unlinked image to fit it on screen.
  For large images, click again or choose **1:1** to inspect natural pixels.
  Scroll or pan to see more, then choose **Fit** to return. Use the arrows
  or `←` / `→` to step through visible images. Click a mark badge to read its
  note. Click **Close** or the backdrop to return to the page.
- **Mark screenshots and HTML.** Click **Mark** beside **Comments** or press
  `M` outside an input. On a screenshot, even while zoomed, click to pin or
  drag to draw a box. On touch screens, tap to pin and drag to scroll. On
  HTML, hover to outline an element, then click it or drag across a region.
  Press `Esc` to dismiss the editor, close **Comments**, exit Mark mode, and
  close zoom, one step per press.
- **Save a mark.** Choose **Incorporate**, **Like**, **Iterate**, or **Cut**,
  write a note, or do both. `Esc` cancels the editor. Each saved mark keeps
  its number across edits, deletions, and sends within the same page build.
  Use **Comments** to jump to a mark, edit it, or delete it.

  On send, each marked screenshot adds one numbered PNG to the reply
  (up to 2048 px on the long edge). Its path precedes the notes—checkout-relative
  from Desktop and Mobile, or absolute from browser loopback.
  HTML marks identify the element by selector and, when available, `data-region`.

  ```text
  .lf/scratch/attachments/chat-dark-marked-a1b2c3d4.png

  (1) `.lf/scratch/ship-review.html` #1 [Iterate] `screenshots/chat-dark.png` box x 0.12–0.48 y 0.3–0.55 — gutter too tight (2) `.lf/scratch/ship-review.html` #2 [Cut] `data-region="sidebar"` (`#sidebar`)
  ```

  Desktop and Mobile show pending PNGs above the Chat composer. Delete the
  last mark on a screenshot to remove its chip. **Chat** and Desktop’s **Insert**
  save images in the Session checkout. If saving fails, your draft, notes and
  marks stay intact. Desktop’s **Steer** field has no single checkout, so it
  leaves the entire queue in place and shows `Marked images need a Session checkout.`
- **Focus panels, architecture maps, and sibling links.** Click any `<lf-map>`
  node or `data-show` trigger (or press `Enter`/`Space`) to
  switch `data-panel` views in place. The URL hash tracks visible, non-default
  selections (`#view:api&node:run`). A plain `#id` link opens only the panels
  needed to reveal its target. In a browser, open each sibling page with
  `lf page show` because a loopback token only serves its own HTML
  file and stamped `.lf/scratch/` images.
  In Desktop and Mobile, `#section` scrolls in place. In a live Review,
  `tech-topics.html#topic:7` opens the sibling page at topic 7 and
  `tech-map.html#node:work` returns to the map with the Work panel open.
  Switch to `topic:8` and run `lf page build .lf/scratch/tech-topics.page.html`.
  **Companion → Review** reloads the page at topic 8 without taking focus.
  Rebuilding a sibling leaves the open page alone. Desktop keeps your scroll
  position, adds no Back stop, and reopens the last panel after a relaunch.
  Comments, choices, and replies go to the Work that owns the linked page
  and cite its path. Links to `.page.html` sources and other files carry
  only line numbers (`#L12`).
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
  Desktop hides the browser dock. The Work’s queue survives switching
  **Companion** modes and clears on **Send** in **Chat**, **Steer**, or
  **Insert** in **TUI**. HTML diffs in **Changes** stay read-only.
- **Direct action buttons.** A button wired to a Loopflow operation (for
  example, **File Task now**) is separate from the reply queue. Clicking it
  shows the operation kind and fields inline in the browser or in a native
  confirmation dialog in Desktop and Mobile. Confirm to run it and replace the button
  with an in-place receipt
  (`Filed LOO-1200`). It never enters the browser dock or Desktop's comments
  strip; if you also send queued notes with `⌘↩`, a short
  `[already ran: work.create → LOO-1200]` suffix rides along so the agent does
  not repeat it. Offline, clicking the button adds `Run: …` to the reply for
  clipboard copy.

Drafts are keyed by file path and build hash: reloading the page keeps them,
and rebuilding the page starts clean. In a browser, run `lf page show` again
after rebuilding.

On Mac and iPhone, **Chat** reads the `controls` in the compiled page’s
`#lf-page` stamp to show an inline card without parsing HTML. The card and
**Companion → Review** share selections and a comment queue. Choose an option
in either view and it appears selected in both. Missing files, pages without
controls and files larger than 256 KiB appear as plain links.

If `lf server` stops or restarts while a page is open in a browser (or a
stale URL fails to reconnect), the page shows a banner
(`Loopflow server disconnected — run lf page show <path>`) and `⌘↩` falls back
to copying. Browser loopback serves checkouts on this Machine. For peer-owned
Tasks, open **Review** on Desktop or Mobile.

Desktop and Mobile load Review pages on `about:blank` without `localStorage`.
Hand-written pages open without a dock or access to sibling files. On live
pages in **Companion → Review** and Mobile Chat/Files sheets, a tag like
`<img src="shot.png">` can trigger **Files beside this page did not load**.
Embed styles and scripts directly and use `data:` URIs for images, then reload
the self-contained page to clear the notice. For PNG and JPEG captures under
`.lf/scratch/`, `lf page build` can stamp them for display in live Review.
For the same missing file after merge, the notice reads **Files beside this
page were not kept.**

Review detects failed relative image and script loads, even after the page
opens. At `DOMContentLoaded` it also checks stylesheets, frames, objects and
audio or video sources. CSS `url(...)` references and blocked network URLs
(including `//`) never trigger the notice. In a browser, `lf page show`
serves hand-written HTML unchanged. Unstamped sibling files return `404`.

Passing a raw `*.page.html` source to `lf page show` exits with the
`lf page build` command instead of serving uncompiled tags. When a Task's PR
merges, Loopflow [retains pages and verified captures](work.md#review-pages-and-landed-work)
for **Companion → Review** and `lf work review`. Retained copies of newly
compiled pages open read-only. You can still explore panels and maps, zoom
images, follow hash links, and toggle diff notes. A short explanation replaces
each skipped capture.

The [retained page](work.md#review-pages-and-landed-work) shows answers sent
through the browser dock, **Chat**, **Steer**, `lf steer`, or `lf run --reason`
(inline or `--reason -`). For example, **File Task** stays highlighted and
disabled after you send its reply. Prose comments and **TUI** inserts leave
the card unanswered.

To author or customize review pages and components, see
[Build and customize review pages](orchestration.md#build-and-customize-review-pages)
or run `lf help page`.

## Loopflow Desktop

Desktop opens the saved Work tree and Machine reports immediately. An
**as of** time shows when each cached report was current. Desktop then follows
`work.ls` and `machines.state` on your local server. If a Machine becomes
unreachable, its last report stays visible with the reason. Controls that
require that Machine become available again when it reports live. When any
Machine reports low disk space, a cleaner issue (including an unreadable
cleaner receipt), or a cached/unreachable report, Desktop shows a compact
warning icon and count at the trailing edge of the header at the exact same
height so panes never shift. Click it to read each Machine's name, verbatim
sentence, **as of** time, and **Retry**; the indicator disappears once every
Machine is live and healthy.

```text
┌───────────────────────────┬────────────────────────────────────────────────────────┐
│ ● ● ●  ◧ ‹ All repos…     │ ‹ ›  platform  Wire server                  ● 3   ⚠ 1  │
│ [L] loopflow           ⌄  │ ┌──────────────────────────────┐ ┌───────────────────┐ │
│ Search                ⌘K  │ │ Wire server ▾   Chat│TUI  ⋯  │ │ Brief [± ▤ ⟳ ◫] ⋯ │ │
│ All Work               M  │ ├──────────────────────────────┤ ├───────────────────┤ │
│ Waiting 2 Working 1 Att.  │ │ Added retry backoff and ran  │ │ mini · Run #4     │ │
│                           │ │ the transport suite.         │ │                   │ │
│ ▾ platform                │ │ ▸ Checkout changes · 3 files │ │ Brief             │ │
│   ● Wire server           │ │                              │ │ ▸ Proof-of-work   │ │
│   ○ Delivery              │ ├──────────────────────────────┤ │   receipts · 4    │ │
│ ▸ ● billing               │ │ Checkpoint · ship-review     │ │                   │ │
│                           │ │ [ 1 Continue ] Steer instead │ │ Workflow,         │ │
│                           │ ├──────────────────────────────┤ │ Children,         │ │
│                           │ │ Steer …                      │ │ Workspaces,       │ │
│ ⚙                         │ │ [+]   Claude · opus ▾  [ ↑ ] │ │ Settings & Spend  │ │
└───────────────────────────┴────────────────────────────────────────────────────────┘
```

Desktop restores your open windows on launch. The first time, it opens
**All repositories** (`M`). Opening Work shows its conversation without
changing attendance or starting a Session or Run. Use **Companion** to read
the brief, review changes and landed Work, browse files, and follow the
workflow alongside it.

- **Scope a window.** Pick a repository or parent Work from **All repositories ⌄**
  above Search. In the sidebar, double-click a repository or any Work with
  open children to narrow the window to it. You can also click the chevron
  that appears on hover or press **⌘↓** with the sidebar focused. A single
  click or `Return` opens the Work and keeps the current scope.
  - Try `→` on `loopflow` at **All repositories**. In the repository outline,
    double-click `flow`. Press `→` on `LOO-1270` to see its children inline,
    then **⌘↓** to scope the window to `loopflow › flow › LOO-1270`.
  - Click `‹ <parent>` beside the sidebar toggle or press **⌘↑** to go up one
    level. The sidebar cursor returns to the scope you left. The current Work
    stays open if it belongs to the new scope. Otherwise the window shows
    **All repositories** at the root or **All Work** inside a scope.
  - The picker shows the same branches as the root sidebar, plus the
    current scope's path, even in a set-aside repository. When scoped to
    `loopflow`, choose **Open “loopflow”** for its Brief, Sessions and **Agents**.
    At the root, **Open “All repositories”** returns to the table and selects
    the header.
  - You can also right-click a repository or parent and choose **Scope Window
    to “\<name\>”**. Press **⌘[** to undo a scope change.
- **Open another window.** Press **⌘N** or choose **Open in New Window** in
  the scope picker to open the table at the same scope. Each window keeps
  its own history, sidebar, split dividers and terminal viewers. Two windows
  can show the same Session or Shell. Focusing or typing in a terminal sets
  its size.
  - Right-click a sidebar or table row and choose **Open in New Window** to
    open it directly. Repositories and parents open at their own scope,
    with the full path in the window title. Leaves open under their nearest
    eligible parent or repository. Unbound Workspaces and Sessions open at
    **All repositories**.
  - Desktop forgets closed windows except the last one, which **⌘N**, the
    Dock icon or a relaunch can restore. A scope stays open when its last
    child ends. If the scope ends or disappears, Desktop falls back to the
    nearest live enclosing scope.
- **Navigate across scopes.** **⌘K**, breadcrumbs and Waiting entries stay
  in the current window when it contains the destination. Otherwise Desktop
  brings forward the narrowest window that contains it, preferring the most
  recently active one on ties. Links, notifications and the Repositories window
  use the same selection rule.
  - If no window contains the destination, Desktop widens the current or
    last active window just enough to include it. Going from `loopflow › platform`
    to `loopflow › billing` widens to `loopflow`. Going to another repository
    widens to **All repositories**. **⌘[** restores the previous scope and Place.
- **All repositories and All Work.** Press `M` to open the current scope's
  table. Inside a scope, **All Work** sits beneath Search. Search the subtree or
  filter by status (**All**, **Waiting**, **Working**, **Stopped**, **Idle**).
  When space is tight, the filters share one menu. At the root you can also
  switch between **Repositories** and **All records**.

  The table, **⌘K**, and Work pickers match any part of a title, short name,
  or tracker identifier and only the start of a Work ID, just like
  [`lf work ls`](work.md#see-where-everything-stands). In the table and
  pickers, matching a title or short name also includes descendants.

  ```text
  [ Repositories | All records ]   All  Waiting 2  Working 1  Stopped  Idle   [ Search … ]

  Work                            Open  Waiting  Working  Stopped  State
  ────────────────────────────────────────────────────────────────────────────────────
  ▾ loopflow                        11        2        1
    ▾ platform                       2        1        1
      ● wire-server                                                Waiting
      ○ delivery                                                   Working
    ▸ billing                        7        1
  ▸ api  loopflowstudio/api          3
  ▸ docs                             1
  ```

  - **Columns and drill-down.** A canvas at least `700 pt` wide shows **Work**,
    **Open**, **Waiting**, **Working**, **Stopped** and **State**. **Open**
    counts unended descendants at every depth. Zero counts stay blank.
    **State** shows the leaf status, a Machine's `as of` time for Work known
    only from cached reports, or a reason in **All records**. For a leaf with
    [queued completion](#changes-show-at-once), **State** also shows the
    completion label. Hover for the full sentence. Clicking a
    row's **Waiting**, **Working**, or **Stopped** count drills down
    into that branch. Choose **All** to return to the tree with your
    expansions intact. Narrower canvases keep **Work**,
    **Open**, and **State**, folding counts into phrases such as
    `2 waiting · 1 stopped`. **Waiting** counts each Work once. The header
    `● N` trigger counts live waiting items.
  - **Names and disambiguation.** Each row shows the short name or title on
    one line. Hover the name for the full title and tracker identifier. Open
    the Work to see its title in the window header. When repositories share a
    name, Desktop adds a label beside each name in the **All repositories** /
    **All Work** table, the sidebar, **⌘K** and **⌃Tab**. For example,
    `api  north/api` and `api  south/api` both match `api`. Search ignores the
    added labels. Desktop uses the first detail that distinguishes the
    repositories in view, trying remote `owner/repo`, checkout parent folder,
    reporting Machine label, short Work ID and full ID in that order.
  - **Keyboard and context actions.** Move with `↑`/`↓`, expand or step in with
    `→`, collapse or step out with `←`, and press `Return` to open the Work.
    Press **⌘[** (Back) to return to the table with your scroll position and
    cursor restored. Right-click a Work row to **Attend** or **Unattend**,
    **Open in New Window**, **Scope Window to “\<name\>”** (on a repository or
    any Work with open children), or **Abandon Work…** (on open Work
    inside a repository).
    At **All repositories**, unbound Workspaces and Sessions appear at the
    bottom under **All**, where a local unbound Session can be bound to Work
    from its Page. Provider limits
    appear above the table. Machines reporting an identical limit share one
    callout with their names and any cached reading times.
  - **Repositories vs. All records.** Available at **All repositories**.
    Desktop, Mobile, and `lf work ls --all`
    share the [server's set-aside list](server.md#machine-routing).
    The **Repositories** view keeps a repository visible if any Machine
    reports a current checkout or execution in its subtree (attended or held
    Work, live or dormant Sessions, live Workspaces, or an unended primary Run).
    Open plans alone do not keep a missing or temporary checkout visible.
    Unreadable checkouts stay current unless removed, excluded by manual
    membership, or superseded by another ID. Deleted temporary checkouts
    report `temporary`.
    If a Machine has no live or cached reading, every repository stays
    visible and the footer names each missing Machine.
    Switch to **All records** or click **N set aside** in the sidebar footer
    to see each Machine's reason, such as
    `Not in the manual list (/src/other). · Desk`. Hover a clipped reason
    to read it in full.
    Searching in **Repositories** with zero matches
    offers a one-click jump (**N matches in set-aside records**) when set-aside
    records match. Desktop saves your **Repositories │ All records** choice in
    that window's preferences without adding a Back/Forward history entry.
- **Sidebar index.** At **All repositories**, below **Search** (**⌘K**) and
  the filters, the sidebar shows each visible repository and its immediate
  children that have open children of their own.

  ```text
  [L] loopflow             ▁▄▂▆
      1 waiting · 1 failed · 3 working
    ● platform
      1 waiting · 2 working · 9 open
      ──────────────────────────
    ○ billing
      1 working · 7 open
  [A] api (north/api)      ▂▁▅▃
      Last turn Dec 4 at 3 PM
  ```

  - **Repositories** have a monogram and a serif name. The 24-hour sparkline
    appears when at least one hour has measured tokens. Below the name you'll
    see Run counts, **Last known activity** for cached reports, or the last
    turn when available. Set-aside records stay in **All repositories → All
    records**.
  - **Branches at All repositories** show a semibold name and a dot for the
    most urgent live Run in that branch, including the parent’s own Run.
    The second line shows nonzero counts and the remote Machine, if any.
    When the last open child ends, the branch leaves the index. You can
    still find the parent as a leaf in the repository outline.
  - **Inside a scope**, parents and leaves appear together in rank order
    below **All Work**. Parents with open children have semibold titles.
    Click the leading chevron to expand a parent inline. The trailing chevron
    scopes the window to that parent. Collapsed parents show the most urgent
    live Run in the branch. Expanded parents and leaves show their own Run.
    Filters reveal matches and their ancestors, hiding the disclosure
    chevrons. Clear the filters to restore the expansion state shared with
    the **All Work** table.

  An amber dot means **Waiting**, red means **Failed**, a hollow circle means
  **Working**, and a muted dot means **Stopped** without failure. **Idle**
  leaves the slot empty. Hover a dot for the full sentence and Machine.
  Pausing Work clears its failure dot on that Machine. A bell marks attended
  Work. A leaf shows its [queued completion](#changes-show-at-once) beside
  its title when both fit. Hover the title for the full sentence and Machine
  even when the label is hidden. If the current Work is hidden, its nearest
  visible ancestor is highlighted.

  Use the arrow keys or type a name prefix to move, `Return` to open and
  `Space` to toggle triage selection. At **All repositories**, `→` scopes into
  the selected repository or parent. Inside a scope, `→` expands a parent or
  moves to its first child. Press `←` to collapse a parent, move to the parent
  row, or go up one scope from a top-level row that isn't expanded.
  The footer holds Settings (**⌘,**). At **All repositories**, **N set aside**
  opens **All repositories → All records** and clears its search and status
  filters. If nothing is set aside, the footer names any Machine that hasn't
  reported.
- **Agents drawer.** Open a repository or parent Work's conversation. If any
  descendant is **Waiting**, **Working** or **Stopped**, a strip such as
  **› Agents  1 waiting · 2 working** appears below the composer or TUI. Click
  **Agents** to see up to five rows at a time and scroll for more. Each row
  shows a Work title, status sentence and remote Machine, if any. Click a
  row to open that Work. **Back** (**⌘[**) returns to the parent.

  While a step runs, its row also shows the harness and model, as in
  **Codex · gpt-6.2-sol · Studio Mac**. If the harness chooses its own model,
  the row omits the model name. Narrow rows hide the harness and model
  together. Hover the row to see all details.

  Each open descendant appears once, using its most urgent live report.
  **Waiting** comes first, then **Failed**, **Working** and other **Stopped**
  Runs. The drawer omits **Idle** Work and cached reports. The parent's own
  Run stays in its Session pane.

  Each window remembers whether you expanded **Agents**. The drawer starts
  collapsed and stays available with the sidebar hidden (**⌘\\**). With
  **Open beside**, only the active Session shows **Agents**. When the drawer
  is absent, find children in **Brief**.
- **Attend and Unattend.** Click the bell in the **Brief** header or on a
  hovered or focused sidebar row. You can also right-click a Work row in the
  sidebar, **All repositories**, or **All Work** and choose **Attend** or
  **Unattend**. The menu affects only that row, even when others are marked.
  Hover the bell or menu item to see who receives checkpoints. If a required
  Machine is offline, the tooltip explains why the control is disabled and
  names the Machine when possible. Changing attendance keeps the current Work
  open. Closing the window leaves attendance unchanged.

  - **Attend** sends checkpoints to you on the Machine shown in the tooltip.
    For a Task, Desktop uses the Machine running your claim, then your
    `machine.tasks` preference, then this Mac. A teammate’s claim leaves your
    preference in effect. Repository roots and Work outside a repository stay
    on this Mac. If the default changes while the menu is open, **Attend**
    still uses the Machine the menu named.

    Run `lf config set machine.tasks mini` in a repository and hover the bell
    on an unowned Task there. The tooltip updates live to read
    `Attend · Its checkpoints come to you on Mini. Its conversation can answer
    for unattended Work beneath it.` If Mini is offline, the disabled bell
    says `Attend · Mini is offline.` If this Mac cannot choose a route
    (for example, because it can’t read the config file), the disabled bell says
    `Attend · This Mac can't choose a Machine for this Work.` Cached reports
    from other Machines don’t block **Attend**.
  - **Unattend** clears attendance on every Machine holding it. Only those
    Machines need to be online. If this Mac and Mini both hold attendance
    and Mini is offline, the disabled bell says `Unattend · Mini is offline.`
    Once unattended, this Work’s conversation stops waking automatically.
    The nearest attended ancestor with an open, interactive primary
    conversation on the same Machine receives its checkpoints. If none
    qualifies, they still come to you.

  If a Machine refuses, Desktop posts a notice and restores the previous
  setting there unless another window already changed it. Retrying
  **Unattend** targets only the Machines still holding attendance. See
  [who receives checkpoints](orchestration.md#where-a-person-takes-part).
- **Sidebar filters.** Each chip counts matching Work below the current scope
  once. A collapsed parent row can represent several matches. Expand it, scope
  into it, open **Agents**, or click `● N` for waiting items.

  **Waiting** matches `lf ready`. It includes checkpoints addressed to you,
  blocked PR landings, and failed queued completions, even on unattended
  Work. Checkpoints addressed to a parent’s Session stay out of Waiting.
  **Working** shows live working Runs outside Waiting. Failed Runs and CI
  incidents appear under **Stopped** in **All repositories** / **All Work**.
  New failures trigger notifications.

  Combine **Attended** with a status or choose a **Machine** to narrow the
  list. Filters keep enclosing branches visible. Their summaries still cover
  the whole branch.
- **Canvas running head.** The `32 pt` canvas header sits directly above the
  top-row panes with zero vertical gap, aligning top-row framed panes with the
  sidebar scope header. It carries icon buttons for Back/Forward (`‹ ›`),
  clickable muted ancestors (using short names and dropping left ancestors when
  narrow) beside the active Work's full title once in crisp semibold sans, a
  trailing `● N` trigger for the Waiting popover, and a compact warning
  icon plus count when any Machine has a disk notice, a cached/unreachable
  report, or an ended Work checkout that needs action to finish cleanup. The
  count is the number of affected Machines. Click the icon to see Machine
  health. Disk and connection reports show the Machine name, its sentence,
  the **as of** time when available, and **Retry** to refresh reports.
  Only live Machines list stuck checkouts. Each checkout shows the Work title
  or branch, the cleanup sentence and the Machine name. Click it to open the
  Workspace **Brief** and inspect **Changes** and **Files**, even when the
  sidebar hides ended Work. When the sidebar is visible in a scoped window,
  the breadcrumb trail omits the scope and every ancestor above it so
  location is never repeated. Collapse the sidebar (**⌘\\**) to show full
  crumbs (including the scope crumb on **All Work**). Click the **All
  repositories** crumb to return to the root table in this window. Only live
  reports count in `● N`. If the Work-list or Machine-report stream fails, the title and crumb
  slot switches to a same-height inline alert (click for the full message) with
  **Retry** without hiding navigation, `● N`, or Machine health. The sidebar
  toggle icon (**⌘\\**) lives in the top `32 pt` zone clear of the window
  buttons, alongside the quiet `‹ <parent>` back link when scoped.
- **Command Palette.** Press **⌘K** to search app-wide across Work,
  Conversations, Companion modes, files in the active Workspace and
  available commands. **Esc** returns focus to the previous pane or terminal.
  - **⌘K** lists only Work that matches directly. Exact tracker identifiers
    and Work IDs come first, ahead of recent visits and commands, before
    Desktop limits the list to 80 results. Type `LOO-12` and press **Return**
    to open `LOO-12` even when `LOO-120` also matches.
  - **⌘K** skips set-aside repositories and Work, even when
    **All repositories** shows **All records**. Recent visits stay in **⌘K**
    and **⌃Tab**. You can still find `My Work` and ended Work under current
    repositories.
  - Choose **N matches in set-aside records** to open **All repositories → All
    records** with your search and no status or branch filters. This row
    appears before files when fewer than 80 catalog results match. The count
    includes open matches and open descendants of matching titles or short
    names. It excludes ended Work and ancestors shown only for context.
- **Recent visits.** Hold **Control** and press **Tab** to cycle through this
  window's recent visits, restoring each visit's scope and destination inside
  the same window. Add **Shift** to go backward. Release **Control** to open
  the selection or press **Esc** to cancel.
- **Next waiting.** Click `● N` in the header to choose a live waiting item, or
  press **⌘⇧U** to cycle through the same list across all Machines. The
  **Waiting** filter shows Work in the window’s scope with items in that list.
  Blocked landings and failed queued completions open **Companion**.
  Choosing a checkpoint routes to its Work (focusing a
  containing window or widening the current one), switches the Session pane
  from **TUI** to **Chat** if needed, mounts a Session pane even when the Work
  has zero Sessions yet, and focuses the answering Checkpoint card. Failed Runs
  and CI incidents stay out of `● N` and **⌘⇧U** (they appear under **Stopped**
  and still post notifications when newly failing). Terminal prompts stay inside
  their Session's Chat pane as **Waiting in terminal** and never pull **⌘⇧U**
  into **TUI**.
- **Visit history.** Press **⌘[** and **⌘]** (or swipe horizontally with two
  fingers) to step Back and Forward inside the window, restoring the visit's
  scope, pane, and scroll position.
  Web views keep their gestures, as do native panes with room to scroll in that
  direction.
- **Triage and scoped Undo.** Toggle sidebar rows with **⌘-click** or press
  `Space` on the focused row, and use **⇧-click** to select a range. The bottom
  bar offers four actions and **Clear**.

  - **Unattend** runs on every Machine currently holding attendance, letting
    idle, unviewed Task conversations shut down cleanly while leaving branches
    and PRs intact.
  - **Pause** uses the same Machine as **Attend**. If **Attend** points to
    Mini, **Pause** stays disabled unless Mini is online and reports a current
    Run that hasn’t ended. If the Task moves and Mini refuses the request,
    Desktop posts a Notice.
  - **Complete** needs only this Mac online, even for Work claimed by a
    teammate or merged on a rental you’ve released.
  - **Abandon…** runs on the [Machine holding your claim](work.md#end-work)
    or on this Mac if none does. While that Machine is offline, Desktop
    disables the action and names the Machine in the tooltip (`Mini is offline.`).

  To abandon one open Work inside a repository, right-click its sidebar or
  table row and choose **Abandon Work…**. This targets only that row, even
  when others are marked. On the Work page, press **⌘K** and type `abandon`.
  The command shows the Work’s name. If **Abandon Work…** is disabled in the
  row menu, **⌘K** omits it. Hover to see which Machine is offline or whether
  another triage action is in progress.
  Abandon always [asks for confirmation](#changes-show-at-once).
  Press `Esc` to keep your selection and write nothing.

  Press **⌘Z** outside a text field, terminal, or web view to undo the last
  **Unattend** or childless **Complete** from the sidebar or Review.
  Undoing **Unattend** keeps the current page open and restores attendance
  on each Machine that confirmed. If a Machine refuses, press **⌘Z** again to retry
  only the Machines still missing attendance. Undoing **Complete**
  reopens the Task’s planning state. Loopflow manages its checkout and
  execution separately.
  For parents completed with a child choice, use **Reopen** in the Notice.
  **Abandon** has no Undo or **Reopen** Notice.
- **Drop onto any sidebar row.** Drop text, a URL, a file, or an image onto a
  Work row to append it to that Work’s focused Chat composer. If Chat isn’t
  open, Desktop uses the primary conversation reported by the Machine.
  The conversation draft saves immediately on this Mac, survives quit and
  relaunch, and syncs to other devices when the conversation opens. Without
  a reported conversation, even while a headless step runs in the background,
  the Work composer holds the drop in memory. Quitting Desktop clears it.
  Choose **Open** in the confirmation to jump to the
  draft, switching from **TUI** to **Chat** if needed. File and image
  references point to this Mac. Text and web links work on any Machine.
- **Companion pane.** Drag the divider beside your conversation to adjust
  the split. Each window remembers its own split across Work. Below 840 pt of canvas width,
  use the pane header to switch between **Conversation**, **Companion** and
  an open **Shell**. Resizing and zooming keep terminals mounted.

  Repositories show **Overview** (**⌥⌘1**) and **Review** (**⌥⌘5**).
  Unbound Workspaces and Sessions show **Brief** (**⌥⌘1**), **Changes**
  (**⌥⌘2**), and **Files** (**⌥⌘3**). Tasks and Areas have all five modes.
  Hidden modes keep their shortcut numbers, but their commands are disabled.
  If your saved mode becomes available again, Companion restores it.
  - **Brief / Overview (⌥⌘1)** shows the brief, children (as a single-line list defaulting
    to **All children**, with a **Reporting here │ All children** switch on
    attended Work, and each child’s Run word and queued completion word when
    present), **Workflow** Run status (including any queued completion
    sentence), Workspaces, Sessions, verification receipts and
    **Settings & Routing**. A retiring Workspace shows its cleanup status
    sentence beneath PR and landing lines (in warning ink when action is
    needed) and hides Sync, Publish, and Move actions. Use the header bell to **Attend** or unattend Work,
    or manage [memory](work.md#memory). In a Session’s **Brief**, click the
    branch to open its Workspace. A local unbound Session offers **Bind to
    Work…**.

    Expand **Settings & Routing** to see each Skill’s route and spend. Use
    **Scope · …** to inspect another Work or **My Work**. **Agent** shows the
    first choice, **Then** lists fallbacks in order, and **Set by** names
    the deciding layer. If you pin the harness with `agent: claude`, **Then**
    lists `claude:opus, claude:sonnet, claude:haiku` by default. Pinning an
    exact model with `agent: claude:opus` leaves **Then** blank.

    Click **Edit…** to see the full launch order and each layer’s value.
    The sheet identifies pins and their source when known (for example,
    `Pinned by .lf/config.yaml.`). **Save Preference** sets `default_agent`
    and replaces a pin at this scope. Pins from other layers still take
    precedence. **Inherit** clears both settings here. To pin a harness or
    exact model, press `p` in [`lf config`](config.md) or edit YAML.
  - **Changes (⌥⌘2)** compares any live Workspace—bound or unbound—to its base.
    It shows edits to tracked files and new files Git does not ignore, even
    under `.lf/`. **Open in Changes** pins a Chat turn’s snapshots so you can
    review the turn even after checkout removal or with several live Workspaces.
    **Whole file** opens the before snapshot for a removed line or deleted file
    and the after snapshot otherwise. Choose **Workspace changes** to return to
    the live comparison.
    Unknown line counts stay blank. Use `j`/`k` for files and `n`/`p` for hunks.
    Line notes go to the Workspace’s Work. If the Workspace is unbound or
    removed, they go to the Work you opened or the Session’s Work. With
    neither, the diff is read-only. To pin a note, click a line, Shift-click
    the end of the range, write a note, and choose **Pin note**.
    Every Desktop window on this Work shares the line selection, note draft,
    pinned notes, and tints. Pin a note in one window and it appears above
    the Chat composer in the others. Sending from any window clears the queue.
    Lines stay tinted after a terminal paste or a confirmed **Chat** or **Steer**
    message. Failed or unconfirmed messages leave no tint. **Dismiss** on a
    Chat receipt or **Take it back** on a Steer clears that message’s tint
    everywhere. Closing a window keeps the notes and tints until Desktop quits.

    After **Refresh changes**, pinned and sent tints follow lines that moved
    and clear if the lines were rewritten or their new location is ambiguous.
    Changed words stay highlighted, and long lines scroll horizontally and copy
    in full. The grey cursor marks your place across **Whole file** and **Back
    to diff**. When several Workspaces are live, **Workspace changes**
    and **Files** share the header picker. Pinned turns hide it.
  - **Files (⌥⌘3)** works in any live Workspace, including one opened from
    an unbound Session. Expand folders to browse, press **⌘P** or **⌘K** to
    find a file, or follow a file reference in Chat. **⌘-click** a checkout
    path in a Session TUI or Shell pane to jump to the cited line. The reader
    flags binary, missing and truncated files.

    Files and Shell use the Session’s own live Workspace. A bound Session
    without one falls back to its Work’s live checkouts. Binding or unbinding
    a Workspace keeps the file open and live updates running.

    If the watch fails or takes over two seconds to start, **Files** shows
    **Live updates unavailable** and keeps the tree browsable. Updates resume
    automatically when the watch recovers or a missing checkout returns.
  - **Workflow (⌥⌘4)** lists executed steps in order with status, exit
    codes, errors and links to conversations and checkpoints. Choose an
    earlier workflow to inspect its steps.
  - **Review (⌥⌘5)** shows [pages and landed Work](work.md#review-pages-and-landed-work)
    for the selected Work or repository and its descendants across
    reporting Machines. Press **⇧⌘↩** to zoom. At 720 pt or wider the list
    stays beside the detail. In a narrower pane, use **‹ All N** to go back.
    - **Review pages** lists compiled HTML from live Workspaces’ `.lf/scratch`
      newest first, including [pages from unbound Workspaces](work.md#review-pages-and-landed-work)
      hosting a Session listed in the subtree. Titled pages show the H1 above
      the filename. Untitled pages show the filename.
      Comments, choices and confirmed actions go to the page’s Work. Each row
      counts queued notes, marks and answers (`2 notes`). On a descendant page,
      click **Open** in the footer to switch to the owning Work in the same
      window. **Send** in **Chat**, **Steer**, or **Insert** in **TUI** clears
      the count and footer. Once a landed Task’s bound checkout is pruned, its
      retained pages move to its entry under **Open merged** or **Landed**.
    - **Open merged** counts and lists open Work with merged PRs, newest
      first. The section disappears when empty. Click the **Complete**
      checkmark to move a row into **Landed** in all Desktop windows.
      Selection and detail stay put. Use **Show earlier** for older merges.
      Desktop [asks how to handle open children](#changes-show-at-once).
      Reopening the Work returns the row to **Open merged** in all windows
      without a reload. The checkmark needs only this Mac online and stays
      disabled during triage.
      With **Done** off in every window, Work completed outside Desktop
      can stay here with a disabled checkmark until Review reloads.
    - **Landed** lists the remaining merged PRs, newest merge first
      (falling back to completion time for completed Work without a synced merge
      time, then undated Work). **Show earlier** loads more. Select a row in
      **Open merged** or **Landed** to read its summary, retained review pages,
      and verification receipts. Retained pages open read-only from their
      source Machine with embedded screenshots and recorded answers.
      Choose **Back to landed Work** to return. When no local PR summary exists
      (for example, on a PR merged from a rental or an offline Machine),
      Review fetches the PR body and merge commit from GitHub on demand and
      supplies that merge commit to **Revert…**. If GitHub has no body, Review
      falls back to the Work’s brief; if GitHub is unavailable, Review falls
      back to the brief and shows an inline notice with the reason and
      **Retry**. When receipts are missing on the supplying Machine, Review
      checks the local Machine.
    - **File follow-up** files your note under the same parent or, if absent,
      the repository. **Revert…** asks for confirmation and an optional
      reason, then starts a Run to open a revert PR for review. Links to
      both kinds of Work sync across Machines through the hub. A merged revert
      shows **Reverted by #N**.
    - **Review unavailable on Mini** means Mini didn’t answer. Its pages
      stay in the list, and you can choose **Retry** above it. The notice
      turns red only if a live Machine fails to answer. In a narrow pane,
      opening a page hides the list notice so you see only
      [the page’s own notice](#keep-reading-through-a-reconnect). If a live
      Machine fails to load a page, Review shows its error verbatim.
- **Workspace Shell (⌘J).** The first open starts a shell in the active
  Workspace, even when unbound. If several checkouts are available, choose
  one when prompted or switch using the Machine and branch in the Shell header.
  **⌘J** brings Shell forward in a narrow or zoomed window. When Shell is
  visible, **⌘J** hides it and keeps it running. Closing the last tab removes
  the dock. Desktop remembers tabs per Workspace. If you complete or abandon
  the Task, an attached viewer keeps the shell and checkout open.
  **New shell** replaces an ended tab in place. To reconnect to a running
  shell after losing its viewer, choose **Reattach**.
- **Session panes.** At rest, a Work shows one primary Session pane in
  [**Chat**](#chat-and-tui-in-a-session-pane) beside **Companion** (never
  auto-stacking multiple chats). Only the focused pane lifts onto the lit stage
  sheet. When a Work has more than one Session, click the conversation title
  to switch or choose **Open beside** to split a second Session horizontally.
  The pane header holds the **Chat │ TUI** switch and `…` for **Activity**,
  **Live tail**, viewer details, and opening a terminal in Ghostty, Herdr, or
  Rex. When another viewer joins, `Sized by … · N views` shows who sets the
  terminal size. Focus Desktop’s terminal to set it here again.
  Use **Zoom** (**⇧⌘↩**) to expand one pane across the
  canvas. Switching Work or returning to **Chat** detaches the Session viewer.
  Quitting Desktop leaves Sessions on their Machines so they enter
  [idle shutdown](sessions.md#idle-shutdown-and-resident-cap) once unviewed and
  idle.
- **Answer and Steer.** One Checkpoint card owns answering across Chat,
  zero-Session Work, and Mobile: when a Work has a live checkpoint addressed to
  you, the interactive Checkpoint card docks directly above the Session pane's
  composer (mounting a Session pane even when the Work has no Sessions yet).
  Press `1`–`9` (or click an option) to answer in served order with the exact
  displayed generation; no option is pre-selected as a guessed default.
  **Waiting** popovers, **Brief**, **Workflow**, and active **TUI** panes show a
  compact one-row pointer that jumps straight to that answering card (switching
  **TUI** → **Chat** when clicked). Choose **Steer instead** to focus the
  composer below. The composer is dedicated to steering (and for an Area with
  children and zero Sessions, docks cleanly in the **Brief** pane footer for
  subtree Steer): it previews Sessions in reach, names any unconfirmed Machines,
  sends **Steer** or **Queue**, and tracks delivery with **Take it back**
  (`steer.retract`) while retraction is available. **Outcome unconfirmed**
  keeps the submitted text visible and leaves a newer draft in place.
  Check the Task or Session before sending a new steer. If another reply
  settles the checkpoint first, the card shows the winning receipt and keeps
  your composer draft intact.

  The Steer field counts queued Review and Changes notes above the input.
  With notes alone, you can **Steer** or **Queue** whenever a live Session is
  reachable. Otherwise the count stays visible and send stays disabled.

  Sending appends the notes to your draft in Chat format. If the combined
  text exceeds 32 KiB or the queue includes marked screenshots, both draft
  and queue stay unchanged. A definite refusal leaves the combined text in
  the draft. **Take it back** clears the tint without restoring the notes.
- **Notifications.** Enable notifications in **Settings → General** and allow
  them when macOS asks. The first live report after launch or reconnection
  establishes a baseline for that Machine. After that, each Work outside the
  key window's focused Work posts a notification for each new **Waiting** item
  and for a newly failed Run or CI incident. Normal stops (held or interrupted)
  stay silent. Click the notification to open the Work in Desktop.

| Key | Does |
|---|---|
| **⌘N** | Open a new independent Work window at the focused window's scope |
| **⌘K** | Open the Command Palette (Work, Conversations, Companion modes, Files, and Commands) |
| **⌘P** | Quick-open a file in **Companion → Files** (disabled on repositories) |
| **⌘J** | Toggle the full-width workspace **Shell** dock |
| **⌥⌘1–5** | Switch **Companion** mode (**Brief**/**Overview**, **Changes**, **Files**, **Workflow**, **Review**) |
| `M` | Open **All repositories** at the root or **All Work** in the current scope, outside editors, terminals and web views |
| **⌘↓** | Scope into the focused repository or parent Work in the sidebar |
| **⌘↑** | Go to the parent scope, outside editors, terminals and web views |
| **⌘\\** | Toggle the sidebar |
| **⌃Tab** / **⌃⇧Tab** | Open the hold-release recent switcher for this window's visits (restoring scope and Place) |
| **⌘⇧U** | Jump to the next live Waiting item |
| **⌘[** / **⌘]** | Step Back / Forward inside this window across scopes, Repos, Machines, panes, and scroll positions |
| **⌘1–9** | Open the 1st–9th Work in the current scope's sidebar order, even with the sidebar hidden |
| **⌘W** | Close the window. Attendance stays the same. Closing the last Work window keeps its scope and place so clicking the Dock icon reopens it or restores a minimized window. |
| **⌘Z** | Undo the last **Unattend** or **Complete** from sidebar triage or Review (when not typing in a text field, terminal, or web view) |
| **⇧⌘↩** | Toggle pane zoom |
| **⌘⇧G** | Switch the focused interactive Session pane between **Chat** and **TUI** |
| `1`–`9` | Choose a Flow Checkpoint option in the focused Checkpoint card in served order |
| `Enter` / **⌘Enter** | Send a Steer immediately (`Enter`) or after the current turn (**⌘Enter**) |
| **⌘,** | Open [Settings](#settings) |

### Chat and TUI in a Session pane

In the primary Desktop window, every Session opens in **Chat** by default
without attaching a terminal—including prepared or cached-while-waking
Sessions. Click **TUI** in the pane strip (or press **⌘⇧G**) on a live
interactive Session to attach its terminal lazily, and click **Chat** to
return. Selecting a Work with a dormant conversation shows its brief, PR,
Run status, and any saved transcript. Sending a message from **Chat** starts
or wakes its provider. Choosing **TUI** connects the terminal, unmounts the
composer and moves the harness and model switcher into the Session header.
For a live checkpoint, a one-row pointer jumps to **Chat** and focuses the
answering card. For queued Review or Changes notes, one quiet line under the
terminal offers **Insert** to paste them into the prompt without switching
modes. Returning to **Chat** saves **Chat** as
the pane's mode, restores your draft, syncs your reading place, and detaches
Desktop's terminal viewer (cancelling any attach still in progress), with
keyboard input going to Chat.

Leaving a Work or closing its Session pane in the primary window detaches its
viewers. Returning to a repository Work in **TUI** mode reattaches automatically.
Chat can still read the saved transcript after the provider goes idle.
[Idle shutdown and resident cap](sessions.md#idle-shutdown-and-resident-cap).

For a Session running in an unshared terminal such as `lf -i`, **TUI** offers
[**Take over…**](sessions.md#resume-or-open-another-view) on both local and
remote Machines. Confirming stops the other client and loses its unsent
text. Choose **Cancel** to leave it running.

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
  **Load more** continues the text from where its button sat.
- **Chat** keeps the same line at the same height, even inside an open
  checkout diff, when you hide a pane, switch Sessions, use **Open beside**,
  or switch Work via the sidebar, **⌘K**, or rapid **⌘[** / **⌘]** presses.
  If the row or snapshot disappears, Chat returns to the last message you saw.
- After **⌘W**, reopen the window from the Dock or open the Work again.
  If you had scrolled up, Chat puts the same message at the bottom of the
  pane. Choose **Latest** to resume auto-follow. If you were following the
  latest reply, Chat keeps following it.
- Press **⌘⇧G** and **TUI** looks for the nearby passage in recent scrollback.
  Press **⌘⇧G** again without scrolling to return to the same spot in Chat.
  Scroll elsewhere in TUI to open the matching turn in Chat, or scroll to
  the bottom to follow the latest reply. Switching back to a scrolled-up TUI
  or focusing it keeps your place.
- **Windows on the same Session share a reading place.** The last Chat you
  scroll sets it. If Chat is open in another window, opening Chat or returning
  from **TUI** takes you to that reply and leaves the other window in place.
  This holds even if you scrolled in TUI. If Chat was following the latest
  reply, both windows follow it. **Latest** (`G`) and a Mac–iPhone handoff
  still move every window showing that Session.
- After a quit or crash, Desktop restores each Session’s saved message,
  unsent draft, local attachments, and unconfirmed or failed steers.
  Exact line offsets survive only while the window stays open.
  A newer Mac–iPhone handoff takes precedence. If the saved message is outside
  the loaded history, Chat opens detached with **Latest**. Primary windows and
  headless Sessions open in **Chat**. Repository windows restore the saved
  Chat or TUI mode for interactive Sessions.
- Expanded rows, open diffs, and stashed drafts survive pane zoom, hide, and
  Work switches until you quit Desktop. Zoom can reflow text. If every window
  showing a Chat is minimized or covered, Chat stays connected and draws the
  newest transcript when you return.
- Switch transcript **Activity** between **Grouped**, **Full**, and **Essential**
  in the pane’s **…** menu, **Settings → General**, the **View → Activity**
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
- Toggle **Live tail** in the pane’s **…** menu (or the pane strip in
  repository windows) or choose **Toggle live tail** in the Chat command list
  (`?`). It defaults to on in every activity mode and remembers
  your choice per device. Turning it off stops the watch immediately.
  The preview clears when the turn, terminal, or connection ends. After a
  terminal resize it waits for the next transcript update. OpenCode's
  side-by-side layout suppresses the preview because the sidebar shares rows
  with the conversation. Headless Sessions show only the transcript.
- Human prompts sit on a quiet tinted surface, and wide
  panes align the header title, transcript, prompts, code blocks, and composer
  on the same 720 pt reading column. Hover or focus a code block to reveal
  **Copy code**. Hover a turn to reveal **Copy**, **Cite** when it has a reply,
  and its recorded start time (`HH:MM`, `Yesterday`, or date) at the
  top-trailing corner without shifting text; scrolling hides it until you move
  the pointer.
- Click a checkout path in Chat to open **Companion → Files** at the cited
  line. Markdown links, printed paths, tool chips, and PR references follow
  the same [link rules as terminal panes](#links-in-chat-and-terminal-panes).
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

──────────────────────────────────────────────────────────────
Checkpoint · ship-review                         Steer instead
[ 1 Continue ]
```

- **Inline Flow Checkpoints.** When the Work has a waiting Checkpoint addressed
  to you, the interactive Checkpoint card docks directly above the Session
  pane's composer with a clean top hairline (mounting a Session pane even when
  the Work has zero Sessions yet; in **TUI**, a compact one-row pointer switches
  to **Chat** and focuses the card). When the selected Session has ended and is
  read-only, the Work still answers through its dock below the transcript.
  Press `1`–`9` (or click/tap an option) to answer the Machine's served options
  in neutral order (never guessing a default) with the exact displayed
  generation—today `1` is **Continue**, and further options bind automatically
  when served. Choose **Steer instead** to focus the composer below without
  losing your draft. While offline or waking the Machine on Desktop, the option
  reads **Hold answer** (`Held for generation N until Machine answers` with
  **Cancel**) and submits once on the first live reading. If another device or
  Session already settled `(run_step_id, generation)`, the card disables its
  options (never hiding them) and reports the winning receipt
  (`Answered <value> · by <who>`, without promising Undo after the Run
  advances). On iPhone, checkpoint replies require a live reading from the
  reporting Machine. See [Loopflow Mobile](#loopflow-mobile) to check a reply
  after a disconnect.
- **Inline `lf page` cards.** When a turn runs `lf page build` or
  `lf page show` (formerly `lf page open`), pick an option in Chat or use
  **Open full page** to answer in **Companion → Review**. Both queue the
  note on the same Work.

  On Desktop, the Workspace’s Work owns the page. In an unbound Workspace,
  the Session’s Work owns it. For a repository conversation, that’s the
  selected Repository Work. If neither has an owner, Chat shows no card.
  Find the page again in **Companion → Review** while the Session stays
  listed and the Workspace stays live.

  If the Session belongs to the page’s Work, your next Chat message sends
  the note. Otherwise, once a note is queued, the card names the destination,
  even for an unbound Session. Click **Open** to switch to that Work. Your
  next message there sends the note.

  ```text
  1 note goes with your next message in Auth rollout   Open
  ```
- **Per-turn checkout diff cards.** When a turn’s snapshots differ, Chat inserts a
  collapsed card labelled **Checkout changes observed between snapshots · N
  files · +A −D** (intervals without a matching turn appear in time order;
  empty intervals show no card; changes are never attributed to a specific agent
  because the checkout is shared). Expand the card to see changed words
  highlighted in each hunk. Chat shortens lines over 1,000 UTF-16 units
  with ` …` and skips word highlights on those lines. Pinned notes still
  quote the full lines. On Mac, **Open in Changes** pins **Companion → Changes**
  to the turn’s snapshots.
  In a Session bound to Work, select a line, then Shift-click a second line
  on Mac or touch and hold it on iPhone and choose **Extend range**.
  Write a note and choose **Pin note**. It joins the pending notes from
  **Diff** and review pages. Every Chat for this Work
  shows **Sent HH:MM** under the lines once the Machine saves a **Chat** or
  **Steer** message, or **Inserted HH:MM** when a terminal accepts a paste.
  If a snapshot was skipped (non-Git directory, missing checkout,
  or untracked budget exceeded), the card reads **Snapshot skipped: \<reason\>**.
  Cards expand and open in Changes even after checkout removal or when several
  Workspaces are live. Each Machine keeps up to 64 captures per Session for up
  to 14 days.
  If a pair expires while the card is visible, the card shows the error
  inline with **Retry patch**.
- **Insert queued notes in TUI.** Mark a screenshot in **Companion → Review**
  and pin a line in **Changes**. The terminal footer counts both notes across
  the Work.

  ```text
  2 notes ready for your next message                                  Insert
  ```

  **Insert** saves marked images under `.lf/scratch/attachments/` in the
  Session checkout. It pastes the paths followed by the notes on one line,
  removes control characters and leaves a space for you to keep typing.
  The terminal takes focus. **Press Return to send.** To answer a waiting
  Run checkpoint in **Chat**, click its question below the notes.

  Once the terminal accepts the paste, the queue clears across every pane
  and window open on this Work. The footer disappears and pinned lines stay
  tinted. **Inserted** confirms only the paste. If saving or
  pasting fails, the pane shows the reason and keeps the notes and marks.
  Switching to **Chat** or leaving the pane during a save cancels insertion.
  If the terminal asks a question, answer it to enable **Insert**.
- **Fork a turn.** An expanded card with a captured end snapshot offers
  **Fork**. It files a child Work of the Session's Work, starts its checkout at
  the HEAD the turn was captured on, and restores the captured tree there as
  uncommitted changes, with no new commit in the child's history. The child's
  brief names the source Work, Session, capture time, snapshot, and starting
  HEAD. The card then reads **Forked into \<id\>**; select it to open the
  child. **Fork** leaves the source Session and checkout untouched and works
  after checkout removal while the Machine retains the snapshot. If the child
  checkout has changes, the restore fails and the card shows why. In the
  primary Desktop window, **Fork** appears only for local, bound Sessions.
  It uses the Session’s Work and Machine even from another Work’s Workspace.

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
- **Complete a reference.** `@` searches the Session’s local or remote
  Workspace with the same ranking as **⌘P**, even when the Session or
  Workspace is unbound. `#` searches Work and pull requests in
  repository windows. In the primary Desktop window, it searches tracked
  Work (skipping set-aside repositories and Work, matching
  **⌘K**) and the Session checkout’s pull request. `$` searches Skills in a local
  checkout. You can type any reference by hand. Use `↑` and `↓` to choose,
  `Tab` or `Enter` to accept, and `Esc`
  to dismiss.
- **Attach command output.** Start the draft with `!`, for example `!git status`.
  `Enter` runs the command in the Session’s local checkout without spending an
  agent turn. **Cancel** stops it. The shell reads from `/dev/null` and times out
  after 15 seconds. Its removable chip includes the exit code and up to 64 KiB
  of combined output, with truncation marked. For a remote checkout, the
  composer names the owning Machine. Use **⌘J** to open a Workspace shell.
- **Quote a reply.** Select a passage and click **Cite in composer**, or choose
  **Cite** from the turn’s context menu for the whole reply. Click the quote
  chip to jump to its source while that turn is loaded.
- **Park or recall a draft.** **⌘S** stashes text and attachments together in
  memory for the current Desktop session.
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
  Marked screenshots from **Companion → Review** also appear in this attachment
  row as chips and save when you send.
  Attachments precede your message as file paths for images, fenced text for
  pastes and shell output, and blockquotes for citations.
- **Keep drafts across relaunch.** Desktop saves text and attachments on your
  Mac after a short pause, when you leave the composer, and when you quit.
  Reopening the Session restores them before the Machine reconnects. If the
  file is unreadable, Desktop leaves it untouched. Keep typing and choose
  **Retry** above the transcript to merge your edits with the recovered draft
  and enable sending. A later save failure also shows a warning.
- **Check delivery.** Chat saves each steer locally before sending. If that
  fails, the draft returns to the composer. **Sending** or **Queueing** stays
  visible until the Machine’s receipt arrives (for example,
  `Saved <steer ID> · "LOO-12" already received it`). Supported Macs give
  subtle Force Touch feedback unless Reduce Motion is on. The eight newest
  saved steers update live and keep their last receipt during an outage.
- **Recover a send.** **Steer failed** shows the reason and restores the draft
  and chips if the composer is empty. Otherwise the failed row stays beside
  your newer draft across relaunches. **Delivery unconfirmed** also survives
  relaunch. Choose **Resend** to retry with the original request ID, text and
  delivery mode. Your next draft stays in place.
  [Retrying through the same server](server.md#retry-a-steer-after-a-lost-reply)
  recovers a saved steer even after the Task moves. Sending the same text as
  a new message creates a second steer.

#### Switch harness or model

Interactive Sessions use one unified **Harness & Model** switcher in Desktop
Chat (in the composer’s bottom row beside the send controls), Desktop **TUI**
(in the Session pane header/menu so TUI keeps zero bottom chrome bar), and
iPhone Chat (opening a native sheet from the composer row). Desktop Chat shows
the Session’s recorded name immediately, even before model discovery. The
picker header uses the same name, such as **Codex · gpt-6.2-sol**. Chat panes
narrower than 640 pt and iPhone show just the model ID on the button. When
there’s no explicit model, both the header and button show the harness name.
The TUI button uses an icon. Headless Sessions hide the switcher.

```text
Switched to Pi · anthropic/claude-sonnet-4-6, same process
[ + ]                    Pi · anthropic/claude-sonnet-4-6 ▾  [ Send ↩ ]
```

Opening the switcher lists harnesses in fixed order (**Claude**, **Codex**,
**Antigravity**, **OpenCode**, **Pi**) with each harness’s models discovered on
the Session’s owning Machine (cached per Machine so opening stays immediate).
Picker rows, confirmations, and receipts use the same model ID. To select a
model from the CLI, include the harness, as in `-a codex:gpt-6.2-sol`.
Desktop Chat, Desktop TUI, iPhone Chat, and the CLI show the same receipt.
Picking the active agent stays silent on Desktop and iPhone.

When a catalog exceeds 16 models, a filter appears above the list. Navigate
with `↑`, `↓`, `Return`, and `Escape`. Uninstalled harnesses appear muted as
**Not installed**, and a discovery failure shows its reason inline with
**Retry**.

The caption on each harness tells you what happens when you pick a model.

- **live · same process** applies the model immediately and shows a receipt.
- **model change restarts** and **restarts process** open a confirmation.
  Press `Return` to restart or `Escape` to keep the current agent. If a turn
  is running, **Switch after turn** waits for it to finish.
- **Applies at next start** appears in the header for a stopped Session. A pick
  takes effect on the next open or wake.

Your composer draft survives each switch. If a switch fails, the current model
stays selected and the error appears above the composer or in the Session pane.
The switcher is disabled while offline. For thread continuity and per-harness
support, see [Switch agents mid-conversation](sessions.md#restart-on-a-fresh-thread-or-switch-agents-mid-conversation).

#### Find and navigate by keyboard

Select a symbol or error in **Files**, **Terminal**, or **Chat** and press
**⌘E** (**Use Selection for Find**)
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
| `?` | Open the Chat command list (`Enter` runs the selected action; **⌘K** opens the Command Palette) |
| `Esc` | Close the nearest layer (Command Palette → command list → completion picker → Find → cite pill → composer focus → turn focus) and return focus to the previous target—composer, transcript, or terminal, with `PageUp`/`PageDown` and `j`/`k` working immediately |

Chat shortcuts (**⌘F**, **⌘S**, **⌘⇧D**, and single-key reading keys) apply only
when a Chat-mode Session pane has focus, so **Files** keeps its own **⌘F** and
**⌘S**. Sheets, popovers, and **⌘K** capture keyboard input while open so keys
never reach a background composer or terminal, and closing a sheet restores the
previous focus. Chat actions other than the bare `h` shortcut also appear in
**Settings → Shortcuts**.

#### Headless Sessions

Flow steps and standalone batches open directly in **Chat**. Find every
headless Session in the Task detail page’s **Headless Sessions** section.
The Task actions menu (**⌘/**) and Session pane switcher show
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
| Stream disconnects or Machine unreachable | **As of** marks the last good rows. The live tail clears and steering pauses. You can keep editing your draft. Desktop reconnects automatically or you can click **Retry**. A recorded **Ended** state stays visible |
| Returned after disconnect or Mac sleep | One quiet catch-up hairline summarizing new turns, commands, edits, and failures (silent if nothing landed) |
| Opening a Session on another Machine (before first live reading) | The cached transcript appears under **Waking Machine…**. With no cache, the notice appears in the empty canvas. **Hold** queues one message to send on the first live reading. **Cancel** returns the text and attachments to the composer. After 30 seconds, **Machine is still waking** offers **Try again** and keeps the message held. If the read fails, the message returns to the composer and the stale notice offers **Retry**. Quitting Desktop before the Machine answers restores the held text and attachments to the composer as a draft. Pasting or dropping an image during the wait asks you to wait for the Machine to wake |
| Task runs on another Machine | Live transcript, cached instant open, live tail, paging, `@file` completion, image paste and drop (up to 20 MiB), steers, drafts, and reading handoffs follow the Task to its Machine. Use **⌘J** for a remote Workspace shell. **TUI** stays one toggle away for interactive Sessions |

### Links in Chat and terminal panes

Click a link in **Chat**, **Brief**, or **Companion → Review** (live Review
pages, retained Review pages, and landed PR summaries). In a Session **TUI** or
**Shell** pane, hold **⌘** to see the link cursor and **⌘-click** to open the
link. This works even when a full-screen TUI captures the mouse, the pane strip
is hidden, or a disconnected terminal shows its last screen. Errors appear in
Desktop’s bottom Notice bar.

| Link | What happens |
|---|---|
| `https://…`, `http://…`, or `mailto:…` | Opens the default browser or mail app, or posts `No app could open the link.` if none handles it |
| `#42` in Chat | Opens PR #42 in the same `github.com` repository as the Work’s PR. Without a valid GitHub PR link, Desktop posts `No pull request link is available for #42.` |
| A `loopflow://` address in prose or from `lf open --work LOO-12 --link` | Opens the Work, Session, or `?path=<file>&line=<n>` location |
| An in-page `#section` anchor in a Review page | Scrolls to that anchor in place |
| A relative page link in live Review, such as `tech-topics.html#topic:7` | Opens the linked panel or anchor in the current **Companion → Review**. Like selecting a page in the list, this adds no Back stop. |
| A compiled Review page (`.lf/scratch/*.html`) in Chat, TUI, or Shell | Opens **Companion → Review** for the Workspace’s Work, falling back to the Session’s or pane’s Work. Switches to that Work only if it’s outside the current Review. Without a Work, posts `Review pages need a Work.` |
| A relative path, absolute path, or `file://…` URL inside the active Workspace (including `.page.html` sources) | Opens **Companion → Files** at the cited line on local or remote Machines. Live Review pages open files in the owning Work, even from a repository or parent Work. |
| A file or sibling page link in a retained Review page or landed PR summary | Posts `This Work landed. View files in the PR.` |
| A folder inside a local Workspace, or a local file or folder outside it | Reveals it in Finder. Desktop blocks apps, packages, aliases, scripts, and executables. |
| A file outside the active Workspace on another Machine | A notice names the Machine that has it |
| Another app scheme, such as `slack://channel` or `data:…` | Posts `App link blocked · <url>` without starting the app or loading it in the web view |

**Brief** resolves relative paths from the checkout root. **Review** pages use
the page’s directory.

After `cd swift && swift test`, click `./Package.swift:4` in **Chat** or
⌘-click it in **TUI** to open `swift/Package.swift` at line 4. From the same
directory, `../AGENTS.md:12` opens `AGENTS.md` at line 12.

On local and remote Machines, Session links try up to eight distinct
[tool working directories](telemetry.md#live-bounded-transcripts) from the
loaded transcript, newest first. Chat uses only tools before the clicked
message or file chip. Raw tool output in Chat stays plain text.

If a directory is outside the checkout or the file is missing, Loopflow tries
the next directory, then the terminal’s OSC 7 directory in TUI, then the
checkout root. A tool recorded at the root takes its place in that order.
For example, after a command recorded back at the root, `README.md` opens
the root copy even if `swift/README.md` also exists. A command with no
recorded directory leaves the order unchanged.

**Shell** panes (**⌘J**) try the OSC 7 directory, then the checkout root.
External terminals opened with `lf open` keep their own OSC 7 directory.

Only relative paths in a **Session** or **Shell** pane with a recorded
directory can use `..`. From any starting point, the path must never step above
the checkout root or end at the root itself. From `swift/`, both
`../../outside.txt` and `..` fail.

Include a slash in plain terminal output (`./AGENTS.md:12`). OSC 8 and Markdown
links also accept `AGENTS.md:12`. In Markdown, wrap paths with spaces in angle
brackets, as in `[notes](<doc set/my file.md>)`. Loopflow uses the starting
line and ignores the column, so `src/lib.rs:12:3` and `src/lib.rs#L12-L20`
both open at line 12.

Desktop refuses malformed links, `~/…`, mixed `:line` and `#L` suffixes,
`file://other-host/…` links in a local Session, web URLs with
embedded credentials (`https://user@example.com`), and links containing
control or bidirectional formatting characters. The **Brief** Workspace PR line
and a landed Work’s header show the PR as plain text if its web URL is invalid.

New held terminals drop the launching shell's
[terminal-host variables](dev/environment.md#terminal-host-context) and set
`TERM_PROGRAM=ghostty` so programs detect hyperlink support without claiming
the pane that started them. Each attaching viewer records its own host
placement so `lf open --focus` can find the view and agents can open sibling
tabs in the viewing multiplexer. `lf page show` opens pages in the browser.

### Copy in terminal panes

In a Session TUI or Shell pane, **⌘C** copies the terminal's selection
(text or a Shell command block) to this Mac, even while the terminal is
paused, reconnecting, or ended. **Shift-drag** selects text in the terminal
even when a program captures the mouse.

While a terminal is paused or ended, `⇧PageUp` and `⇧PageDown` scroll by a
page or extend an active selection. **⌘Home**, **⌘End**, **⌘A** Select All,
**⌘F** Find, **⌘E** Use Selection for Find, and **⌘-click** links keep working.
Desktop discards typing, paste, and IME input so nothing replays on reconnect.

When input is live and nothing is selected, Desktop forwards **⌘C** to programs that
capture the mouse and use the Kitty keyboard protocol. In Codex, drag across
a reply and press **⌘C**. Codex confirms with `Copied N chars to host`.
Desktop ignores personal Ghostty `super+c` bindings and skips forwarding if
a modifier remap changes the shortcut, so Copy never sends `Ctrl+C`.

On another Machine, **Codex**, **Claude Code**, and **Antigravity** can
confirm a copy that stays on that Machine's clipboard. Use **Shift-drag**
then **⌘C** to copy directly to this Mac.

**Pi** and **OpenCode** send copies to this Mac over OSC 52 by default.
Codex falls back to OSC 52 on headless Linux without a display server.
Desktop ignores these copies if Ghostty sets `clipboard-write = deny`.

A fresh terminal view skips earlier copies. A reconnect that resumes
the live stream can deliver copies made during the interruption.

### Keep reading through a reconnect

If the server restarts or a Machine goes offline, Desktop keeps your selected
Work, Session, **Chat** or **TUI** mode, and keyboard focus.

- **TUI** and **Shell** show **Reconnecting…** over the current screen. You
  can keep reading and copying. When the same terminal reconnects, buffered
  output arrives without moving your place in scrollback or clearing your
  selection.
- **Terminal unavailable** means the Session **TUI** could not attach or
  start. Copy the error or click **Reattach** to open a fresh viewer. If
  that fails, the new error replaces the old one. **Chat** and **Open in…**
  stay available in the pane header.
- **Chat** keeps your transcript visible. You can edit your draft, including
  quotes and file references, while you wait to send it.
- If a **Session feed** fails, its pane shows the error and **Retry**. Look in
  **Brief** when no Session pane is visible. **Retry** clears the error and
  reopens only that feed. If it fails again, you’ll see the new error. When a
  feed ends normally, the notice says “feed closed” and has no button.
  A Workspace page watches only the Sessions open in its panes.
- **Changes**, **Files**, and **Workflow** keep the last content they
  loaded. If a refresh fails, use **Retry** above the content.
- In **Brief → Settings & Routing**, a failed routing or spend read shows
  **Routing unavailable** or **Spend unavailable** with the selectable machine
  error and **Retry**. Retrying clears that notice and re-runs only that read,
  leaving any loaded table data on screen.
- **Review** keeps a Machine’s pages until it answers again or leaves the
  fleet. Other Machines still update their pages and synced landings. If
  none answer, the last landings stay visible. When Mini goes away, you
  keep your scroll position under `Mini is away; showing what was last read`.
  A wide pane keeps the row selected. In a narrow pane, **‹ All N** still
  counts Mini’s pages and takes you back to them. A page that hasn’t loaded yet
  shows **Page unavailable** and names the Machine. In either case, you can
  **Retry** or wait for the list and page to reload automatically when the
  Machine returns.

If automatic retries stop or the process exits, see
[Desktop reconnect](sessions.md#name-bind-and-desktop-reconnect).

### Changes show at once

Actions in Desktop (Complete, Reopen, Claim, Unassign, Pause, Move, Rename)
update the UI on the click, including for remote Machines and the phone. If the
Machine refuses, the row returns and a Notice explains why for six seconds.
Use **⌘Z** on Desktop or **Undo** on iOS to reopen a Task completed without
settling children.

Desktop checks the Machine for open children before **Complete** (sidebar
or Review’s **Open merged** list) and **Abandon**. If the check fails,
Desktop posts a Notice, keeps the selection and writes nothing.

**Complete** asks only about parents with open children outside the selection.
It skips the question for a recorded unmerged PR. **Abandon** always asks,
even with an open PR. The sheet names each Work you’re abandoning and groups
unselected open children by parent. Your choice applies to the whole list.

- **Abandon Work** confirms cancellation when there are no children to settle.
- **Move Children** keeps children and their subtrees open. The button names
  the nearest open ancestor outside the selection, **Top Level** if there
  is none, or **Move Children Up** for multiple destinations.
- **Finish Children** marks all open descendants done. It appears only when
  every descendant in the preview has a merged PR.
- Otherwise, **Abandon Children** marks merged descendants done and abandons
  the rest, including open grandchildren. The Machine refuses if any
  descendant it would abandon has live work.
- **Cancel** (`Esc`) keeps the selection and writes nothing.

For **Complete**, Return chooses **Finish Children** when available and
**Move Children** otherwise. For **Abandon**, Return never confirms.
Choosing **Move Children** still cancels the selected Work.

Desktop settles selected children first. For a parent skipped during
**Complete**, the Machine checks the PR with GitHub. If it still blocks
completion, Desktop posts a Notice. If the PR just merged, a selected child
failed to settle, or a new child arrived, Desktop checks the affected parents
again. It shows any remaining choices or reports the refusal without retrying.
Earlier successes stand. Failed rows stay selected.

A leaf with an open or publishing PR stays open and selected. Desktop shows
a Notice pairing the Work’s short name or title with the wait sentence, such as
`Resume after sleep: Completes when PR #1979 merges`. A failed write in the
same batch takes priority over the waiting Notice.

After the six-second Notice expires, the sidebar row, the **State** column in
**All Work**, and the children list in the parent’s **Brief** keep showing
the completion label.

- **Completes on merge** while the PR is open or being published.
- **Completion queued** when no PR blocks the request and no error is recorded.
- **Completion failed** in warning ink when the PR closes without merging
  or settlement records an error.

The first two labels leave Work status unchanged. A failed completion
makes the Work **Waiting** when no hold applies and the Run has ended or
never started. The sidebar shows an amber dot. **All Work** and **Brief →
Children** show `Waiting · Completion failed`. Starting a Run clears the
wait and keeps the label. If the failure persists at Run end, the item
returns to **Waiting** and can trigger another notification.

Hover the row or **State** cell for the full sentence and Machine, even
when a narrow sidebar hides the label to make room for the title. In
**Brief → Workflow**, the sentence replaces the Run-end message or appears
below an active Run or hold.

A collapsed parent counts Waiting children without inheriting their labels.

To cancel the request and clear the inline state and Waiting item, run
`lf work reopen LOO-12`.

When every Task in a **Complete** batch finishes, the Notice offers **Reopen**
for parents whose children moved or ended. **⌘Z** reopens the other Tasks that
completed. You can also use `lf work reopen` for completed or abandoned Work.
Reopening restores planning state only. PRs stay closed and deleted branches
aren’t restored.

On Loopflow Mobile, swipe left and tap **Complete**, choose **Complete Work**
in `···`, or tap **Complete** in Review’s **Open merged** list. Choose
**Abandon Work…** in `···` to cancel the Work. Mobile always asks first.

When the phone shows open children, both actions check the Machine first.
Only completion skips the question for a recorded unmerged PR. The dialog
names up to five direct children and offers the same choices as Desktop.
The row stays in place until you choose. Completing a parent this way
offers **Reopen**. If the check fails, Mobile posts a Notice and writes nothing.

Completing a leaf skips the check and keeps offline queueing and **Undo**.
If the PR is open or publishing, Mobile replaces the completion Notice with
the Work’s short name, tracker identifier, or title and the Machine’s wait
sentence, such as `LOO-12: Completes when PR #1979 merges` (or
`Update the guide: Completes when PR #912 merges` when the Work has no short
name or tracker identifier). Mobile shortens long names to leave room for the
wait sentence. **Undo** cancels the request. The row returns open when the feed
catches up.

If a new child blocks either action, Mobile clears any completion Notice and
asks again with the updated list. If no children remain, Mobile shows the
original refusal and stops.

Abandoning Work cancels it even if [cleanup](work.md#end-work) can’t finish.
Desktop and Mobile post a Notice only when cleanup is incomplete for selected
Work. The Notice excludes descendants abandoned through the parent. For one
affected Work, both apps show the Machine’s sentence with the short name,
tracker key, or ID prefix. In Desktop, **Show** opens the retained Workspace
or the listed Work if no checkout can be identified. If neither is available,
the Notice has no action.

Machine health keeps listing checkouts that need action after the Notice
fades, including completed Work and descendants settled with **Abandon Children**.

Desktop counts multiple affected rows in one Notice, for example
`Canceled, but cleanup didn’t finish for 2 Work. Checkouts, branches or PRs may remain.`
Rows that failed to cancel stay open and selected.

**Reopen** restores only the parent. Children stay moved, done, or abandoned.

If the Machine disconnects briefly, Loopflow retries edits when it reconnects.
Desktop retries Task edits for up to a minute. Mobile and Desktop’s Memory
editor retry for up to a day and disable editing after about 10 seconds offline.

An unconfirmed edit may have taken effect. On either device, you might see
“Release checklist may not have been completed.” If the Machine reports
`outcome_unknown`, it also says “Inspect the affected work before retrying.”

In the iPhone Work list and Desktop’s Memory editor, Loopflow rolls back the
preview and rereads the list after a cancellation or an unconfirmed write.
In Memory, “Note may not have been saved.” appears and your draft reopens.
Check the list before saving again.

Both devices show up to three lines of a Notice message. To pause the timer,
hover over any Notice on Desktop or hold a finger on it on iPhone. Moving
away or lifting your finger gives you another six seconds.

If a failure includes a diagnostic such as `database is locked`, it appears
in monospace below the message. On Desktop, right-click it and choose
**Copy**. On iPhone, select it, lift your finger and tap **Copy**.
See [Connect clients](server.md) for connection recovery.

### Repositories

Choose **Go → Repositories** or search for **Open Repositories** in **⌘K**.
The window lists the same repositories as **All repositories → Repositories**.
It opens on the repository with the most measured tokens in the last 24 hours,
or the first in display order if none were measured.

Click a card or use **↑** and **↓** then **Return** to swap repositories.
Cards show 30-day totals and move above the graph in narrow windows. Card
status lines share the sidebar's counts, separating `N failed` (failure ink)
from muted `N stopped`. Each refresh sorts them by waiting and stopped Work,
then by weekly usage, monthly usage and name. Answering a checkpoint leaves the
cards in place.

#### Read the graph

Switch between **Last 24 hours**, **Last week** and **Last month**. Cached
reads rise above the line. New tokens (uncached input plus output) extend
below it. The caption gives the multiplier for the lower bars. Hover a bar
for its time range and total. The strip underneath highlights the selected
period within the month.

Unmetered turns count toward the summary but contribute no bar. The footer
reports Machines that haven't reported, sync errors, and turns from
set-aside or unknown repositories. Usage and membership
refresh when you open or focus the window, press **⌘R**, or edit membership.
While a sidebar shows **All repositories**, Desktop also refreshes usage
every ten minutes. The sidebar and this window share that reading. Work
counts update live.

#### Act on Work

**Open Work window** takes you to the selected repository. **Waiting for you**
lists Waiting items first, then stopped Work. Choose a title to open that
Work or **Show N more** to see rows beyond the first four.
**Reply** opens a checkpoint inline and holds your answer if its Machine is
offline. **Steer instead** opens the Work window. Use **Run again** for a
failed Run or **Continue** for an interrupted Run.

#### Fix or remove a missing checkout

Suppose you rename `~/src/payments` to `~/src/payments-api` on this Mac or a
connected peer.

If the checkout is missing when you click **Continue** or **Run again** in
**Repositories → Waiting for you**, Desktop shows the refusal under the
stopped Run. If you answer a checkpoint in a Work window or Repositories,
it appears below the answer choices. Look for **Checkout missing on this
Mac** or the name of the Machine that refused the action.

Choose **Reconnect** for the folder to keep, then try the action again.
Reconnecting clears the warning for every affected Task in that repository
on that Machine. **Dismiss** hides it for just this Task and leaves the
checkout unchanged.

**Reconnect** stays disabled while the Machine’s report is cached. The
warning disappears when a live report confirms the checkout is launchable.
If the Machine found no match or the checkout was removed, read the
instructions in the refusal. In a Work window, choose **Open Repositories**
to locate or remove a missing checkout.

You can also fix or remove a missing checkout directly in **Go → Repositories**:

- If the card is visible, open **Setup → Checkouts**. Each Machine that
  reports a checkout has its own row, with this Mac first.
- If the repository is set aside, find the missing notice in the footer (for
  example, **1 checkout is missing on this Mac.**) and choose **Fix or
  remove**. The footer groups missing checkouts by Machine, including missing
  checkouts outside a manual list. **Show N more** reveals up to four more at
  a time. Removed checkouts and deleted temporary checkouts don't count.

Loopflow checks non-hidden folders directly inside that Machine's
[repositories folder](config.md#repositories) (`repo_root`, default
`~/src`) for the checkout's Git locator. When the row reads
`Checkout missing at …/payments. Found at …/payments-api.`, choose
**Reconnect** to reattach the checkout to its repository ID and Work history.
If several folders match, choose **Reconnect** beside the path you want.
In manual mode, **Reconnect** and **Locate…** also add the checkout to the
manual list.

If the new path isn't listed, choose **Locate…** and select the folder.
On a connected peer, enter the path on that Machine and choose **Move**.
If the original checkout is still there or another repository owns the
destination, the row explains the conflict. For an offline Machine, the last
report stays visible with actions disabled.

If the checkout is gone for good, choose **Remove** on its row. Only that
Machine stops reporting it as missing. Files and Work history stay.
**N set aside** opens **All repositories → All records** with each Machine's
reason.

Starting a Run never clones a repository. For CLI recovery commands, see
[Checkout missing or removed](troubleshooting.md#checkout-missing-or-removed).

#### Manage checkouts on this Mac

- **Add repo** registers one or more checkouts, including empty ones. Adding
  a moved checkout with its original Git locator reconnects it, even after
  **Remove**.
- **Scan** imports authored Waves from the [repositories folder](config.md#repositories).
  Option-click to change folders. **Add them** registers all untracked
  checkouts in the footer. Matches for missing checkouts appear only on
  their **Reconnect** rows.
- In **Setup → Checkouts**, the folder button reveals any live local checkout
  in Finder, including temporary and unlisted checkouts. For unreadable paths
  or cached reports, the row shows the Machine's explanation and no folder button.
- **Use a manual list** saves the displayed local checkouts and switches off
  folder discovery. Choose **Remove from this Mac** to drop an entry from
  that list. **Show every repository again** restores folder mode.
- Before you confirm removal, Loopflow tells you whether the card stays in
  Repositories or is set aside. A current checkout on another Machine,
  live or cached activity, or a missing Machine report keeps the card visible.

**Default agent** and **New Runs start on** save personal overrides for the
repository's Work. **Tracker** shows the configured tracker even without a
local checkout. With a local checkout, choose **Open in Settings** to edit
the tracker or **Connect Linear** to set one up.

### Settings

Press **⌘,** to open Settings (styled on Loopflow's desk sidebar and framed
stage pane across all seven destinations). Search for a pane, label,
configuration key, alias, description, Chat, Typography, Notification,
Navigation preference, or keyboard shortcut. Select a result with ↑/↓ and Return
to reveal the control. A switch in the results edits the destination shown
beside it.

**General**, **Appearance**, **Shortcuts**, **Agents**, **Machines**, and
**Mobile** hold personal preferences. **General** includes Task Files autosave,
the Chat busy-send default (**Steer** vs **Queue**), **Activity**
(**Grouped**, **Full**, **Essential**), **Find position**, and **Live tail**.
Enable macOS **Notifications** for live waiting boundaries. Use **Machines** to
check connections and set the plan hub. **Open ~/.lf/config.yaml** opens the
global file for settings such as Machine pools and SSH forwarding.

**Project & Wave Config** holds agent overrides, Context, Git & Release, and
Machine placement. Pick a repository or Wave from your Work tree (`work.ls`) in
**Applies to**, or use **Choose Checkout…** to select another directory. Under
**Waves**, Settings lists every open Area under the selected repository
(including childless local Areas and linked tracker Projects) alongside open
parent Work with open children, omitting childless Tasks and anything under an
ended parent. Every edit saves to your personal `.lf/config.local.yaml` (the
repository section for a checkout, or the Wave section when viewing a Wave). Desktop shows committed
defaults from `.lf/config.yaml` alongside your local overrides. To change a
shared default, edit the file and commit the change in Git.
Saving the first setting creates `.lf/config.local.yaml`, and **Open file…**
opens it in its associated app. Switching to a personal pane keeps the selected
checkout ready for your return.

Expand **Skill or Graph step** to see launch settings for that target.
**Inspect general work** returns to all settings. A step needs an `id:` before
you can save its preferences. Git & Release applies to the repository. While
viewing a Wave, **Inspect repository settings** returns to its checkout. Opening
a search result selects general work or the checkout when the setting requires
it.

Unset controls and **In effect** show what currently applies and where it came
from. For example, open **Project & Wave Config** on a checkout where
`.lf/config.yaml` sets `merge_method: squash` and `.lf/config.local.yaml` does
not declare it. **Merge method** shows **Squash (from Shared repository
settings)** and **In effect** shows **Squash · Shared repository settings**.
Choose **Rebase** to save `merge_method: rebase` to `.lf/config.local.yaml`
without touching `.lf/config.yaml`. **In effect** updates to **Rebase · My
repository settings**. Expand **In effect** to inspect every contributing
candidate and file path, or click **Reset** to drop the local override and
inherit **Squash** again.

- **Reset** removes a simple control’s declaration immediately. Clearing a text
  or number field also resets it. YAML editors preview removal with **Reset…**.
  For additional documents, **Save empty list** clears inherited entries. Reset
  lets them apply again.
- **Move to My Repository Settings…** appears on a personal Wave override when
  your repository slot in `.lf/config.local.yaml` is empty. Review the YAML
  diff and **In effect after move** before clicking **Confirm move**. If the
  file changes before you confirm, review the updated preview again.
- Switches and pickers save immediately. Text fields save on Return or focus
  loss. Escape discards the text. YAML editors have **Apply** and **Cancel**.
  **Undo** or **⌘Z** restores a saved edit or move even after switching scopes.
  If the declaration changed on disk, use **Refresh** to review it before
  retrying. A rejected edit leaves its field editable. An unavailable scope
  keeps the last reading visible and pauses edits. If the local server
  restarts, Settings reconnects automatically and enables edits when fresh
  values arrive.
  Settings and the CLI share the same [configuration files](config.md).

**Appearance** selects built-in or personal themes, imports Ghostty themes, sets
**Interface density** (**Compact** by default, or **Comfortable** for roomier
strips, padding, and controls at the same text size; also in the **View** menu),
adjusts **Content size** (`11–20 pt`, default `13 pt`) and **Code size**
(`11–18 pt`, default `12 pt`) independently across transcripts, Work pages,
Markdown blocks, and code views (keeping pane headings larger than content text
and chrome sized to density), or opens the color editor.

Under **Yours**, choose **Import file…** to preview a Ghostty theme. Try
`/Applications/Ghostty.app/Contents/Resources/ghostty/themes/Catppuccin Latte`.
The window changes color immediately. Under the theme name, the editor lists
any text colors it adjusted for contrast. **Apply** saves the complete theme to
`~/.lf/themes/<name>`. **Cancel** restores the previous theme.

Files in `~/.lf/themes` and `~/.config/ghostty/themes` appear as cards
automatically. Selecting a card applies the same repairs silently. If a problem
affects either appearance, the window banner shows the warning or problem count.
Click **Choose Theme…** to see each fix in **Settings → Appearance**. Other
files that failed to parse appear only under **Theme files that couldn’t be
read** below the cards. Paired [Loopflow Mobile](#loopflow-mobile) devices
follow the Machine’s `theme:` choice. See the
[Themes README](../swift/LoopflowDesign/Themes/README.md) for file syntax,
color mapping and [fallback rules](../swift/LoopflowDesign/Themes/README.md#theme-resolution).

**Shortcuts** lets you record and reset keys for Desktop and repository actions.
Built-in app and editor shortcuts appear alongside them. Custom bindings are
saved by action name so they survive default-key updates. When two actions
share a key in the same window and scope, both rows show a conflict warning.
Pane-over-window sharing such as **⌘[** for window Back and Files’ Previous
File Location displays `Also used by <Title>`. Newly captured shortcuts include
Command, Control, or Option to keep them clear of typing. **⌘W** is reserved
for **Close Window**.
**Mobile** shows a green dot and pairing code when
[phone access](server.md#phone-access) is ready.

**Machines → File access** shows which app macOS associates with agents on
this Mac and whether [Full Disk Access](security.md#macos-file-access-tcc)
is on. Search for *File access*, *Full Disk Access*, *Desktop*, or *Privacy*.
When access is off for the app, **Open System Settings** takes you to
**Privacy & Security → Full Disk Access**. The row refreshes when you return
to Desktop.

While **Machines** is open, it checks up to four registered identities at
once and distinguishes connection errors from ended rentals.

## Loopflow Mobile

Loopflow Mobile opens on **Waiting**. Tap a checkpoint to review the question
and choose an answer, or tap a blocked PR landing or failed queued completion
to see what needs attention. **Open Work** takes you to the full conversation
and Companion.

Suppose you tap **Continue** and lose the connection while the card says
**Sending**. Return to **Waiting** or open the Work in **Chat**. Even if the
Run has reached another checkpoint, the original question stays with your
choice. On reconnect or relaunch, Mobile checks that question on the Machine
that reported it. If another answer arrived first, that’s the one you’ll see.
The receipt shows your choice alongside the recorded choice, who answered
(you or a Session) and the source Machine. Mobile keeps the question on this
phone until you see the result. Tap **Dismiss** to clear it from both
**Waiting** and **Chat**.

**Reply unconfirmed** means your answer may still go through. Tap **Check
status** to look again without resending. If the question is still open, a
live report lets you choose again. Mobile never resends an answer automatically.
If the Machine refuses an answer, you’ll see why. If it reports the original
question as stale or missing, the card says it’s no longer waiting.

If a Machine goes offline, **Waiting** keeps its last report with an **as of**
time. You can reply again when a live report arrives. In **Work**, choose
**All** for open Work or **Done** for completed Work. **Waiting**, **Working**,
**Stopped** and **Idle** use live Run status. Rows and **Agents** tiles show
the Machine's status word (**Waiting**, **Working**, **Stopped**, or **Failed**
for a failed Run or CI incident) and print no status word while **Idle**.
Cached and unreachable Work stays under **All** and never appears under
**Idle** or in **Agents**.

At **All repositories**, one row summarizes live **Agents** above the list
(`› Agents  2 waiting · 1 failed · 3 working`).
Direct links still open Work in repositories you’ve set aside. Tap a repository
to see its open children. A semibold row with a chevron shows the number of
open descendants and the most urgent live status in that branch. Tap the row
to go deeper. For example, tap `loopflow`, then `flow`, then `LOO-1270`. Tap
the title in the navigation bar to open `LOO-1270` itself. Tap Back or swipe
from the left edge to go up one level. Hold Back to jump to any ancestor.

Search or choose a filter other than **All** to see matches at every depth
below you. Each result opens directly, including parents. Filters keep
**Agents** visible. Search hides **Agents** until you clear the query, open
Work or jump to **Agents**. Expand **N without a conversation** to see quiet
leaves. Parents and live rows stay visible.

[Connect your phone](server.md#phone-access) over Tailscale. Work opens in
**Chat** when it has a conversation and in **Companion** otherwise. Reading,
steering and switching Work preserve the terminal grid on your Machine.

- **Move between panels.** Tap **Work**, **Chat** or **Companion** at the
  bottom, or swipe between panels. **Work** shows the open Work’s siblings
  or, for a parent, its children. Swipe left from the list’s trailing edge
  to return to the open Work. Swiping a row keeps its usual actions. Panels
  keep their scroll positions through rotation.
- **Switch Companion modes.** Swipe the strip above the tabs. Repositories
  show **Overview** and **Review**. Other Work has **Brief**, **Changes**,
  **Files**, **Workflow**, **Review** and **Shell**. Only **Changes**, **Files**
  and **Shell** require a Workspace. Companion restores the last reading mode
  when available, otherwise **Brief** or **Overview**. Open **Shell** explicitly
  to connect.
- **Review pages and landed Work.** **Companion → Review** lists
  [pages and merged PRs](work.md#review-pages-and-landed-work) for the open
  Work and its descendants across Machines. Each row shows the page title
  or filename and a count of queued notes, marks and answers. Tap a live
  page to annotate it. The footer counts notes on that page. Tap **Chat**
  to close any raw terminal and jump to the composer. On a descendant page,
  tap **Open** to go to the owning Work’s **Chat**.
  Under **Open merged**, tap **Complete** to move a row into **Landed**.
  If children are open, Mobile checks the Machine and lets you move them
  up, finish them (when merged), or abandon them.
  Reopening the Work returns it to **Open merged** without reloading Review.
  Tap a merged PR to read its summary, read-only retained pages and receipts,
  or choose **File follow-up** or **Revert…**. **Show earlier** loads older
  merges. Use **‹ All N** or **Back to landed Work** to return. If a Machine
  goes away, **‹ All N** still counts its pages. Tap **Retry** above the list
  to refresh it.
- **Agents.** Tap the summary row at any level to show or hide the grid in
  place. Changing levels or opening Work folds it again. The grid shows
  **Waiting**, **Working** and **Stopped** Work below you, most pressing first.
  The root also includes live repositories. When no Work qualifies, the row
  disappears.

  Each tile shows status, title and, for remote Work, the Machine. When the
  Machine confirms a live step, its **Working** tile shows the agent on one
  line below the title and above the Machine. You’ll see **Codex · gpt-6.2-sol**
  for an explicit model or just **Codex** for the default. Cached readings
  omit the agent. Conversations show a live snippet or a saved one with its
  time today or date on earlier days. Tap a tile to open
  **Chat**. Work without a conversation shows its status sentence and opens
  **Companion**.

  To jump to the grid at **All repositories**, tap the grid button or the open
  Work’s title, pinch inward in **Chat**, or press **⌘O**. The grid opens
  with the highlighted tile in view. If the open Work is **Idle** or in a
  set-aside repository, you land on the **Agents** row instead. Tap **Chat**
  or press **⌘O** again to return to Chat.
- **Create Work.** Tap **+** in the Work list or **New Work** on an empty
  scope. Write or dictate a request, choose a repository, and tap **Create &
  start**. A fresh draft uses the current scope’s repository if its checkout
  can start Work on the paired Machine.

  **Repository** opens with the paired Machine’s latest list of registered
  checkouts. If your draft names an unregistered repository, choose another
  destination. You can submit from a cached list. Mobile keeps your draft
  if the Machine refuses. If you see **Machine unavailable**, tap
  **Retry connection**.

  The Task opens when the Machine answers. If the reply is lost or you
  close the sheet first, look for your words and the Machine’s name at the
  top of the list.

  ```text
  Add retry metrics for webhook delivery
  Waiting for Laptop
  ```

  **Starting…** and **Waiting for Laptop** need no action. Mobile checks
  automatically on launch, on reconnect and when you pull to refresh. The
  Task replaces the request when it appears. You can find pending requests
  at **All repositories** or in their repository, including through search.
  **Done** and nested scopes hide them.
- **Choose a default agent.** If several harnesses are installed and the
  Machine has no default, **New Work** keeps your draft. Tap a harness to
  save it as the default for that Machine and start this Work. If saving
  fails, tap again. If no harness is installed or Mobile can’t read the
  list, the sheet shows the Machine’s explanation.
- **Reconnect a moved checkout.**
  - **Existing Tasks.** If a missing checkout blocks **Run**, **Continue**,
    **Start from…**, or **Turn Auto on** in the **···** menu, look below the
    panel header. A refused checkpoint answer appears there in **Chat** or
    below the answer choices in **Waiting**. Tap **Reconnect** for the folder
    to keep on the named Machine, then try the action again. Reconnecting
    clears the warning for all affected Tasks in that repository on that
    Machine. The warning also disappears when a live report confirms the
    checkout can start Work. **Dismiss** hides it for this Task only.
  - **New Work.** Removed, missing, and unreadable checkouts appear greyed
    out in **New Work → Repository**. The Machine’s explanation appears below
    each name and on the destination card if your draft uses that checkout.
    Tap **Reconnect** beside the path to keep. The row updates in place.
    Tap **Create & start** when you’re ready to submit.

  **Reconnect** stays disabled until the Work list receives a fresh report
  from the affected Machine after launch or reconnection. If the Machine
  can’t identify itself or find the checkout, follow the refusal to fix it in
  [Desktop](#fix-or-remove-a-missing-checkout) or with
  [`lf repo --relocate`](troubleshooting.md#checkout-missing-or-removed).
- **Retry a refused request.** If **New Work** is still open, edit your
  draft there. Otherwise tap **Not started** to edit and retry, or swipe
  left and tap **Delete**. **Create & start** offers the harnesses again
  if the Machine still needs a default. If the Machine refuses again, the
  row keeps your latest request and shows the new reason. Any separate
  draft stays intact.
- **Check an unconfirmed start.** Before the Task appears in a live list
  reading, the pending row shows **Start unconfirmed** with the Machine’s
  explanation. Once listed, the Task stays outside the collapsed conversation
  group and carries that explanation on its row until you open it or a primary
  Run starts. If the Task has ended or been removed, the explanation appears in
  a Notice instead.
- **Work actions.** Open the header’s `···` menu for
  **Run**, **Continue**, **Pause**, **Interrupt step**, **Review checkpoint**,
  **Turn Auto on/off**, **Attend** or **Unattend**, **Complete Work**,
  **Start from…**, and **Abandon Work…** (along with any refusal reason)
  alongside Chat activity, **Live tail**, and Session switching. **Auto** runs
  through checkpoints and merges without waiting. Repository Work omits
  **Complete Work** and **Abandon Work…** (and has no **Complete** swipe in the
  list). On a parent with open children, both **Complete Work** and
  **Abandon Work…** [check the Machine for open children](#changes-show-at-once)
  before settling.

  Tap **Pause** and the Work row and **Agents** tile show **Pausing…** without
  a dot. Run controls stay disabled while the request is pending. The Work
  stays under **Working** with its agent label and count until the Machine
  reports a new status. A refusal restores the prior status. If the link
  drops, the row shows the last report time.

  **Attend** routes checkpoints to you. The server chooses a Machine for
  unowned Work. **Unattend** clears attendance on every Machine holding it.
  The menu item stays disabled until each successful change appears in a
  live report from that Machine.

  If a peer is offline, refuses, or doesn’t confirm the change, a Notice
  names it. Other Machines can still clear attendance. Tap **Unattend**
  again to retry only the Machines that still show the Work as attended.
- **Undo a completion.** Swipe left on a Work, tap **Complete**, then tap
  **Undo** (or **Reopen** for a parent whose children moved or ended).
  The row returns immediately. If the connection drops, Mobile waits for the
  Machine to confirm completion before reopening the Work. If you quit before
  it reconnects, check **All** and **Done** when you return. Mobile reads the
  Machine’s state on launch without replaying either action.
- **Read a conversation.** Switch activity between **Grouped**, **Full**, and
  **Essential** in the Chat `···` menu (or **⌘⇧D** with a hardware keyboard). Scroll
  up or start a text selection to pause auto-follow. **Answering** shows the prompt for the
  reply you’re reading. Tap **Latest** to resume following and see new output.
  With auto-follow paused, Chat restores your message at the bottom of the pane
  when you return from another Work or Session or reopen a headless Session
  sheet. **Latest** stays available. Drag down to dismiss the keyboard.
  Tap a long reply or tool output to expand it.
  **Load earlier** reads older pages across provider threads. Chat keeps up to
  eight earlier pages until you leave the Session or background the app.
  If the message is outside the loaded history when you return, Chat opens
  at the newest reply with auto-follow still paused. For further interactive
  Session history, open the terminal. Toggle **Live tail**
  in the Chat `···` menu or choose **Toggle live tail** in **⌘K** with a hardware
  keyboard. The phone caches only committed transcript rows.
  [Chat activity modes and live tail](#chat-and-tui-in-a-session-pane).
- **Browse details.** Tap a path in Chat or a terminal to see the diff for a
  changed file or the source for an unchanged file. A link like `swift/Foo.swift:42`
  jumps to line 42 in the diff if it includes that line, otherwise in the source.
  Bare and Markdown `loopflow://` links in prose—and
  `loopflow://` links opened from other apps—resolve on the paired Machine and
  route to the target Work, Session, or `?path=<file>&line=<n>` file reference
  (if no Machine is reachable, a Notice explains why and the current pane
  stays). Files, directories, and diffs from the checkout open in
  the same sheet. **Whole file** opens the source from a diff at the same line.
  **Back** returns one page. **Close** or a downward drag on the sheet header
  dismisses it.
- **Checkpoints, review cards, turn diffs, and proof receipts.** Chat and
  **Waiting** share the same checkpoint receipt, even for Work without a
  Session. Tap a live option or press `1`–`9` with a hardware keyboard.
  **Steer instead** keeps your draft. Chat also renders inline `lf page` cards
  with **Open full page** opening **Companion → Review**, collapsed per-turn **Checkout changes
  observed between snapshots** diff cards (expandable while the Machine
  retains the turn’s snapshots, even after worktree cleanup) with intraline
  highlights and line-range notes, and collapsed provenance disclosures (**Continued
  automatically**, **Retried after step failed**). **Brief** and **Changes**
  show the collapsible **Proof-of-work receipts** strip with exact verification
  commands and **Stale — edited since** markers when edits follow a passing
  check.
- **Switch Sessions within Work.** The Chat `···` menu lists interactive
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
  their last receipt while offline. Drafts, attachments, and unconfirmed steers
  survive panel switches, backgrounding, and app relaunches. An ended headless
  Session shows **Ended · read-only** and keeps its receipts.
- **Paste or drop images.** Paste screenshots, Photos selections, Safari images,
  or image files into the composer. You can also drag in images on iPhone or iPad.
  The phone uploads each image to the Session’s Machine over Tailscale. While the
  Machine wakes or reconnects, the composer says **Wait for a live transcript.**
  Image chips stay on this device across app relaunches.
- **Keep writing after you send.** Send “Run the tests” and start typing
  “Check the logs.” If the Machine rejects the first message, the second
  stays editable. You can copy the first from **Steer failed** until you tap
  **Dismiss**, even after relaunch. If the composer is empty, Chat puts the
  rejected message back there.
- **Recover a saved draft.** If Chat can’t read the saved draft or steers,
  you can keep typing, but the phone can’t save your changes or submit a
  message yet. Tap **Retry** to restore earlier text below your edits.
  Once the draft loads, you can hold or send the message yourself.
- **Check an unconfirmed steer.** If the connection drops before a receipt
  arrives, **Delivery unconfirmed** stays with the saved message across
  relaunches. Only **Resend** retries it, using the original request ID and
  delivery mode. Reconnect to the same paired Machine first. The Machine
  that saved the steer remembers its receipt for one day. Resending after
  the Work moves can save a second steer on the new Machine. **Dismiss**
  clears the local copy.
- **Read while disconnected.** The line above the panels says **Reconnecting**
  and shows the last read time, if known. Longer outages also show **Retry**.
  **Agents** disappears and the **Waiting**, **Working**, **Stopped**, and
  **Idle** filters empty out. Choose **All** to see open Work. Cached rows show
  **Unavailable** with an **as of** time.

  An open Work keeps its loaded **Brief**, **Workflow**, **Chat**, and **Files**.
  The `···` menu shows the last report time in place of Run controls until a
  longer outage hides Work edits.

  **Companion → Review** keeps loaded pages and landed Work while your phone
  is offline. The connection line is the only notice on the list, landed-Work
  detail, and open pages. If you open Review or a page for the first time
  offline, you’ll see **Review unavailable** or **Page unavailable** with
  **Retry**. It loads automatically when the Machine reconnects.

  If a fresh reading shows a Machine is away, the list and landed-Work detail
  show **Review unavailable on …** with **Retry**. The notice turns red only
  if a live Machine fails to answer. Review clears waiting marks for away
  Machines but keeps their pages until they answer or leave the fleet.
  An open page names only its own Machine when it’s away and offers **Retry**.
  You keep your scroll position, even if you followed a link to the page.

  Mobile reconnects automatically, even if it opens offline. Live status returns
  with the first fresh reading. Backgrounding the app pauses retries.
  Chat clears the live tail and disables **Send**, **Steer**, and **Resend**
  until it gets a live reading. If the connected server reports the Work’s
  Machine offline, Chat shows the reason with **Retry**. A refusal such as
  **Session not found** stops automatic retries. If the last reading has no
  recorded end, Chat says **Was working as of HH:MM:SS** or **Nothing here
  says it stopped**.
- **Read a Session with missing history.** An empty interactive Session opens
  directly above the composer. A running headless Session awaiting its provider
  thread shows **No conversation yet**. An empty ended headless Session
  says **This Session ended with no recorded messages.** Missing or expired
  transcripts show the recorded turn count. **Transcript unreadable** offers
  **Retry**.
- **Use the raw terminal.** For an interactive prompt or provider picker,
  choose **Use terminal here** in the Chat `···` menu and confirm the grid
  takeover. If **Start it** reports that the Session is running in another
  terminal, choose **Take over…** to review the warning. Confirm to stop the
  other client and discard its unsent text. To leave it running, tap
  **Cancel** or tap outside the popover.

  If the connection drops during take-over, tap **Reconnect** to check for a
  held terminal. If none is available, tap **Start it** again. Mobile asks for
  fresh confirmation if the other client is still running.

  For the Workspace shell, choose **Companion → Shell**. If a forwarded attach ticket expires in
  flight, the phone fetches a fresh ticket and retries attach once without
  starting the Session or replaying input. Drag down to dismiss the keyboard.
  Scrolling keeps it dismissed. Returning to Chat, leaving the terminal’s
  panel, opening a file sheet, jumping to **All repositories**, switching Work, or
  backgrounding the app closes the terminal link.
- **Tap links in Chat, Brief, Review, and terminals.** Check web and email
  destinations before tapping **Open link**, including in **Waiting** previews,
  Review page sheets, and landed PR summaries. International domains appear in
  ASCII, so `https://bücher.example/a` shows `xn--bcher-kva.example/a`.

  | Link | What happens |
  |---|---|
  | Web or email link | A Notice shows the host, port and path or email address. Tap **Open link** to leave Loopflow. |
  | `#42` in Chat | Opens PR #42 directly in the same `github.com` repository as the Work’s PR. Without a valid GitHub PR link, including in **Waiting** previews, Loopflow posts `No pull request link is available for #42.` with no action. |
  | **Open PR #42** in the Work `···` menu or the PR in a landed Work’s header | Opens directly in the browser. An invalid web URL hides the menu item and leaves the PR as plain text in the header. |
  | `loopflow://…` | The paired Machine resolves the link. Loopflow closes any **Waiting** preview and opens the Work, Session, or file in the app. |
  | An in-page `#section` anchor in a Review page | Scrolls to that anchor in place. |
  | A relative page link in live Review, such as `tech-topics.html#topic:7` | Opens the linked panel or anchor in the current **Companion → Review**. Use a return link or **‹ All N** to go back. While the Machine is away, same-page links still scroll in place. A link to another page keeps your place and asks you to open it again after the Machine reconnects. In a sheet, same-page links update in place. **Back** restores the previous page at the panel or anchor you left. |
  | Relative path, absolute path, or `file://…` URL inside the checkout (including `.page.html` sources) | Opens the diff or file sheet at the cited line. In a **Waiting** preview, choose **Open Work** first. |
  | File link in another Work’s live Review page | Posts `Open this page’s Work to view files.` |
  | File or sibling page link in a retained Review page or landed PR summary | Posts `This Work landed. View files in the PR.` |
  | File outside the checkout, `..` without a recorded Session or Shell directory, `~/…`, missing Workspace, web URL with `user@host`, malformed link, or another app scheme (`slack://…`, `data:…`) | A Notice explains why the link can’t open and offers no action. |

  Session Chat and raw terminals use the same recorded tool directories as
  Desktop. **Companion → Shell** tries the OSC 7 directory, then the checkout
  root. **Brief** uses the checkout root and **Review** uses the page’s
  directory. See [link examples and precedence](#links-in-chat-and-terminal-panes).

  Include a slash in plain terminal output (`./AGENTS.md:12`). Markdown and
  OSC 8 links also accept `AGENTS.md:12`. Both `src/lib.rs:12:3` and
  `scripts/test.py#L12` jump to line 12.

  In a raw Session or **Companion → Shell**, tapping a link sends nothing to
  the running program. Links work when a program captures clicks. They pause
  while it tracks every mouse move (DEC mode 1003). A tap that misses a link
  focuses the terminal only with a hardware keyboard connected.
- **Recover a terminal reply.** If you switch apps just after sending from
  **Reply**, the command may already have run. If delivery is uncertain,
  open that Work’s **Chat** to see the full text and its original Session or
  Shell, even offline. You can copy or **Dismiss** it without opening the
  terminal. Check the result before entering it again. Mobile never replays
  terminal input and keeps no recovery copy of individual keystrokes.
- **Clear saved replies.** Recovery copies stay on this device across
  relaunches. In the Work list, **Machine → Forget Machine** deletes that
  pairing’s cached theme, transcripts, drafts, failed and unconfirmed messages,
  terminal replies and pending checkpoint receipts. If deletion fails, the
  Machine stays listed. Choose **Forget Machine** again to finish cleanup.
  Pending Work requests stay on the phone until you re-pair the original
  Machine and Mobile checks their status.
- **Work on another Machine.** The paired server routes Chat, Brief, Changes,
  Files, Workflow, Review, and Shell to the Machine running the Work. When the
  Work moves, the transcript and live tail follow it. While the link is up
  and Chat awaits its first live reading, **Waking Machine…** appears above
  the cached tail.
  **Hold** queues one message to send when the live reading arrives. **Cancel**
  returns it to the composer. Reconnecting keeps the message held and the
  timer running. After 30 seconds, **Machine is still waking** offers
  **Try again** and keeps the message held. If the server reports a read
  failure, Chat keeps cached rows, returns the message to the composer,
  and offers **Retry**.
  Relaunching the app before the Machine answers restores the text as a draft.
  If the conversation is missing, Chat shows **Session not found** with
  **Retry**. Interactive Sessions also offer **Use terminal here** in the
  Chat `···` menu.
- **Match your Machine’s theme.** In Desktop’s **Settings → Appearance**,
  import Catppuccin Latte and click **Apply**. Open Mobile in light appearance
  to see Latte in the Work list, Chat, Companion and Session terminal. Mobile
  saves the theme for offline launches and checks for changes when you return
  to the app. If the **Machine** button in the Work list shows a warning,
  choose **Theme problem** (or **N theme problems**) to see where to fix
  each issue on your Machine. Then tap **Check again**. If the Machine sends
  only theme names, Mobile keeps its cached theme until you update `lf` on
  the Machine. See the
  [theme resolution rules](../swift/LoopflowDesign/Themes/README.md#theme-resolution)
  if a color or theme is missing.
- **iPad and hardware keyboards.** On iPad, Loopflow uses the same full-width
  three-panel deck as iPhone (and Continuity between Mac and iPad labels the
  device as `iPhone`). Shortcut hints stay hidden on touch-only devices; when a
  hardware keyboard is connected to iPhone or iPad, hints appear and these
  shortcuts are active:

  | Key | Does |
  |---|---|
  | `1`–`9` | Answer an open Flow Checkpoint option in served order |
  | **⌘[** / **⌘]** | Move left or right across the three panels (Work · Chat · Companion) |
  | **⌘O** | When Work is open, expand **Agents** at **All repositories** or return to **Chat** if already expanded there |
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
atomic request pinned to the owning Machine; if the Work moved or another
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
contains text, Chat asks before replacing it. Attachments and stashed drafts
stay on their device.

A claim clears the previous device’s confirmed copy without a notice, even if
the other device later empties the draft. If you edited it locally, Chat keeps
your changes as a new draft. The Machine remembers which drafts it sent, so
reopening after a send behaves the same whether or not the server restarted:

- If you quit Desktop, continue on iPhone, and send, Desktop clears the text,
  keeps any local attachments, and shows `This draft was already sent.` The
  message appears once.
- If your device still has unconfirmed edits, Chat keeps them as a new draft
  and shows `An earlier version of this draft was already sent.`
- If you try to send before the devices catch up, a conflicting request shows
  `This draft was already sent. Sending it again adds a second message.`

An ended headless Session stays read-only. You can read its transcript and any
catch-up summary, but can no longer share a draft or send a reading handoff.

Each Session has one shared draft. Typing saves it after a short pause, and
sending or emptying the composer clears it immediately. Other devices see the
holder and character count until they claim it. The owning Machine keeps
drafts and handoffs in memory and prunes them on writes after 24 idle hours.
After a restart, the first device to reconnect with an unsent draft holds it.
Requests follow Work when it moves Machines, but its saved position and
draft stay on the previous Machine. Desktop, iPhone, and the Machine server need
compatible protocol versions for Chat and steers.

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
```

Each line is `{"answers": null, "unavailable": null, "body": {…}}`, where
`body` matches `--json` alone (send `{"id": 1, "args": {…}}` on stdin to update
filters; see [Work](work.md#see-where-everything-stands)).

**Work list output** from `lf work ls --json` depends on repository context:

- **Inside a Git checkout without `--all`:** returns an array of repository
  inventory rows carrying saved planning in `task`, the local execution reading
  in `execution` (the same Work entry as in `lf machine state --json`), the
  row's canonical state word in `lifecycle` (`waiting`, `working`, `stopped`,
  `idle`, or `unstarted` for open local Work; `done` or `abandoned` for closed
  Work; matching `--state`), the last published PR in `pr`, and any local hold
  in `held`. A claim on another Machine appears in `runs_on`; its execution is
  unobserved here, so `lifecycle` is `null` for that open Work and it does not
  match a local `--state` filter. Closed pages wrap the same rows in
  `{ "tasks": […], "next": … }`.
- **Outside Git or with `--all`:** returns the saved `My Work` planning tree as
  `WorkList` (`{ "works": […], "routes": {…}, "revisions": {…} }`, matching
  server `work.ls`) and rejects search and inventory filters (`--named`,
  `--attended`, `--state`, `--project`, `--closed`, query). `routes` maps each
  Work ID to the Machine ID that would handle `lf attend`. Work with an
  unresolved route stays in `works` without an entry in `routes`.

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

For recorded Sessions, `workspace` describes the closest live Workspace
containing `cwd`. Moving a Workspace can change `workspace.task_id` while
the Session keeps its recorded `work`. Repository and Wave primaries keep
`workspace.task_id` null. Outside a registered Workspace, `worktree` can
still name a Git checkout. If the directory disappears, `lf session show`
names the missing directory and live Sessions show `checkout missing`.

`lf session transcript <id> --subscribe --json` streams replacement pages.
Clients reading the same conversation share its cached tail. Each page holds
up to 64 items and 256 KiB. For paging, text chunks, and the JSON contract, see
[Live bounded transcripts](telemetry.md#live-bounded-transcripts).

One-shot helper for custom hosts (it works without macOS or Desktop):

```bash
lf --work LOO-12 open --link --json       # target, fallback command, and route
```

**Program Status (OSC 7501).** Programs running inside a Session's terminal
can emit Rex's Program Status escape sequence, for example when waiting on a
prompt:

```bash
printf '\033]7501;state=blocked:kind=question:msg=%s\033\\' \
  "$(printf 'Approve migration?' | base64)"
```

The Session's terminal records reports even when no viewer is attached.
In `lf session ls --json`, look for the question in `program_status.records`.
A `blocked` record makes `availability` read `"available"` even if another
record says `working`. For interactive Sessions, `idle` also makes the Session
available, as does `done` when no record says `working`. A shell prompt or
exit clears `blocked`, `working`, and `idle`. Typing dismisses `done` and `error`.

- When a live interactive Session reports `blocked`, **Desktop** shows
  **Waiting in terminal** with **Open TUI** in Chat. In TUI, **Insert** is
  disabled with the hint **Answer the terminal prompt first**. Other states
  have no banner. A standalone Shell pane has no Session to update.
- **Mobile** displays no Program Status reports. On both platforms, Work
  rows reflect Run state.

## Reference

Full flags: [`lf open`](lf-reference.md#lf-open),
[`lf page`](lf-reference.md#lf-page).

Next: [Telemetry](telemetry.md): cost, context budgets, transcripts, and
health checks.
