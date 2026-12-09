---
requires: a built change with a published PR, and what the run wrote about it
produces: one page that says what ships and what was left outside it, proposed finding dispositions, and a recommended next action
action_style: conversational
---
Make what ships understood, and decide what happens to everything the run left outside it.

Concept review and CI own whether the change is right; this is not a code review or a go/no-go.

## Gather & Build the Page

Read `.lf/scratch/plan.md` (including `## Deferred findings`), `.lf/scratch/concept-review.html`, QA findings, `.lf/scratch/questions.md`, `git log` against base, and PR status. Update `.lf/scratch/tour.yaml` (`lf help tour`) if missing or stale.

Write `.lf/scratch/ship-review.page.html` (`lf help page`) covering what matters for this change (omit routine passing test counts and empty sections):
- **What changes for the person** — real output and a one-line command to try it when helpful.
- **How it works** — real `<lf-diff>` / `<lf-file>` hunks with `<lf-note>` callouts, plus key types, schemas, wire formats, or tables future work builds on; use `<lf-map>` or `data-show`/`data-panel` when the change spans several interacting subsystems.
- **Trade-offs & security** — explain the alternatives passed over and intentional behavior changes. Suggest `lf security-review` for security-relevant areas, `lf arch-map` or `lf run <parent> arch-review` for core contract or schema changes, `lf surface-map` for a public interface audit, and `lf run <parent> tech-review` when a batch changes both the internal seams and the public interfaces.
- **Outside findings** — everything left outside the PR as `<lf-component name="decision" id="…" title="…" recommendation="…">` (Fix here, File Task, or Drop), adding a `data-lf` action button only where direct action helps, plus any specific open questions.

Compile with `lf page build ".lf/scratch/ship-review.page.html"` and open it in conversation with `lf page open ".lf/scratch/ship-review.html"`.

## Decide & Close

- **High bar for filing Tasks:** fix small things here or drop them; bundle related follow-ups into one Task.
- **Interactive:** ask about what is likeliest to surprise (never "does this look good?"). Don't edit code/plan or file Tasks until answered. Record substantive direction in `.lf/scratch/` (never log casual nods; silence is not approval). End with build more (plan updated) or deliver.
- **Headless:** write the page and tour, propose each finding’s disposition, and leave optional follow-ups, merge and completion to their owning step or conversation. Recommend `iterate` only for missing or broken promised behavior, otherwise `advance`. Link the page and tour, state the recommendation, and repeat numbered choices in the final answer and verdict summary.
