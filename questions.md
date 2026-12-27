# Open questions — Task 092086

Assumptions taken headless; each is reversible before implementation.

1. **Keystone is image marks; element marks follow.** The brief lists clicking an
   HTML element first. The plan ships images first because prose cannot address a
   region of a PNG, while an element can be named by selector, and because pages'
   embedded screenshots do not load in most hosts today. Element marks are
   runtime-only and could join the same PR if the size allows.
2. **No picture for marked HTML in the browser.** A browser cannot rasterize its
   own DOM without a third-party library or a screen-capture prompt. The plan
   sends selector + rect as text there and leaves a WebKit-snapshot composite as
   a Desktop/Mobile follow-up. Is a picture of marked HTML wanted in the browser
   at all?
3. **"Structured Markdown" vs the one-line reply.** The brief asks for Markdown
   notes; today both carriers flatten every item to one line. The plan keeps one
   line and puts the structure in the item grammar (`#3 [Iterate] … box x … y …`).
   Why the carrier is one line was not established from code.
4. **Tags on every note or only marks.** The tag buttons go in the shared note
   editor, so prose and line notes get them too, and a tag with no text counts as
   a note. Narrow to marks if tags on prose are noise.
5. **Touch.** Tap drops a pin; a drag scrolls, so boxes are pointer-only on Mobile.
6. **Composite size.** Long edge capped at 2048 px. Unmeasured against what
   agents can actually read off a 2880×1800 capture.
7. **Unverified:** whether local Desktop currently renders sibling images through
   its file base URL. The loopback 404 and the Mobile/remote nil base are read
   from code, not observed.
