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
- **Mark a screenshot.** Click to drop a pin or drag to draw a box. On touch
  screens, tap to pin and drag to scroll.
- **Mark HTML.** Click **Mark** beside **Comments** or press `M` outside an
  input. Hover to outline an element, then click it or drag across a region.
  Press `Esc` to exit Mark mode.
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
Hand-written pages open without a dock or access to sibling files. A tag like
`<img src="shot.png">` can trigger **Files beside this page did not load**
in **Companion → Review**, retained pages and Mobile Chat/Files sheets.
Embed styles and scripts directly and use `data:` URIs for images. Reload the
self-contained page to clear the notice. For PNG and JPEG captures under
`.lf/scratch/`, `lf page build` can stamp them for display in live Review.

Review detects failed relative image and script loads, even after the page
opens. At `DOMContentLoaded` it also checks stylesheets, frames, objects and
audio or video sources. CSS `url(...)` references and blocked network URLs
(including `//`) never trigger the notice. In a browser, `lf page show`
serves hand-written HTML unchanged. Unstamped sibling files return `404`.

Passing a raw `*.page.html` source to `lf page show` exits with the
`lf page build` command instead of serving uncompiled tags. When a Task's PR
merges, Loopflow [retains the HTML and inlines verified stamped captures
within the retention budgets](work.md#review-pages-and-landed-work) for
**Companion → Review** and `lf work review`. Embed images as `data:` URIs
in hand-written pages to keep them visible after merge. Compiled pages report
unavailable stamped captures inline.
