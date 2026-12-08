---
description: Turn a mapped public interface into ranked discussion topics.
requires: surface-map's .lf/scratch/surface-inventory.md and surface-map.page.html
produces: .lf/scratch/surface-topics.page.html and topic links in the map
---
Review the interface callers actually use and bring its most consequential decisions into one discussion page.

## Read the map

Read `.lf/scratch/surface-inventory.md` and `.lf/scratch/surface-map.page.html`. Match the inventory's first line (`> Surface: <surface> @ <head-sha>`) to `git rev-parse HEAD` and the snapshot labeled in the map. If either artifact is missing, stale, or disagrees with its pair, ask for `surface-map` to run first or report that requirement and stop when headless. Use the map's actual node keys for links.

## Reviewer jobs

- **Grammarian** traces nouns back to concepts and checks conflicting verbs, defaults, omitted arguments, and naming across the surface.
- **Journeys** follows representative human and programmatic tasks end to end. Check whether one step's output gives the next step its input, and when callers have to detour or need an escape hatch.
- **Boundaries** checks what belongs in the public contract versus internal plumbing or another adapter. Search for callers across repo languages before suggesting hiding or deletion. Find concrete documentation drift.

Launch all three jobs in parallel as headless Sessions in this checkout using `lf -b : '<brief>'`. Give each the surface, head SHA, map and inventory paths, and a concrete question. Each brief permits writing only its own report under `.lf/scratch/surface-review/` (`grammarian.md`, `journeys.md`, or `boundaries.md`). No compilers, builds, or test runners. Limit probes to already-built, read-only help, plan previews, and schema or registry reads. Check live output against the committed definitions and use the latter when a binary lags `HEAD`.

Ask each job for claims with file and line citations, counterevidence, caller impact, and feasible alternatives. Wait for all commands to exit and use only reports written by successful jobs in this run. Name any missing perspectives. Verify the claims against `HEAD`, combine findings that need the same decision, and rank by caller impact. Keep genuine disagreement and material doc drift.

## Write the discussion page

Write body HTML to `.lf/scratch/surface-topics.page.html` using `lf help page` and the built-in theme. Use `.lf-rail-layout` with numbered `data-show="topic:<n>"` buttons in a persistent `.lf-rail-list` and matching `data-panel="topic:<n>"` sections in a `.lf-pane`. If no decision remains, say what was checked and leave out the rail.

Each topic needs a decision heading, verified `<lf-file>` evidence, perspectives labeled by job in `.lf-perspectives`, and feasible options with their consequences. Recommend a direction where the evidence warrants one. Use `data-choice` and `data-question` to collect decisions and direction in one ⌘↩ reply.

Link topics to relevant `surface-map.html#node:<key>` targets. Replace each map node panel's `<ul class="lf-topic-links">` as a unit at the end of the panel with links to `surface-topics.html#topic:<n>`. Remove obsolete lists from nodes with no topics and preserve the rest of the map. Compile both sources with `lf page build` without a base, check links in both directions, and open `.lf/scratch/surface-topics.html` with `lf page open`.
