# Visual region and element markup on review pages

Task `092086`. Single cohesive change across `lf page build`, loopback HTTP, the shared page runtime, Loopflow Desktop, and Loopflow Mobile — zero protocol revision bump and zero SQLite migration.

## Outcome & demo

A compiled review page renders embedded `.lf/scratch/` PNG/JPEG captures on every host (loopback browser, local Desktop, remote Desktop, Mobile) and lets a reviewer mark either:

1. **Images directly (no mode):** drag a marquee box or click/tap a pin on any embedded screenshot, pick an optional tag (**Incorporate**, **Like**, **Iterate**, **Cut**), and optionally add prose. A tag alone is a complete note. A mark exists once its editor saves with a tag or text; cancelling discards it and takes no number.
2. **HTML elements (`M` / Mark toggle):** toggle Mark mode on, hover to outline any element in `main.lf-page`, click to mark the element or drag a box over a region, and attach the same tag/note.

On send (`⌘↩` in browser loopback, Send in Desktop/Mobile Chat), the agent receives:
- Numbered review items in the existing one-line reply carrier keyed by page-stable `#N`, optional `[Tag]`, target (`screenshots/x.png` box/pin normalized coordinates or `data-region` + CSS selector), and text.
- One annotated composite PNG per marked image (with the same `#N` boxes/pins drawn onto the capture, long edge ≤ 2048 px), saved in `.lf/scratch/attachments/` as `<src stem>-marked-<suffix>.png` and attached as image paths. Every host sends the same message shape, the one `ChatDraft.wire` already produces: each saved path on its own paragraph, a blank line, then the one-line numbered items (loopback saves through `POST /<token>/attachments`; Desktop/Mobile through the composer's attachment chip row and `AttachImage`).

### Concrete headless acceptance check

```bash
# 1. Build & loopback image + attachment + steer proof (Rust integration suite)
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test integration page_tests:: < /dev/null

# 2. Shared image-save validation & symlink-safety proof
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::session::image:: < /dev/null

# 3. Swift bridge, composite drain, and stale-build drop proof
swift test --package-path swift --filter "ChatPageCardTests|WorkCompanionTests"
```

### Interactive end-to-end demo

```bash
# Build a page embedding two real captures from `scripts/loopflow-dev.py screenshots`
lf page build .lf/scratch/marks-demo.page.html && lf page show .lf/scratch/marks-demo.html
```

1. **Browser loopback:** drag a box on capture 1 (**Iterate**, `"gutter too tight"`), click a pin on capture 2 (**Cut**, no text), press `M` and click a `data-region` heading (**Like**), press `⌘↩`. Both `…-marked-….png` files land in `.lf/scratch/attachments/`, their absolute paths lead the steer as their own paragraphs, and the steered Session opens the PNGs and answers by `#1`/`#2`/`#3`.
2. **Loopflow Desktop (local & remote):** open the same page in **Companion → Review**, draw a box on a screenshot — the marked-up PNG appears immediately as a chip in the Chat composer's existing attachment row, and sending attaches the saved PNG path ahead of the numbered notes.

## Noun inventory

Judged against the workflows people actually run (reviewing screenshots + HTML mockups in browser, Desktop, and Mobile, then steering an agent without rewriting visual locations in prose):

| Noun | Status | Decision & rationale |
|---|---|---|
| `StampedImage` (`stamp.images[]`) | **survives** | Distinct contract between `lf page build` and all hosts: `{ src, path, sha256, width, height, mime }` authorizes exact `.lf/scratch/` PNG/JPEG bytes and lets hosts serve them without widening grants or parsing HTML at request time. |
| `mark` note (`state.notes[]`, `kind: "mark"`) | **collapsed** into existing `state.notes` | Reuses persistence, `ready`/`sync`, clear-after-send, hover cards, sidebar, and dock chips instead of creating a parallel annotation store. Holds `{ id, kind: "mark", n, target, rect, tag, text }`; `n` is page-stable and never reused so numbers drawn on PNGs never drift from text items. |
| Tag (`incorporate` \| `like` \| `iterate` \| `cut`) | **collapsed** into `mark.tag` | Optional field on mark notes only (narrowed from prose/line notes to keep diff review quiet). A tag alone without text is a valid note. |
| `Mark` mode (`M` / toggle button) | **survives** | Distinct interaction boundary needed so clicking/dragging HTML elements does not collide with text selection, buttons, or `data-show` panels. Images stay directly markable without entering Mark mode. |
| `POST /<token>/attachments` | **survives** | Distinct loopback-only binary upload endpoint replacing the earlier `scratch.image.save` WebSocket op proposal (see below). |
| `scratch.image.save` (wire op / revision 40) | **deleted** (never added) | **Failed probe:** `service.rs:1034` kills any control WebSocket frame `> MAX_MESSAGE` (1 MiB) and `service.rs:761` / `loopback.rs:355` forbid `Attach` upload tickets on `Admission::Page`. A 2048 px composite PNG easily exceeds 1 MiB in base64. Desktop and Mobile already use `ChatImagePayload.save(in:)` and `session.image.save` (revision 39); only loopback needed a save path, which HTTP `POST /<token>/attachments` handles with raw PNG bytes and zero protocol bump. |
| `PageComposite` | **survives**, stored with the page's state | In-memory pending PNG per `src`, held in the same per-`PageKey(path, buildID)` record as the page's opaque state, so the existing `pageReady` / `syncPage` eviction drops it with the items it illustrates. Editing marks never writes orphan files; `submit` saves once through `AttachImage`. |
| `{ type: "image" }` bridge message | **survives** | Fetches stamped image bytes as base64 on the existing `loopflow` handler (checked against `#lf-page` stamp + SHA-256) so `runtime.js` creates untainted `blob:` URLs. |
| `{ type: "composites" }` bridge message | **collapsed** into `sync` | A page's pending reply is one thing: its items and the pictures they number. `sync` carries `composites` beside `state` and `items`, so Swift never holds `#3` in text without `#3` in the PNG, and no third eviction path exists. `data-question` inputs post `sync` on every keystroke (`runtime.js` `wireControls`), so the key is present only when image marks changed since the last post; absent means unchanged, `[]` means none. |
| `data:` inlining of images at build | **deleted** (considered) | Would make the page self-contained and remove `StampedImage`, loopback image serving, and the `image` bridge. Fails on a real limit: Desktop and Mobile read the page through a workspace file read capped at `MAX_FILE_BYTES` (1,000,000 bytes of text, `ops/task/snapshot.rs`), and one Retina capture exceeds it once base64-encoded. |
| `<lf-mark>` multi-round tag | **deleted** (deferred) | Speculative authored tag schema; round-2 pages already rebuild cleanly (dropping stale `build_id` marks) and reference `#N` in prose. Revisit after real multi-round review usage shows what carry-forward needs. |
| WebKit HTML-element snapshot rasterizer | **deleted** (deferred) | Agents author the HTML and locate `data-region` / CSS selectors directly; rasterizing arbitrary DOM elements needs a host-only snapshot path (unavailable in plain browsers without third-party libs). |
| Separate Markdown reply carrier | **collapsed** into existing one-line carrier | `formatReplyMessage` and `ReviewComment.message` flatten every item to one line so page items and code-line notes share one grammar (`SessionChatModel.submit` is the only caller of `ReviewComments.insert`; nothing inserts into a PTY today); structure lives inside each item (`#3 [Iterate] \`screenshots/x.png\` box x 0.12–0.48 y 0.30–0.55 — …`). |

Migration-only pieces: **none** (no SQLite schema change, no wire protocol revision bump, no new checkout ignore paths).

## Source of truth & affected surfaces

### Canonical records & pipelines

1. **Image manifest (`#lf-page` JSON stamp → `PageActions.images`):**
   - Authoritative producer: `rust/loopflow/src/lf/commands/page/images.rs` (called during `lf page build` after `components::expand` and `map::expand_and_check_panels`, before `diff` expansion so source line numbers match and `<pre>`/`<code>`/`<template>` are skipped by `html::tags`).
   - Validates every `<img src>` (non-`data:`): rejects `http://`, `https://`, `file://`, `//`, absolute paths, missing files, symlinks escaping `.lf/scratch/`, files outside `<repo_root>/.lf/scratch/`, files `> MAX_BINARY_DATA_BYTES` (16 MiB), and non-PNG/JPEG bytes. Parses width/height directly from PNG IHDR / JPEG SOF headers (zero new crates), writes `width`, `height`, and `data-lf-src` onto `<img>`, and records `{ src, path, sha256, width, height, mime }` in `stamp.images`.
   - `PageActions.images` uses `#[serde(default)]` on deserialization (matching `PageActions.operations`) so previously compiled `.html` files without `images` keep opening; `lf page build` always emits `"images": [...]`.
   - `ReviewPage.read` (`ChatPageCard`) ignores unknown keys (`images`) and keeps its 256 KiB inline-card bound; a separate `ReviewPage.stampedImages(in:)` helper reads `stamp.images` for full WebKit hosts regardless of `controls` or file size.

2. **Image serving (all four hosts):**
   - **Loopback browser (`rust/loopflow/src/server/loopback.rs`):** `Handle::url` resolves each `StampedImage` under `<directory>/.lf/scratch/`, canonicalizes, checks digest, and stores `images: Vec<GrantedImage>` (`path`, `digest`, `content_type`) on `PageGrant`. `handle_file` serves `grant.path` OR a matching `GrantedImage` (re-checking SHA-256 on every read → `404` if modified after build). Same-origin HTTP guarantees an untainted `<canvas>`.
   - **Desktop local & remote (`swift/LoopflowMac/Views/TaskHTMLView.swift`, `WorkReviewView.swift`):** `TaskHTMLBridge` receives `stampedImages` and `readImage: { query.workspaceFile(files.workspace, machine: files.machine, path: $0) }`. Shared `ReviewPageBridge.handleImage` verifies `src` is stamped, `path` is under `.lf/scratch/` with no `..`, `snapshot.state == .binary`, and `CryptoKit.SHA256(data) == entry.sha256`. `runtime.js` swaps every stamped `<img>` to a same-origin `blob:` URL (and draws composites from that `blob:` URL), eliminating any `file://` canvas-taint hazard on local Desktop and fixing broken images on remote Desktop.
   - **Mobile (`swift/LoopflowiOS/MobileReviewPage.swift`, `TaskWorkspaceView.swift`):** Both call sites (`CompanionPages` and `TaskFileView`) pass `readImage` (`query.workspaceFile` / `client.file`) to `MobileReviewPage`, which calls the same shared `ReviewPageBridge.handleImage`. `ServerLink` already redeems `.bulk` tickets for binary snapshots `> 1 MiB` up to `MAX_BINARY_DATA_BYTES` (16 MiB).

3. **Annotation state & composite delivery:**
   - **Page runtime (`rust/loopflow-definitions/src/builtins/page/runtime.js`, `base.css`):**
     - A mark joins `state.notes` when its editor saves with a tag or text; Save stays disabled until one is set, and cancel or `Esc` discards the pending shape without taking a number.
     - `state.notes` adds `kind: "mark"` entries with monotonically increasing `state.nextMarkNumber` (or `max(existing) + 1` persisted as `nextMark` in `state` so deleting `#3` never reuses `3`).
     - Image marks: pointer drag (`>= 6px`) creates a normalized `rect` box (`0..1`); click/tap (`< 6px`) creates a pin (`w: 0, h: 0`). On touch (`pointerType === "touch"`), tap drops a pin while drag scrolls natively.
     - Element marks: `M` (outside inputs) or top-right **Mark** toggle enters Mark mode (`Esc` exits). Hover outlines elements inside `main.lf-page` (excluding `.lf-*` chrome and images); click marks `{ selector, region, label }` (`data-region` from element or nearest ancestor, concise CSS selector, truncated text/aria label, `rect: { x: 0, y: 0, w: 1, h: 1 }`); drag resolves to the smallest containing element in `main.lf-page` with normalized `rect`.
     - Composite rendering: `<canvas>` capped at 2048 px long edge, double-stroked outlines (1 px white halo + burgundy `#8b1e2d` stroke scaled with canvas size) and numbered `#N` square badges (white tabular numerals on `#8b1e2d` with 1 px white outline) so marks stay legible over both dark and light captures.
   - **Loopback save & steer (`loopback.rs`, `ops/session/image.rs`, `runtime.js`):**
     - Expose `pub fn save_bytes_in(checkout: &Path, name: &str, bytes: &[u8]) -> Result<SessionImageSaved>` in `rust/loopflow-execution/src/ops/session/image.rs` (shared with `session.image.save`, preserving `session.image.save`'s repo-relative return path).
     - `loopback.rs` accepts `POST /<token>/attachments?name=<stem>` with raw `image/png` or `image/jpeg` body (`<= 20 MiB`), writes into `grant.actions.directory/.lf/scratch/attachments/` via `save_bytes_in`, and returns JSON `{ path /* absolute */, byte_count }`.
     - On `⌘↩`, `runtime.js` renders one composite PNG per image that has marks, `POST`s each to `/<token>/attachments?name=<src stem>-marked`, and sends `steer.send` with the saved absolute paths first (one paragraph each), a blank line, then the one-line items — the shape `ChatDraft.wire` gives Desktop and Mobile. If any upload fails, the steer does not send, drafts stay intact, and the dock shows the error.
   - **Clipboard / offline (`file://` or disconnected server):**
     - Copies the text items only; dock status states `"Copied reply (marked-up images not attached — run lf page show <path>)"`.
   - **Desktop & Mobile composer (`ReviewComments.swift`, `ReviewPageBridge.swift`, `SessionChatModel.swift`, `ChatComposerView.swift`, `ChatComposerInputMac.swift`, `ChatComposerInputIOS.swift`):**
     - When image marks changed since the last post, `saveState` renders the composites first and posts them on the same `sync`: `{ type: "sync", build_id, state, items, composites: [{ src, name, content_base64 }] }` (`[]` when the last image mark is removed; key absent when image marks are unchanged).
     - `ReviewComments.syncPage(path:buildID:state:items:composites:)` stores composites in the same `PageKey` record as `state` (`nil` keeps what it holds) and exposes `composites` across pages. `ChatComposerView.composerAnnex` renders them in the existing horizontal `attachments` row using `ChatAttachmentChip`.
     - `SessionChatModel.submit(delivery:including:attachImage:using:)` saves all `comments.composites` through `attachImage` (local `ChatImagePayload.save(in:)` or remote `session.image.save`) *before* clearing `comments` or `composerDraft`, appends the saved `.image(path:, byteCount:)` entries to `draft.attachments`, then calls `comments.insert` and sends.
     - Desktop's existing `localDirectoryOverride` for remote pages is never invoked for image saves because Desktop saves through `SessionChatActions.attachImage` (which already routes local vs remote Session checkouts).

### Absent & error states

| Condition | Behavior |
|---|---|
| `<img>` missing, outside `.lf/scratch/`, `> 16 MiB`, remote URL, or non-PNG/JPEG | `lf page build` fails naming `<img ...>` and source line. |
| Image edited/deleted on disk after `lf page build` | Loopback returns `404`; Desktop/Mobile bridge returns `{ error: "Image changed since build — rebuild with lf page build" }`; page shows quiet inline notice on the image container rather than silently drawing stale marks. |
| Unstamped HTML opened via `lf page show` | `grant.actions == None`: zero WebSocket ops, `POST /<token>/attachments` returns `404`, only `grant.path` served on `GET`. |
| `SessionChatModel.submit` when `attachImage == nil` or remote Machine waking/unreachable | `submit` sets `model.imageError`, aborts before `comments.insert`, and preserves draft, notes, and pending composites. |
| Page rebuilt (`build_id` changes) while Desktop/Mobile holds old marks/composites | `pageReady` / `syncPage` evict stale `PageKey` entries for `path`; items, state, and composites leave together because they share the record. |
| Unconnected / `file://` page | Text reply copies to clipboard; dock explicitly notes images were not attached and names `lf page show <path>`. |

## Boundaries & security

- **Limits:**
  - Embedded source image at build & read: `<= 16 MiB` (`MAX_BINARY_DATA_BYTES`, guaranteeing `workspace.file.read` fits in `TaskFileSnapshot.data` and `MAX_BULK = 32 MiB`).
  - Composite PNG rendered by runtime: long edge `<= 2048 px`; upload cap `<= 20 MiB` (`ops::session::image::MAX_BYTES` on loopback, `ChatImagePayload.remoteByteLimit` on remote Desktop/Mobile, `25 MiB` on local Desktop).
  - Loopback `POST /<token>/attachments` body read via `http_body_util::Limited` (`20 MiB`) so oversized bodies cannot buffer unbounded memory; per-grant upload cap of 64 saves prevents runaway loops.
- **Security invariants:**
  - **Loopback `GET /<token>/f/<path>`:** widens *only* to canonical paths explicitly digested in `#lf-page` `images` under `<directory>/.lf/scratch/`, verified against their SHA-256 digest on every read (`O_NOFOLLOW`, `no-store`, `nosniff`, `no-referrer`). Sibling unstamped files still return `404`.
  - **Loopback `POST /<token>/attachments`:** enforces `Host == 127.0.0.1:<port>`, `Origin == http://127.0.0.1:<port>`, valid 32-byte constant-time `<token>`, `grant.actions.steer.is_some()`, `Content-Type` in `{image/png, image/jpeg}`, and magic-byte validation + symlink-checked `O_CREAT | O_EXCL` writes strictly inside `grant.actions.directory/.lf/scratch/attachments/`. Client cannot pass a `directory`. Unauthorized/bad-origin requests return empty `404` with no CORS headers.
  - **WebKit `image` bridge:** Swift refuses any `src` not present in the HTML's `#lf-page` `images` stamp, rejects non-`.lf/scratch/` or `..` paths, and verifies SHA-256 of returned bytes before handing base64 to JS.
  - **Checkout ignore boundary:** Reuses `.lf/scratch/` and `.lf/scratch/attachments/` (already excluded by `git::scratch::exclude` and covered by `scratch_exclusion_applies_to_plain_git_worktrees_and_keeps_project_scratch`). No new checkout path is claimed or ignored.
- **Security review:** Run `lf security-review` on the branch diff before publishing because loopback HTTP gains a write endpoint (`POST /<token>/attachments`) and widened file serving (`grant.images`), and WebKit gains a new host-read bridge message (`{ type: "image" }`). (No changes to Modal/Daytona credential forwarding, telemetry, mobile/Tailscale auth, or install/release publishing.)

## What goes

- **Deleted / retired:**
  - Inline `style="max-width:100%;height:auto;"` patterns on review page images: `base.css` owns responsive image sizing (`main.lf-page img { max-width: 100%; height: auto; display: block; }`).
  - `"embed or link"` wording in `.lf/skills/ship-review.md` → `"embed"` (linking was the workaround for broken embedded screenshots).
  - Unimplemented `scratch.image.save` wire op proposal from the earlier draft (never added).
- **Explicitly excluded (follow-ups only if real use calls for them):**
  - `<lf-mark>` authored multi-round carry-forward tag.
  - Native WebKit DOM-element rasterization for HTML element marks.
  - Full-resolution per-mark crops (revisit only if 2048 px loses detail agents need).
  - Tags on prose or code-line notes (narrowed to visual/element marks only; reversible in one `buildNoteEditor` flag).
- **Untouched:** prose and line notes, one-line reply carrier, `session.image.save`, wire protocol revision 39, `ChatPageCard` inline controls, SQLite schema.

## Visual Intent

- **Chrome budget.** Zero new Swift chrome. Desktop and Mobile keep the measured `WindowHeader`, single `PaneHeader`, and resting `72–76 pt` two-row composer — pending composite PNGs render inside the composer's existing attachment chip row (`ChatAttachmentChip`). Inside the HTML page, no toolbar is added; the single quiet **Mark** toggle sits beside the existing top-right **Comments** button, and the four tag buttons live inside the existing floating note editor for marks only.
- **Hierarchy.** The embedded screenshot dominates; marks recede to crisp `1.5 px` `--lf-accent-ink` outlines (no resting fill) and compact `18×18 px` numbered squares until hovered. Inside the mark editor, tag buttons sit at `12 px` Control weight below the `13 px` textarea Content weight. No `Capsule()` pills, no leading-edge stripes, no pulsing dots, no nested cards.
- **Surfaces and themes.** Desktop and Mobile reuse `ChatAttachmentChip` and existing `LoopflowDesign` tokens (`surface`, `border`, `text`, `textSecondary`, `failure`) unchanged across all 24 bundled themes. Page overlays use `--lf-accent`, `--lf-accent-ink`, `--lf-accent-text`, and `--lf-highlight` (no green on marks); exported composite PNGs use a high-contrast burgundy `#8b1e2d` stroke with a `1 px` white halo so boxes and numbers read cleanly over dark (`Loopflow Dark`, `Terracotta`) and light (`Loopflow Light`) captures alike.
- **Visual verification.** Render real Desktop screenshots (`uv run python scripts/loopflow-dev.py screenshots`) showing the Chat composer with a marked-up composite chip attached, and inspect directly in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`. Also capture and inspect a browser review page with image boxes, pins, and an HTML element mark in light and dark `prefers-color-scheme` (per `.lf/qa/review-pages.md`).

## Passes

Land as one coherent PR across four end-to-end passes, riskiest first:

### Pass 1 — Images compile, stamp, and render untainted in all four hosts
- Add `rust/loopflow/src/lf/commands/page/images.rs` (`resolve_images`: path containment under `.lf/scratch/`, ≤ 16 MiB, PNG/JPEG header dimension parsing, SHA-256 digest, `width`/`height`/`data-lf-src` injection) and wire into `build.rs` and `PageActions.images` in `page_grant.rs`.
- Extend `loopback.rs` (`PageGrant.images`, `handle_file` serving stamped images with SHA-256 verification).
- Add `ReviewPage.StampedImage` + `stampedImages(in:)` in `ReviewPage.swift`, shared `ReviewPageBridge.handleImage` (stamp + `.lf/scratch/` + `CryptoKit.SHA256` verification), and wire `readImage` into Desktop (`TaskHTMLView.swift`, `WorkReviewView.swift`) and Mobile (`MobileReviewPage.swift`, `TaskWorkspaceView.swift`).
- In `runtime.js` + `base.css`: responsive `img` sizing and `desktopHandler` image fetch → `blob:` URL swap.
- **Proof:** `page_tests` verifies build failures (missing, outside `.lf/scratch/`, remote URL, corrupt/oversize), stamp fields, loopback 200 on stamped image + 404 on unstamped sibling or post-build modification; Swift test verifies `ReviewPageBridge.handleImage` rejects unstamped paths and mismatched digests and returns base64 for valid stamped PNGs.

### Pass 2 — Image region/pin markup, composite PNGs, and loopback save + steer
- Extract `pub fn save_bytes_in` in `rust/loopflow-execution/src/ops/session/image.rs` (sharing decode/magic-byte check and `git::scratch::save_new`).
- Add `POST /<token>/attachments` to `loopback.rs` (Host + Origin + token + steer-grant check, `Limited` 20 MiB cap, 64-save grant cap, returns absolute path + byte count).
- In `runtime.js` + `base.css`: image wrapper overlay, drag-box & click/tap-pin gestures, page-stable `#N` numbering, mark tag buttons (**Incorporate**, **Like**, **Iterate**, **Cut**) in `buildNoteEditor`, hover cards, sidebar & dock integration, `<canvas>` composite renderer (2048 px cap, double-stroked outlines + numbered badges), loopback upload-then-steer flow, and honest offline clipboard status.
- **Proof:** `page_tests` verifies `POST /<token>/attachments` succeeds for stamped page (writing real PNG under `.lf/scratch/attachments/` and returning absolute path), refuses wrong Origin/Host/token/unstamped page/non-PNG/oversize with 404/400/413; `ops::session::image::` unit tests pass.

### Pass 3 — HTML element markup (`M` / Mark mode)
- In `runtime.js` + `base.css`: top-right **Mark** toggle beside **Comments** + `M` shortcut (`Esc` exits), hover highlight outline + quiet target label (`data-region` or selector) inside `main.lf-page`, click-element & drag-region gestures capturing `{ selector, region, label }` + normalized `rect`, numbered `#N` badges anchored to marked elements, jump/edit/delete in hover cards, sidebar, and dock, and reply formatting (`#N [Tag] \`data-region="…"\` (\`selector\`) …`).
- **Proof:** Browser QA pass (per `.lf/qa/review-pages.md`) exercising image boxes, image pins, HTML element click/drag, `M`/`Esc`, `data-panel` reveal on jump, dark/light themes, and verifying composite PNG numbers match the steer body numbers.

### Pass 4 — Desktop & Mobile composite delivery, docs, and verification
- Add `PageComposite` to the per-`PageKey` record in `ReviewComments.swift`, read `composites` off `sync` in `ReviewPageBridge.swift`, chip rendering in `ChatComposerView.swift`, and save-before-insert in `SessionChatModel.swift` (+ `ChatComposerInputMac.swift` / `ChatComposerInputIOS.swift`).
- In `runtime.js`: on desktop/mobile hosts, `saveState` awaits the composite render and includes `composites` on `sync` whenever image marks changed.
- Update `lf help page` (`rust/loopflow/src/lf/mod.rs`), `.lf/skills/ship-review.md`, `docs/surfaces.md`, `docs/orchestration.md`, and `docs/security.md`.
- **Proof:** Swift tests in `ChatPageCardTests` / `WorkCompanionTests` covering composite sync, single-drain on submit, failure preservation (nothing lost when `attachImage` throws or is nil), chip removal, and stale `build_id` eviction; Desktop screenshot inspection across Loopflow Dark, Loopflow Light, and Terracotta; `lf security-review`.

## Deferred findings

For `ship-review`; none blocks the outcome.

- **Two numbers per mark line.** `ReviewComment.message` and `formatReplyMessage` prefix every item with its position `(n)`; a mark also carries its page-stable `#N`. A line reads `(2) \`page.html\` #1 [Iterate] …`, and "2" can mean either. Lettered badges (`A`, `B`) would separate them but the brief asks for numbered pins. Check in QA whether agents answer by `#N`.
- **Per-grant cap of 64 saves.** A guard that fails a long review (5 marked images × 13 sends) on a grant that lives until 256 newer ones evict it. `security-review` decides whether it stays; if it does, the dock error names the cap and that reopening with `lf page show` resets it.
- **Images markable without Mark mode, elements only inside it.** One rule ("press `M`, then mark anything") is simpler to explain; mode-less images are one step shorter for the main use. Kept as planned. Watch for stray pins on Mobile taps.
- **Save location differs by host.** Loopback writes under the page's `directory`; Desktop and Mobile write under the steered Session's checkout. Both hand the agent a path it can read on that Machine. A Work target whose Session moved to another Machine would receive an unreadable absolute path; no real case found.
- **`PageActions.images` uses `#[serde(default)]`.** Matches `operations` and keeps pages compiled before this change steering. Not a wire DTO, so the zero-defaults rule does not reach it.
- **Uploads orphan when the steer fails after saving.** A retry saves again. Scratch attachments are disposable; left alone.

## Docs drafted (`write-docs`)

Updated in place before implementation:
- `docs/surfaces.md` — visual and element marking workflow, reply format example, host table, offline fallback, and composer attachment row note.
- `docs/orchestration.md` — `<img src="screenshots/…">` and `data-region` authoring example, `#lf-page` `images` stamp, and build validation errors.
- `docs/security.md` — loopback `GET /<token>/f/<path>` stamped-image scoping, `POST /<token>/attachments` constraints, and Desktop/Mobile bridge image verification.
- `rust/loopflow/src/lf/mod.rs` — `lf help page` authoring contract and build checks.
- `.lf/skills/ship-review.md` — `"embed or link"` → `"embed"` for Swift QA PNGs.

### Open question from `write-docs`

- **Composite chip `×` action in Desktop/Mobile Chat composer:** `ChatAttachmentChip` renders a remove (`×`) button on every attachment chip. When a marked screenshot from **Companion → Review** appears in that row, should clicking `×` drop only the pending composite PNG (leaving the numbered `#N` text marks queued until the next edit on that image), delete the marks on that image in the page, or omit `×` so deleting marks on the page remains the single source of truth?
