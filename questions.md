# Open assumptions (e67937 design, headless)

The brief asks for "one consistent template" with the measured ratio but does
not pick the sentence. These are the reversible calls the plan makes.

1. **Sentence shape.** Chose subject-first with colors in trailing parentheses
   (`App … has 4.23:1 contrast; requires 4.5:1 (#966300 on #E9E9E6).`), i.e. the
   app shape gains the ratio, rather than moving app errors to the terminal
   shape (`App …: #966300 on #E9E9E6 is 4.23:1; requires 4.5:1.`). Reason: app
   subjects run to 16 surface names; keeping the numbers adjacent to the
   subject's end and the hex pair last reads better when the line wraps.
2. **Terminal subjects renamed** from `Default text:` to `Terminal default text`
   so both validators carry an owner prefix. Not asked for explicitly.
3. **Measured ratio is rounded down**, not to nearest, so a failing line never
   prints its own threshold (4.496 → `4.49`, not `4.50`). This also touches the
   `Repaired:` diagnostic, which is outside the brief's two validators; drop
   that part if the repair line should stay byte-identical.
4. **`3.0:1` becomes `3:1`.** A wording change to existing app errors beyond
   adding the ratio; it matches how every doc already writes the threshold.
5. **Snapshot scene gains a terminal failure** so "rendered together" is
   actually rendered. The existing scene only breaks an app color.
