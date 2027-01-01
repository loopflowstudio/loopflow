# Open questions — 30f2b0

Assumptions taken headless; each is reversible by editing one string or one line.

1. **Reply wording.** The brief says the standalone sites prepend `{label}: `, giving `LOO-12: Completes when PR #1979 merges`. The alternative keeps the natural `LOO-12 will complete when PR #1979 merges` for the reply and Notice, at the cost of two phrasings of one fact. Took the brief's form.

2. **Where the prefix is composed.** The brief names the two reply sites (`mutation.rs:174`, `waves.rs:1219`). The plan composes it once upstream in `task_complete`, so both sites stay untouched and `pending` on the wire is already labelled. Same visible result; says so here because it differs from the brief's letter.

3. **Notice label is the Work label, not the title.** Unchanged from today (`LOO-12`, or the path name, or the short ID). A Notice reading `Docs: Completes when…` would match what Desktop shows as the row title, but that is a different change and was not asked for.

4. **`docs/work.md:624`** currently promises `lf work show` "lists the same line" as the reply. After this it lists the sentence without the label; the plan rewords that sentence rather than preserving the promise.
