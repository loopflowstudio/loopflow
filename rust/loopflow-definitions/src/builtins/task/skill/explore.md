---
requires: a Task brief
produces: a page comparing the visions and a direction for planning
action_style: exploratory
---
Show distinct visions of the outcome so the choice can be "this one, build it."

Read the Task, scratch notes, prior direction, and enough of the codebase to make each vision concrete and honestly costed.

## Visions

- **Differ by mechanism, not presentation.** Each vision is a distinct architecture or promised experience; any suggested approach is one candidate, not the default.
- **Include one radical-success vision:** what this looks like if it works far beyond the brief.
- **Make each vision pickable:** short title, one-line thesis, concrete demo for its first end-to-end slice, explicit cost/risk beside appeal, and when you'd pick it over the others. (If there is only one real design, say so and focus on its open question.)

## Show it & Follow Their Lead

Write `.lf/scratch/explore.page.html` (`lf help page`), compile with `lf page build ".lf/scratch/explore.page.html"`, and open it in conversation with `lf page open ".lf/scratch/explore.html"`. Lead with the decision needed and show tangible panels (UI mockups, CLI transcripts, data models, or avoided failures) with `data-choice` / `data-question` controls and numbered questions. Rebuild the same file across rounds.

- Treat the first page as an opening move, not a ballot; support hybrid rounds (`A + B`, `keep X, vary Y`) without steering toward premature closure.
- Once `"build this"` lands, record the chosen direction, trade-offs, and page link in the Markdown design (leave open threads open; skip casual nods).
- **Headless:** write the page and record the recommended vision in the Markdown design, with the reason and what to build if nobody intervenes. Link the page and repeat the recommendation and numbered questions in the final answer so the Task conversation can present them.
