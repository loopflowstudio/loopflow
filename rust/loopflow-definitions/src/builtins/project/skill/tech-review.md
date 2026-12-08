---
description: Review changed architecture and public interfaces in one ranked discussion.
requires: arch-map and surface-map artifacts under .lf/scratch/
produces: .lf/scratch/tech-topics.page.html and topic links in both maps
---
Bring changes inside the system and their effects on callers into one discussion. Keep internal batch evidence separate from the living public-interface snapshot until they bear on the same decision.

## Check the handoff

Read `.lf/scratch/arch-diff.md` and `arch-map.page.html` for the batch (`> Batch: <base-sha>..<head-sha>`), and `.lf/scratch/surface-inventory.md` and `surface-map.page.html` for the public snapshot (`> Surface: <surface> @ <head-sha>`). Require all four artifacts, both recorded heads equal to `git rev-parse HEAD`, and the inventory and surface map to describe the same snapshot.

Check the committed batch diff and declared surfaces against the inventory's coverage. When a touched public interface is unmapped, name it and ask for `surface-map` covering the missing interface together with the other affected interfaces. When a map is missing or stale, name the Skill to rerun. For a missing architecture base, point to `lf arch-map <base>` or `lf run <ID> --from arch-map --reason "base <sha>"`. Stop after reporting the requirement when headless.

## Run one parallel wave

Choose two or three internal jobs from the moved seams. Give each a question that could change a decision, such as who owns a newly projected fact or what happens when a caller retries a partial write. For changes to public interfaces or a requested full audit, include Grammarian, Journeys, and Boundaries (see `lf help skill surface-review` for their jobs). For an internal-only batch, choose only the interface perspectives that help test its caller implications.

Launch the jobs together as headless Sessions in this checkout using `lf -b : '<brief>'`. Give every job both maps, the diff and inventory, the exact range, and a question spanning the relevant seam and callers. Each brief permits writing only `.lf/scratch/tech-review/<job>.md`. No compilers, builds, or test runners. Limit probes to already-built, read-only help, plan previews, and schema or registry reads checked against `HEAD`. Ask for file and line citations, counterevidence, and the consequences of feasible choices. Wait for all commands to exit, use only reports written by successful jobs in this run, and name any missing perspectives.

Verify the claims against the committed range and snapshot. Rank by the cost of getting the decision wrong. Fuse overlapping findings into one topic when the same decision changes both an internal seam and the public contract. Keep counterevidence and material doc drift visible, with each perspective named by job.

## Write the discussion page

Write body HTML to `.lf/scratch/tech-topics.page.html` with the discussion layout described in `lf help skill surface-review` (a numbered `.lf-rail-layout` and `.lf-perspectives`). Show internal changes with `<lf-diff>` and live definitions with `<lf-file>`. Explain the trade-offs, recommend a direction when supported, and collect decisions with `data-choice` and `data-question` in one ⌘↩ reply. If there are no decisions, report what was examined without an empty rail.

Link every topic to its relevant `arch-map.html#node:<key>` and `surface-map.html#node:<key>` targets, using both maps for decisions that span them. In both map sources, replace each related node panel's `<ul class="lf-topic-links">` as a unit with backlinks to `tech-topics.html#topic:<n>`. Remove old lists from nodes without related topics and leave the rest of each map intact.

Build the topics and architecture map with `lf page build <source> --base <base-sha>` from the batch header. Rebuild the surface map without a base. Check links in both directions and open `.lf/scratch/tech-topics.html` with `lf page open`.
