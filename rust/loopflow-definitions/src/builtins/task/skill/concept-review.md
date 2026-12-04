---
requires: the intended experience, the current design, and a person when a design choice must be made
produces: a page showing whether domain and code concepts line up
action_style: exploratory
---
Step back and decide what the system's concepts and interactions should be, then trace that answer through the data model, APIs, and infrastructure.

## Scope & Bar

- **Review the whole area, not just the diff.** Name the area and the concrete setup it serves (e.g., one laptop and one always-on Machine) in your opening line. Question premises from the plan too — a change can be locally clean and still patch the wrong concept.
- **Check `## Review targets` in `.lf/scratch/plan.md` first** if present: mark each met or unmet with evidence.
- **Simplify toward real use.** Walk from first contact (setup, entry, naming, actions) through persistence, execution, and likely failures. Hunt for split concepts, overloaded names, missing single owners, or lifecycles that can become derived state or disappear.
- **More behavior is scope, not review.** Judge failure and recovery cases against real use; put speculative edge cases as notes, not fixes. Never sacrifice required behavior or recoverable data for line count.
- **Call out clashes with legacy design plainly.** When a new direction clashes with old names, scope fences, schemas, or wire formats, flag it for a person instead of silently downgrading the design.

## Deliverable

Write `.lf/scratch/concept-review.page.html` (`lf help page`) built around whether domain and code concepts align:
- **Domain vs code concepts:** where the code matches the domain model and the exact mismatch where it doesn't.
- **Review targets:** met or unmet (when present in `plan.md`).
- **Biggest mismatch & recommendation:** illustrated with `<lf-component name="before-after">` and real `<lf-diff>` / `<lf-file>` excerpts.
- **Findings & open questions:** each marked *this work* or *separate outcome* (with cost), flagging irreversible choices or challenged constraints; speculative items marked as notes.

Compile with `lf page build ".lf/scratch/concept-review.page.html"` and present with `lf page open ".lf/scratch/concept-review.html"`.

Write only this page — do not edit `plan.md`, code, or docs, and do not return a loop decision. With nobody present, leave questions on the page and report its path and key findings. With a person present, open an existing up-to-date page instead of re-reviewing, explore the biggest mismatch together, and regenerate as decisions land.
