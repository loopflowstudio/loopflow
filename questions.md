# Open questions — 84e1cb

Assumptions taken headless. Each is reversible before implementation.

1. **A child choice on a Work with no open children is ignored.** `task_complete` today refuses a leaf with an unmerged PR outright when `--children` was passed, instead of queuing its wait-for-merge request (`if open > 0 || children.is_some()`, from #2041; the reason is not recorded). Assumed: drop the `children.is_some()` arm so Desktop can send one answer with every Work in a batch. If that arm is deliberate, keep it and have Desktop send the choice only to Works in `preview.parents`, retrying once with the choice when a Work without one gets the typed refusal. That costs a second branch in `applyTriage` and one refused round trip per inheriting ancestor.

2. **`seen` on the write, not a read-only preview.** The brief asks for a read and a refusal code; it also asks to retire Desktop's `shown` check. A read alone cannot do that: comparing what was shown to what is open would stay in Swift and stay racy. Assumed: the write carries what the person saw and the Machine compares. This changes the `work.complete` body (`children: null | {policy, seen}`) and bumps the protocol revision to 67. Without it, the scope shrinks to read + code and the `shown` guard stays in Desktop.

3. **Finish Children sends `abandon`, not a third policy.** With `seen` covering every descendant and merged being permanent, `abandon` can only mark the shown children done. The gap: a shown child reopened and given a new unmerged PR between preview and click would be abandoned under a button that said Finish. Assumed: acceptable. A `ChildPolicy::Finish` that refuses when anything is unmerged would close it, at the cost of a new public `--children finish` value.

4. **One answer for a mixed batch.** Finish Children appears only when every descendant across all selected parents has merged. One unmerged grandchild anywhere gives the ordinary Move / Abandon sheet.

5. **Read name `work.completion`, no `lf` command.** `work.proof` is the precedent for a Desktop-only read. A CLI mirror (`lf work complete --preview --json`) was not assumed.

6. **Refusal carries the code only.** The typed refusal could carry the single-Work preview so the sheet reopens without a second read. Assumed not: a batch re-ask needs the batch read anyway, and the sheet keeps one source.

7. **Grandchild line stays.** `open_grandchildren` travels as a bool so “Abandoning also ends their open children.” still appears only when true. Folding it into the always-shown consequence line would drop the field and one snapshot variant, but changes a sheet that was just reviewed.

8. **`work.abandon` picks up the typed code** because both commands share `refused(open_children_refusal(..))`. Desktop does not act on it there yet.

9. **Compression keeps the wire and sheet unchanged.** The preview reads ordered child IDs with the settlement predicate and checks PRs only until the first unmerged descendant. CLI refusal text still uses the richer Task tree. Desktop fixtures script refusals and the nested move. The live stale-sheet test and Rust transaction tests own the actual settlement rules.
