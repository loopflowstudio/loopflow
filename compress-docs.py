from pathlib import Path
def splice(start,end,new):
    global s
    a=s.index(start)
    s=s[:a]+new+s[s.index(end,a):]
p=Path('docs/surfaces.md')
s=p.read_text().replace('Review skills compile self-contained HTML pages','Review skills compile HTML pages')
splice('| Where you work | `lf page show`', '| Headless Graph step', '''| Where you work | How the page opens | How to reply |
|---|---|---|
| Browser beside Rex or any terminal | `lf page show` opens and prints `http://127.0.0.1:<port>/<token>/f/<path>` | `⌘↩` uploads marked screenshots and calls `steer.send` through `lf server`. The dock shows the delivery result. |
| Loopflow Desktop or Mobile | Open a card in **Chat** or a full page in **Companion → Review** | Send your next Chat message to include card answers, full-page notes, and marked screenshots. |
''')
splice('- **Visual and element marks.', '- **Focus panels,', '''- **Mark a screenshot.** Click to drop a pin or drag to draw a box. On touch
  screens, tap to pin and drag to scroll.
- **Mark HTML.** Click **Mark** beside **Comments** or press `M` outside an
  input. Hover to outline an element, then click it or drag across a region.
  Press `Esc` to exit Mark mode.
- **Save a mark.** Choose **Incorporate**, **Like**, **Iterate**, or **Cut**,
  write a note, or do both. `Esc` cancels the editor. Each saved mark keeps
  its number across edits, deletions, and sends within the same page build.
  Use **Comments** to jump to a mark, edit it, or delete it.

  Each marked screenshot adds one numbered PNG to the reply (up to 2048 px
  on the long edge). Its path precedes the notes. HTML marks identify the
  element by selector and, when available, `data-region`.

  ```text
  .lf/scratch/attachments/chat-dark-marked-a1b2c3d4.png

  (1) `.lf/scratch/ship-review.html` #1 [Iterate] `screenshots/chat-dark.png` box x 0.12–0.48 y 0.3–0.55 — gutter too tight (2) `.lf/scratch/ship-review.html` #2 [Cut] `data-region="sidebar"` (`#sidebar`)
  ```

  Desktop and Mobile show pending PNGs above the Chat composer. Delete the
  last mark on a screenshot to remove its chip. Send saves the images in the
  Session checkout. If saving fails, Chat keeps your draft and marks.
''')
p.write_text(s)
p=Path('docs/orchestration.md')
s=p.read_text().replace('compile it into a self-contained page with `lf page build`.','compile it with `lf page build`. Keep referenced screenshots alongside the page.')
splice('- `<img src="screenshots/…">`:', '- `data-choice`,', '''- `<img src="screenshots/…">` embeds a PNG or JPEG under `.lf/scratch/`
  (up to 16 MiB, relative to the page). The compiler sets the dimensions and
  records the source, path, SHA-256, dimensions, and MIME type in `#lf-page`.
  The stylesheet scales the image to fit. If you replace a capture, rebuild
  the page. Loopback and the apps refuse changed or missing images.
- `data-region="<name>"` labels an element and its descendants. Marking one
  includes the nearest region name alongside the CSS selector in the reply.
''')
p.write_text(s)
p=Path('docs/security.md')
s=p.read_text()
splice('  rebinding) and looks up', '- **Local-socket and peer-only operations:', '''  rebinding) and looks up the token in constant time. WebSocket upgrades and
  uploads also require `Origin: http://127.0.0.1:<port>`. Failed admission
  returns an empty `404` without CORS headers.
- **Page isolation.** Open only trusted pages with `lf page show`. Anyone with
  the URL can use the grant until eviction or server restart. Pages connect
  only to their own origin. The server blocks framing and form submissions
  and sends `Referrer-Policy: no-referrer` and `Cache-Control: no-store`.
  - `GET /<token>/f/<path>` serves the original document and the PNG/JPEG
    captures listed in its `#lf-page` stamp under `.lf/scratch/`. The server
    checks canonical paths, opens with `O_NOFOLLOW`, and verifies SHA-256 on
    each read. Changed files and unstamped siblings return `404`.
  - `POST /<token>/attachments` requires a steer grant and a document inside
    the stamped checkout. The server checks PNG/JPEG content types and file
    signatures, limits uploads to 20 MiB each and 64 saves per grant, and
    creates new files exclusively under `<checkout>/.lf/scratch/attachments/`
    with symlink checks. Page scripts can exercise this grant directly.
  - The WebSocket at `/<token>/machine` permits only the stamped dock steer
    target and declared `data-lf` operations (`work.create` without `run`,
    `work.update`, `steer.send`, `memory.*`). Other requests, including reads,
    subscriptions, and WebSocket upload tickets, return `invalid`. Unstamped
    HTML receives no operations or upload access.
- **Native review.** Inline Chat cards render only the stamp's `controls` as
  plain text. Full pages in Desktop and Mobile block network requests and
  require native confirmation for `data-lf` operations. The bridge verifies
  stamped scratch paths and SHA-256 before returning capture bytes. Marked
  PNGs stay in memory until Chat saves them as Session attachments on send.
''')
p.write_text(s)
for name in ['rust/loopflow/src/lf/mod.rs','rust/loopflow/src/lf/commands/page/build.rs']:
    p=Path(name)
    p.write_text(p.read_text().replace('into a self-contained page','into an HTML review page').replace('into self-contained HTML review pages','into HTML review pages'))
