---
description: Review changed architecture and public interfaces in one ranked discussion.
requires: arch-map and surface-map artifacts under .lf/scratch/
produces: .lf/scratch/tech-topics.page.html and topic links in both maps
---
## Check the handoff

Read `arch-map.page.html`, `arch-diff.md`, `surface-map.page.html`, and `surface-inventory.md` under `.lf/scratch/`. The batch and inventory headers must both end at `git rev-parse HEAD`, and the surface map must match the inventory's snapshot. Compare the committed batch diff with the declared surfaces and inventory.

For missing or stale artifacts, name the map Skill to rerun. For incomplete coverage, name the full set of affected interfaces to map with `surface-map`. If the batch needs a base, give `lf arch-map <base>` or `lf run <ID> --from arch-map --reason "base <sha>"`. Stop at an incomplete handoff when headless.

## Review both maps together

Use the review angles, delegation guidance, and discussion-page format from `lf help skill surface-review` for one review across both maps.

- Pick questions from what actually changed across internal seams and affected public interfaces (such as write/recovery boundaries, naming and concept alignment, caller journeys, or contract drift). Skip interface angles that aren't relevant to an internal-only batch.
- Review directly when the combined scope fits cleanly in one window. When breadth or independent perspectives justify separate context windows, launch focused headless `lf -b : '<brief>'` sessions in parallel — giving each both maps, the diff, the inventory, the exact range, and its question, keeping probes read-only and writes inside `.lf/scratch/tech-review/<angle>.md`.
- Check uncertain or conflicting claims against the range and snapshot. Combine findings that need the same decision, even across maps, and rank by the cost of getting it wrong. Write `.lf/scratch/tech-topics.page.html` with `<lf-diff>` for batch evidence and `<lf-file>` for current definitions.
- Link each topic to the relevant nodes in `arch-map.html` and `surface-map.html`. Replace the topic lists in both maps with backlinks to `tech-topics.html#topic:<n>`, clearing obsolete lists.
- Build the topics and architecture map with `lf page build <source> --base <base-sha>` from the batch header. Build the surface map without a base. Check links in both directions and open `.lf/scratch/tech-topics.html` with `lf page open`.
