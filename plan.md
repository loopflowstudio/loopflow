# Mark up what you see on a review page

Task 092086. Additive series; this plan details the keystone and names the follow-ups.

## The experience

A review page shows six Desktop screenshots. You drag a box around the composer in
the third one, pick **Iterate**, type "gutter too tight". You click once on a stray
icon in the fifth: a pin, **Cut**, no words. ⌘↩. The agent receives two numbered
notes and two PNGs with those same numbers drawn on them, and opens the PNGs
before it touches code. Nobody wrote "the thing on the left, under the header".

## Observations (read from code at c54dfe0b)

- **Screenshots embedded in pages do not load in most hosts today.** Pages write
  `<img src="screenshots/x.png">` (ship-review does, per `.lf/skills/ship-review.md`).
  The loopback server answers only the granted page file (`handle_file`:
  `path != grant.path` → 404). Mobile loads `loadHTMLString(html, baseURL: nil)`.
  Desktop passes a file base only for the local Machine; whether WebKit then reads
  the sibling file is unverified. Nothing in `lf page build` knows about `<img>`.
- Inlining as `data:` is closed: Desktop and Mobile read the page through a text
  read capped at 1,000,000 bytes (`MAX_FILE_BYTES`); one 2880×1800 capture is
  ~880 KB before base64. The same read already returns binary files as base64 up
  to 16 MiB (`TaskFileSnapshot.data`).
- The reply is one line by construction: `formatReplyMessage` and
  `ReviewComment.message` both flatten every item with `oneLine` and join
  `(1) … (2) …`. Desktop treats page items as opaque reference strings.
- Images already travel to agents as a file path in the message:
  `ChatAttachment.image(path:)` → `wire` is the path, saved under
  `.lf/scratch/attachments/` by `session.image.save` (`ops/session/image.rs`).
- A page grant allows a steer to its one stamped target with any body
  (`page_grant::declared`), and memory writes only into its own `directory`.
- No earlier annotation attempt exists (no `annot*` files, no `data-region` use).

## What to build (keystone): marks on images, end to end

**1. Images are part of the page.** `lf page build` resolves every `<img src>`:
the file must sit under `.lf/scratch/`, be PNG or JPEG, ≤ 16 MiB — otherwise the
build fails naming element and line, like the other checks. It writes `width` and
`height` onto the tag and lists the image in the stamp. Each host then serves
exactly those files:

- Loopback: the grant covers the page plus its stamped images, each checked
  against its digest as the page is. The relative URL already resolves to
  `/<token>/f/<dir>/screenshots/x.png`; no rewriting.
- Desktop and Mobile: the runtime asks the host for each stamped image over the
  existing `loopflow` message handler and swaps in a blob URL. The host answers
  with the existing workspace file read. Same path local and remote.

**2. Marking.** Images are always markable; no mode. Drag draws a box, a click
(or a tap) drops a pin. The existing note editor opens beside it with four tag
buttons — Incorporate, Like, Iterate, Cut — above the text field. A tag alone is
a complete note. The mark shows its number on the image; hover shows the note;
it appears in the sidebar and dock like any other note, and jump/remove work.

**3. Sending.** At send time the runtime draws each marked image onto a canvas
with its numbered boxes and pins and encodes a PNG (long edge capped at 2048 px,
stroke scaled to match).

- Loopback: save each PNG, then steer. The message ends with the saved paths.
- Desktop and Mobile: the PNG rides into the composer as an ordinary image
  attachment — you see the marked-up copy as a chip before sending — and goes
  out through the image path the composer already has.
- Clipboard (no server): text only; the dock says the marked-up images were not
  attached and names `lf page show <page>`.

## Data structures

A mark is one more entry in `state.notes`, so persistence, sync, clear-after-send
and the sidebar need no second mechanism.

```js
{ id, kind: "mark",
  n: 3,                                   // page-stable; never renumbered or reused
  target: { image: "screenshots/x.png" }, // follow-up adds { selector, region, label }
  rect: { x, y, w, h },                   // 0..1 of the target's box; w = h = 0 is a pin
  tag: null | "incorporate" | "like" | "iterate" | "cut",
  text: "" }
```

`n` is separate from the reply's `(1) (2)` position on purpose: that position
shifts when other pages or line notes share the composer; the number drawn on the
PNG must not.

Reply item, inside the existing one-line carrier:

```
`.lf/scratch/explore.html` #3 [Iterate] `screenshots/x.png` box x 0.12–0.48 y 0.30–0.55 — gutter too tight
`.lf/scratch/explore.html` #4 [Cut] `screenshots/y.png` pin x 0.71 y 0.20
… marked-up `screenshots/x.png`: /abs/checkout/.lf/scratch/attachments/x-marked-1a2b3c4d.png
```

Stamp gains `images: [{ src, sha256, width, height }]` (`PageActions` in
`server/page_grant.rs`, required key, no default).

Wire, revision 40 — one write, sharing `save_in` with `session.image.save`:

```rust
#[serde(rename = "scratch.image.save")]
ScratchImageSave { directory: PathBuf, name: String, content_base64: ImageBase64 }
// → SessionImageSaved { path /* absolute */, byte_count }
```

Granted to a page only when `directory` equals the grant's directory. The server
picks the filename.

## Key functions

- `page/images.rs` (new): `resolve_images(doc, scratch_root) -> Result<Vec<PageImage>>`.
- `loopback::handle_file`: accept `grant.path` or a member of `grant.images`.
- `page_grant::declared`: allow `ScratchImageSave` for the grant's directory.
- `runtime.js`: `wireImageMarks()`, `renderMarks()`, `compositeImage(src, marks) -> Promise<Blob>`,
  a `mark` branch in `queueEntries()`, tag buttons in `buildNoteEditor`.
- Bridge messages, both WebKit hosts: `{type:"image", src}` → base64 bytes;
  `{type:"composites", build_id, images:[{src, name, content_base64}]}` sent with
  each `sync` that changes marks on an image, replacing that image's entry.
- `ReviewComments`: holds pending composites per page beside `pageStates`;
  `SessionChatModel.submit` drains them through its `AttachImage` before `insert`.

## Constraints

- No new dependency in the page runtime; canvas and pointer events only.
- The grant never widens past files the build digested. An image replaced after
  build 404s until rebuilt, as the page does.
- The composite must land on the Machine whose agent will read it; the message
  carries an absolute path because a Wave's agent may not share the page's cwd.
- Desktop's existing `directory` override for remote pages must not redirect an
  image save to the local Machine (not reached in the keystone: Desktop saves
  through the composer).
- Page overlay follows `DESIGN.md` Core Don'ts: no pills, no accent bars, no
  pulsing; a mark is a 1.5 px accent outline and a small numbered square.

## Demo

`lf page build .lf/scratch/marks-demo.page.html && lf page show .lf/scratch/marks-demo.html`
on a page with two real captures from `scripts/loopflow-dev.py screenshots`,
steering a live Session. Box one, pin the other, ⌘↩. The Session's next turn
shows it reading `…-marked-….png` and answering by number. Then the same page in
Desktop: the chips appear in the composer.

## How to verify (headless)

- `cargo test -p loopflow --test page_tests` — build fails on a missing or
  outside-scratch `<img>`; stamp lists digest and size.
- Loopback: `curl` the stamped image URL from `lf page show --print` → 200
  `image/png`; an unstamped sibling → 404; a `scratch.image.save` for another
  directory over the page socket → refused.
- `cargo test -p loopflow-execution --lib ops::session::image::` covers the shared save.
- Swift: `ReviewComments` test — composites drain into attachments once, and a
  rebuilt `build_id` drops them with the stale state.
- Browser pass per `.lf/qa/review-pages.md`: composite numbers equal message numbers.

Before/after to record during QA: hosts in which an embedded capture renders
(loopback browser, local Desktop, remote Desktop, Mobile).

## Delete — do not maintain

- Inline `style="max-width:100%;height:auto;"` on page images: `base.css` owns
  image sizing once the build owns `<img>`.
- "embed or link" in `.lf/skills/ship-review.md` → embed; a link was the workaround.
- Nothing else found to remove. Survives untouched: prose and line notes, the
  one-line reply carrier, `session.image.save`.

## Slices, riskiest first

1. Images render in all four hosts (build check, stamp, grant, bridge fetch).
   Risk: a tainted canvas if any host hands the runtime a cross-origin image.
2. Marks on images, composite, loopback save + steer.
3. Desktop and Mobile: composites into the composer.
4. `lf help page` text, ship-review skill line, DTO fixture for the new op,
   `release/unreleased/` note.

## Follow-ups (intent only)

- **Element marks.** A Mark mode (`M`, Esc leaves) so clicks stop meaning
  text-selection: hover outlines an element, click marks it, drag resolves to the
  smallest element containing the box. Target gains `{ selector, region, label }`,
  with `data-region` as the authored, rebuild-stable name. Runtime-only; no wire
  or Swift change. No picture needed: the agent wrote the HTML and can find a selector.
- **Rounds.** An authored `<lf-mark n="3" on="…" state="resolved|open">what changed</lf-mark>`
  draws the earlier mark on the new page so a reply can reopen it by number.
- **A picture of marked HTML** from the host's own WebKit snapshot (Desktop, Mobile).
- **Full-resolution crops per mark**, if 2048 px loses detail agents need.

## Visual Intent

- **Chrome budget.** No new Swift chrome. The page gains no toolbar; tags live
  inside the existing note editor. Composer height unchanged — composites use the
  existing attachment row.
- **Hierarchy.** The screenshot dominates; marks are outline plus number and
  recede until hovered. Tag buttons sit at Control weight under the note text's
  Content weight.
- **Surfaces and themes.** Reuses the composer's image attachment chip. Mark
  outline uses the page's `--lf-accent-ink`; no green, no fill at rest.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`
  for the composer with a composite attached, inspected in Loopflow Dark,
  Loopflow Light and Terracotta; browser captures of a marked page in light and dark.

## Placement

Wave `flow`, under LOO-1270, as filed.
