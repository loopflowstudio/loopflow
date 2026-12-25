---
requires: the intended experience and the current design
produces: a page showing whether domain and code concepts line up, plus updated review targets and loop decision
action_style: exploratory
---
Step back and decide what the system's concepts and interactions should be, then trace that answer through the data model, APIs, and infrastructure.

## Scope & Bar

- **Review the whole area, not just the diff.** Name the area and the concrete setup it serves (e.g., one laptop and one always-on Machine) in your opening line. Question premises from the plan too — a change can be locally clean and still patch the wrong concept.
- **Check `## Review targets` in `.lf/scratch/plan.md` first** if present: mark each met or unmet with evidence.
- **Simplify toward real use.** Walk from first contact (setup, entry, naming, actions) through persistence, execution, and likely failures. Hunt for split concepts, overloaded names, missing single owners, or lifecycles that can become derived state or disappear.
- **More behavior is scope, not review.** Judge failure and recovery cases against real use; put speculative edge cases as notes, not fixes. Never sacrifice required behavior or recoverable data for line count.
- **Check `## Noun inventory`.** Before adding a column, flag or mode to preserve an old noun or command, test deleting it or collapsing it into an existing field or query. Update the table with the verdict and justify survivors by their distinct behavior. An old name, schema or wire format alone sets no direction. Keep deliberate constraints and put challenges under `## Deferred findings`.

## Deliverable & Plan Update

Write `.lf/scratch/concept-review.page.html` (`lf help page`) built around whether domain and code concepts align:
- **Domain vs code concepts:** where the code matches the domain model and the exact mismatch where it doesn't.
- **Review targets:** met or unmet (when present in `plan.md`).
- **Biggest mismatch & recommendation:** illustrated with `<lf-component name="before-after">` and real `<lf-diff>` / `<lf-file>` excerpts.
- **Findings & open questions:** each marked *this work* or *separate outcome* (with cost), flagging irreversible choices or challenged constraints; speculative items marked as notes.

Compile with `lf page build ".lf/scratch/concept-review.page.html"` and present with `lf page show ".lf/scratch/concept-review.html"`. Do not edit production code or user docs directly.

Update `.lf/scratch/plan.md` in place so the next pass can act immediately (no separate scribe step):
- **Before code exists (plan review):** apply clear conceptual fixes directly to `plan.md` and record irreversible questions in `.lf/scratch/questions.md`.
- **After code exists (built review):** write only findings that block the intended outcome, contradict recorded direction, or prove the model wrong in the area touched under `## Review targets` (concrete, checkable behaviors; replace targets once met). Put everything else under `## Deferred findings` for `ship-review`.

With a person present, open an existing up-to-date page instead of re-reviewing, explore the biggest mismatch together, and regenerate as decisions land.

## Loop decision (only when asked to decide)

- **`advance`:** the intended outcome and all `## Review targets` hold (new below-bar findings wait in `## Deferred findings`).
- **`iterate`:** a finding meets the `## Review targets` bar; record the concrete targets in `.lf/scratch/plan.md` so the next `implement` pass fixes them directly.
- **`blocked`:** 3 review passes fail to converge, or no recorded direction settles a choice that cannot be undone once shipped. Record that question in `.lf/scratch/questions.md`. Reversible choices and edge cases alone never block. Follow direction or take the simplest recommended option. List alternatives under `## Deferred findings` for `ship-review`.
