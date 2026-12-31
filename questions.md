# Open questions & assumptions — e37833

1. **Line limit decided from arithmetic + confirmed by Pass 1 capture.**
   CoreText measurement puts realistic refusals (e.g. a 64-char title with a
   medium/open-children reason) at 779–876+ pt against 772 pt of text room at
   the 840 pt minimum Work window (and 482 pt in the 550 pt Work Memory window).
   Pass 1 captures the 840 × 560 Work window refusal before changing `lineLimit`
   to confirm the clip visually before unifying to shared `.lineLimit(3)`.

2. **Hold applies to every event Notice, including short confirmations with an
   action ("Completed X · Undo", "Staged in X draft · Open").** Taken as the
   simpler option with zero predicate: resting the pointer or finger on any
   event Notice keeps it up until release. Reversible by restoring a condition
   in `NoticeHold`. Standing conditions (`kind == .condition`) are already
   ignored by `NoticeCenter.setHeld`.

3. **Shared `.layoutPriority(1)` on `NoticePill`'s action button; Desktop
   inline inset in the macOS `NoticePresentation`.** The priority keeps
   "Undo" / "Open" whole beside a 2–3 line sentence. The fallback inset
   (`if !hasWindow { content.padding(.horizontal, Spacing.xl) }`) sits beside
   `NoticeWindowHost`'s `Spacing.xl * 2` budget so one file owns the 20 pt
   margin and `Notice.swift` gains no `#if` (concept review, replacing the
   earlier `#if os(macOS)` on `NoticeView.inline`).

4. **Other Desktop windows change too.** `NoticePill` is shared, so Settings,
   Repositories, and Work Memory Notices also wrap to 3 lines. We inspect the
   new Work window refusal capture, existing `memory-save` capture, and catalog
   `NoticePill` specimen rather than adding separate captures for every window.

5. **New capture lives in `Surface.all`, not `Surface.detailed`.** The
   always-run PNG test cannot see clipping, so the capture is rendered on
   request only. Reversible by moving one line.

6. **Use the existing live title for the Desktop capture.** The full open-children
   refusal with “Resume after sleep” measures 909 pt in Atkinson 13 against 772 pt
   available. This keeps the original triage path and drops a fixture edit and
   asynchronous projection wait. Earlier long-title images remain in scratch.
