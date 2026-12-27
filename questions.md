# Open questions — Task 092086

Assumptions and choices settled headless during kickoff; each is reversible before implementation.

1. **Loopback uploads use HTTP `POST /<token>/attachments`, not a new `scratch.image.save` WebSocket op.**
   - *Why:* `service.rs` caps control WebSocket messages at `MAX_MESSAGE` (1 MiB) and closes the socket if exceeded, while `Admission::Page` forbids `ClientMessage::Attach` upload tickets. A 2048 px composite PNG easily exceeds 1 MiB once base64-encoded. Desktop and Mobile already save images via `ChatImagePayload.save(in:)` and `session.image.save` (protocol revision 39). HTTP `POST /<token>/attachments` sends raw PNG bytes (≤ 20 MiB), enforces `Host` + `Origin` + token + steer-grant, avoids base64 bloat, and keeps protocol revision at 39 with zero wire/DTO churn.
   - *Passed over:* Adding `scratch.image.save` + bumping protocol to revision 40 + enabling `request.upload` tickets on `Admission::Page`.
2. **Both image marks and HTML element marks ship together in this Task.**
   - *Why:* The Task title and brief explicitly ask for both gestures ("Add visual region and element markup to lf page and Desktop review surfaces"). Element marks are runtime-only (~120 lines of JS + CSS, zero Rust/Swift/wire changes) once the `kind: "mark"` note model and tag editor exist.
   - *Passed over:* Deferring HTML element marks to a separate follow-up Task.
3. **Tag buttons (`Incorporate`, `Like`, `Iterate`, `Cut`) appear on visual/element marks only, not prose or code-line notes.**
   - *Why:* Keeps diff and prose review chrome quiet; a tag alone is a complete note on marks. Easily broadened with one flag in `buildNoteEditor` if wanted on prose later.
   - *Passed over:* Adding tag buttons to all prose and code-line comment editors.
4. **One-line reply carrier preserved.**
   - *Why:* `formatReplyMessage` and `ReviewComment.message` flatten items to one line so TUI PTY insertion and multi-source review notes share one carrier. Structure lives in each item's grammar (`#3 [Iterate] \`screenshots/x.png\` box x 0.12–0.48 y 0.30–0.55 — …`).
   - *Passed over:* Splitting review replies into multi-line Markdown blocks (would break TUI single-line insertion and existing `ReviewComment.message` tests).
5. **No picture for marked HTML elements; `<lf-mark>` multi-round carry-forward deferred.**
   - *Why:* Agents author the HTML and locate `data-region` / CSS selectors directly, while browsers cannot rasterize arbitrary DOM without third-party libraries. `<lf-mark>` carry-forward adds an unexercised authoring tag schema; round-2 rebuilds already clear stale marks cleanly via `build_id`.
   - *Passed over:* Bundling a DOM-to-canvas library or inventing `<lf-mark>` before real multi-round review usage.
6. **Touch behavior on Mobile:** tap drops a numbered pin; dragging scrolls natively, so marquee boxes are pointer/mouse-only on Mobile.
7. **Composite sizing:** long edge capped at `2048 px` with double-stroked outlines (1 px white halo + burgundy `#8b1e2d`) for legibility on both dark and light screenshots. Revisit if agents miss fine detail on dense 2880×1800 captures.
8. **Desktop local `baseURL`:** `TaskHTMLView` keeps `baseURL` behavior unchanged, while `runtime.js` always swaps stamped images to bridge-fetched `blob:` URLs on Desktop/Mobile so `<canvas>` is never tainted by `file://` opaque origins.

## Settled in concept review (reversible)

9. **Composites ride on `sync`, not a separate `composites` bridge message.**
   - *Why:* one pending reply per page build, one store, one eviction path; text and picture cannot disagree on which `#N` exist.
   - *Passed over:* a second message with its own `pageComposites` dictionary and `syncComposites` eviction.
10. **Loopback sends the message shape Desktop already sends** (saved paths as leading paragraphs, blank line, one-line items).
   - *Why:* the agent reads one format whichever host sent it; `ChatDraft.wire` already defines it.
   - *Passed over:* appending ``marked-up `<src>`: <path>`` to the end of the one-line body on loopback only.
11. **A mark needs a tag or text to save; cancelling takes no number.**
   - *Why:* images are markable without a mode, so a stray click must not ship a bare box or burn `#N`.
   - *Passed over:* creating the mark on pointer-up and letting the editor decorate it.

## Pass 1 implementation choices

12. Hash ordered capture digests into the page build ID. A screenshot can change without changing the HTML or pixel dimensions, and marks belong to the original pixels.
13. Resolve images after component expansion, before maps consume the authored line map. Keep one source per capture (reject srcset including picture sources). Defer setting src to the runtime so local WebKit cannot paint unverified bytes before the Workspace read finishes. Create a fresh WebKit handler on each rewrite to bind the current document's manifest.
14. Inspect PNG/JPEG structure and dimensions in the compiler, leaving pixel decoding to the browser. A decode error uses the same inline rebuild notice as a missing capture.

## Pass 2 implementation choices

15. Every occurrence of a stamped image with the same source shows the same numbered marks. Jumping prefers the panel where the mark was created. Send groups by source, so the agent gets one PNG even if the capture appears twice.
16. Only mint upload capacity when the document is inside its canonical stamped directory and the confined stamp retains a steer target. Each concurrent upload reserves one of the grant's 64 slots before reading the body. Failed saves release it.

## Pass 3 implementation choices

17. Element outlines and number buttons are document overlays. Inserting them into the marked element would change labels and selectors and fail on inputs. Jump reveals the authored element's panel and scrolls to the marked box. Replies include up to 60 characters of the accessible label or visible text for context.
18. Mark mode stays on across saves. Escape cancels the active drag or editor first, then exits Mark mode. Touch drags scroll on HTML just as on captures.

## Pass 4 implementation choices

19. Omit the independent remove button on the composite chip. Deleting the last mark in Comments removes the image and its reference together. The chip tooltip explains how.
20. Export already loaded WebKit captures synchronously on geometry/number changes. Posting one ordered edit prevents a slower export from replacing a newer note or arriving after Send. Typing answers and changing tags transfer no PNG data. Loopback still awaits image decode on send.
21. If the draft or review changes during a save, preserve the current edits and ask for a fresh Send. A composer reset invalidates the pending save. Successfully written scratch files can remain after a later failure or edit.

## Compression

22. Keep one native record per page path, with its build ID beside the saved state and composites. A new build already discards the old one. Saved mark numbers and geometry are immutable, so native image sync can compare the saved mark IDs.
