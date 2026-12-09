---
description: Review changed architecture and public interfaces in one ranked discussion.
requires: arch-map and surface-map artifacts under .lf/scratch/
produces: .lf/scratch/tech-topics.page.html and topic links in both maps
---
## Check the handoff

Read `arch-map.page.html`, `arch-diff.md`, `surface-map.page.html`, and `surface-inventory.md` under `.lf/scratch/`. The batch and inventory headers must both end at `git rev-parse HEAD`, and the surface map must match the inventory's snapshot. Compare the committed batch diff with the declared surfaces and inventory.

For missing or stale artifacts, name the map Skill to rerun. For incomplete coverage, name the full set of affected interfaces to map with `surface-map`. If the batch needs a base, give `lf arch-map <base>` or `lf run <ID> --from arch-map --reason "base <sha>"`. Stop at an incomplete handoff when headless.

## Review both maps together

Use the reviewer jobs, brief instructions, and discussion-page format from `lf help skill surface-review` for one review across both maps.

- Choose two or three internal jobs, each with a question about a changed seam. Include Grammarian, Journeys, and Boundaries when a public interface changed or a full audit was requested. For an internal-only batch, include the interface jobs relevant to its callers.
- Launch all jobs in one parallel wave. Give each both maps, the diff, the inventory, the exact range, and a question. Keep probes read-only and each job's writes to its own `.lf/scratch/tech-review/<job>.md` report.
- Verify claims against the range and snapshot. Combine findings that need the same decision, even across maps, and rank by the cost of getting it wrong. Write `.lf/scratch/tech-topics.page.html` with `<lf-diff>` for batch evidence and `<lf-file>` for current definitions.
- Link each topic to the relevant nodes in `arch-map.html` and `surface-map.html`. Replace the topic lists in both maps with backlinks to `tech-topics.html#topic:<n>`, clearing obsolete lists.
- Build the topics and architecture map with `lf page build <source> --base <base-sha>` from the batch header. Build the surface map without a base. Check links in both directions and open `.lf/scratch/tech-topics.html` with `lf page show`.
