# Open questions — e1f2ac

1. **Does a selection in an inactive window hide every highlight?**
   In the probe, selection layers (`_NSTextViewportSelectionLineView`) paint
   opaque 0.863 white and ignore `selectedTextAttributes`, even with
   `isKeyWindow`, `NSApp.isActive` and `keyWindow` overridden to report
   active. Two readings the probe cannot tell apart:
   - AppKit uses the opaque unemphasized colour whenever the app is not truly
     frontmost. Then click to another app with text selected and the wells,
     find match and #2357's diff words all vanish under a solid grey bar, in
     this design and on `main`.
   - Or the faked state was incomplete and a real active window honours the
     translucent paint, as `TextSelectionPainter` assumes.
   Settle it in the Dev app: select across a changed diff word, then click
   another app. #2357 was published without a visual check, so the active
   case is also unconfirmed by pixels. A probe that calls `NSApp.activate`
   would settle both but takes keyboard focus on the Machine for about a
   second; not run for that reason.

2. **DiffSurface in this PR or after?** Assumed in: one primitive, and the old
   `plainCode` / `highlightedCode` pair is deleted rather than left beside it.
   Simpler alternative if the diff grows: land slices 1–3 and 5, file slice 4.

3. **Mechanical guard.** Assumed prose in `DESIGN.md` unless a grep-level
   `DesignDisciplineTests` rule has no false positives. The helpers that set
   `backgroundColor` are legitimate; only the `Text(` that renders them is
   wrong, and that is hard to see from source text.

4. **Cost in long transcripts.** Blocks with inline code lay out twice.
   Assumed acceptable; `markdown_parse` signposts do not cover layout, so
   there is no before/after number yet. If scrolling a code-heavy Session
   feels heavier, measure before optimising.
