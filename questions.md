# Open assumptions (Task 0415fa design)

- Tap on a phone diff row does nothing (`select: nil`) rather than moving the cursor, because the cursor
  re-centers and jumps. Reversible: pass a closure if line notes come to Mobile.
- `maximum` stays a `DiffSurface` parameter computed by each caller (one `reduce` now duplicated on
  Mobile). Alternative: DiffSurface derives it from `rows` and the parameter goes away on both clients.
  Took the smaller diff; worth reconsidering in review.
- Truncation note moves from the end of the scroll to an `InlineCallout` above it, matching Desktop.
