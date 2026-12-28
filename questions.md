# Open questions — f34cd8

1. **Is LandedDetail actually wrong on Mobile today?** The brief says "fixing
   LandedDetail on Mobile light themes"; the source says its host paints `stage`
   and the field assumes `stage`. Slice 1 measures. If the pixel is already
   right, the PR says "correct by construction" and claims no LandedDetail fix.
   Assumed: proceed either way; the design does not depend on the answer.

2. **Unpublished ground falls back to the stage** (`ThemeRGB?`, nil → stage).
   Same behavior as today's `\.stage` default. Alternative: publish at the three
   places the palette enters the environment and make it non-optional — rejected
   for now because a root would publish a ground it does not paint.

3. **Lint covers `LoopflowMac` too**, though Desktop never tints. Assumed yes:
   one spelling, 8 extra mechanical edits. Drop the Mac half if the diff reads as noise.

4. **Widened readability check.** `well(on: surface)` in dark themes joins
   `readabilityErrors`. If a built-in or a personal theme newly fails, choose:
   keep the check (theme reports an error) or check only grounds with a real
   caller. Assumed: keep, if all 24 built-ins pass.

5. **Name `.codeWell(in:)`** follows the existing `codeWell` token. Not settled direction.
