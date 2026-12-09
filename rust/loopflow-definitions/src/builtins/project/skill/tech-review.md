---
description: Review a tech map and bring its decisions into one ranked discussion.
requires: .lf/scratch/tech-map.md and .lf/scratch/tech-map.page.html from tech-map
produces: .lf/scratch/tech-topics.page.html and topic links in the map
---
## Check the handoff

Read `.lf/scratch/tech-map.md` and `.lf/scratch/tech-map.page.html`. Its `Head:` must equal `git rev-parse HEAD`; take `<base-sha>` from `Base:`. If either file is missing or stale, stop and give `lf tech-map` or `lf run <ID> --from tech-map`. Review the actual code and schema alongside the artifacts.

## Review

Pick starting angles from the mapped scope, such as internal write and recovery seams, naming and concepts, caller journeys, or public boundaries and doc drift. Each angle has a concrete question and the paths it needs.

Read directly when the scope fits in one window. When breadth or independent reads warrant it, fan out headless Sessions in this checkout with `lf -b : '<brief>'` (add `-a <agent>` for another model). Each brief gives the range, the map paths, and one question; tells the reviewer to test its claim against counterevidence; and allows writes only to `.lf/scratch/tech-review/<angle>.md` with file and line citations, implications, and alternatives. Probes stay read-only: no builds or test runners, and committed definitions win when an installed binary lags `HEAD`. Wait for the commands to exit and use only reports from this run; name any missing perspective.

Spot-check claims that are uncertain, surprising, or in conflict. Combine findings that need the same decision and rank by the cost of getting it wrong. Keep genuine disagreement and material doc drift from the map.

## Write the discussion page

Write `.lf/scratch/tech-topics.page.html` with `lf help page` and the built-in theme. In `.lf-rail-layout`, put numbered `data-show="topic:<n>"` buttons in a persistent `.lf-rail-list` beside `.lf-pane` sections with matching `data-panel="topic:<n>"`, most consequential first. With no decision to discuss, say what was examined and leave out the rail.

Each topic has its decision in the heading, real `<lf-file>` or `<lf-diff>` evidence, and two or three feasible options with consequences, plus a recommendation where the evidence supports one. Render `.lf-perspectives` only where perspectives actually disagree, labeled by angle. Use `data-choice` and `data-question` for decisions and direction sent with ⌘↩.

Link each topic to the map with `tech-map.html#<panel-keys>`; on a multi-map page use `view:<map>&<group>:<key>`. In the map source, replace each related node panel's `<ul class="lf-topic-links">` as a unit with links to `tech-topics.html#topic:<n>`, and remove the list from nodes with no topic. Rebuild both pages with `lf page build <source> --base <base-sha>`, check links in both directions, and open `.lf/scratch/tech-topics.html` with `lf page open`.
