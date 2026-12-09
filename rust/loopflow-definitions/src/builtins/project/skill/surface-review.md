---
description: Turn a mapped public interface into ranked discussion topics.
requires: surface-map's .lf/scratch/surface-inventory.md and surface-map.page.html
produces: .lf/scratch/surface-topics.page.html and topic links in the map
---
## Read the map

Read `.lf/scratch/surface-inventory.md` and `.lf/scratch/surface-map.page.html`. Both must name the same surface at `git rev-parse HEAD`. If either is missing, stale, or inconsistent, request a fresh `surface-map` and stop when headless.

## Angles to consider

Pick the angles that fit this surface; skip what isn't under pressure and add angles specific to the interface. Useful starting points:

- **Naming & concepts** — trace nouns back to domain concepts; spot conflicting verbs, surprising defaults, omitted arguments, and inconsistent naming.
- **Caller journeys** — follow representative human and programmatic tasks end to end; check whether one step's output feeds the next and where callers detour or need an escape hatch.
- **Boundaries & drift** — separate public contract from internal plumbing or adapter detail; check callers across repo languages before proposing hiding or deletion; catch concrete documentation drift.

Investigate directly when the surface fits in one window. When the surface is broad or independent reads (including another model via `-a`) will catch more, delegate focused questions in parallel as headless Sessions with `lf -b : '<brief>'`. Keep probes read-only — no compilers, builds, or test runners; limit live probes to already-built help, plan previews, and schema or registry reads, checking live output against committed definitions when a binary lags `HEAD`.

For any child session, give the surface, `HEAD` SHA, map and inventory paths, and a concrete question; ask for file and line citations, counterevidence, caller impact, and feasible alternatives, keeping writes inside `.lf/scratch/surface-review/<angle>.md`. Wait for children you launch and use only reports from this run; check uncertain or conflicting claims against `HEAD` rather than re-reading everything from scratch.

Combine findings that need the same decision and rank by caller impact. Keep genuine disagreement and material doc drift.

## Write the discussion page

Write body HTML to `.lf/scratch/surface-topics.page.html` using `lf help page` and the built-in theme. Use `.lf-rail-layout` with numbered `data-show="topic:<n>"` buttons in a persistent `.lf-rail-list` and matching `data-panel="topic:<n>"` sections in a `.lf-pane`. If no decision remains, say what was checked and leave out the rail.

Each topic needs a decision heading, real `<lf-file>` evidence, and feasible options with their consequences. When distinct perspectives or reviewers disagree, show them side by side in `.lf-perspectives` labeled by angle. Recommend a direction where the evidence warrants one. Use `data-choice` and `data-question` to collect decisions and direction in one ⌘↩ reply.

Link topics to relevant `surface-map.html#node:<key>` targets. Replace each map node panel's `<ul class="lf-topic-links">` as a unit at the end of the panel with links to `surface-topics.html#topic:<n>`. Remove obsolete lists from nodes with no topics and preserve the rest of the map. Compile both sources with `lf page build` without a base, check links in both directions, and open `.lf/scratch/surface-topics.html` with `lf page open`.
