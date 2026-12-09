---
description: Turn a mapped batch into ranked architecture discussion topics.
requires: arch-map's .lf/scratch/arch-diff.md and arch-map.page.html
produces: .lf/scratch/arch-topics.page.html and topic links in the map
---
Review the evidence from the map stage and bring the decisions that matter into one discussion page.

## Read the map

Read `.lf/scratch/arch-diff.md` and `.lf/scratch/arch-map.page.html`. Use the first line of the diff (`> Batch: <base-sha>..<head-sha>`) for the range and the map's node keys for links. If either artifact is missing or the range's head differs from the checkout's `HEAD`, ask for `arch-map` to run first or report that requirement when headless. Review the batch's actual code and schema alongside those artifacts.

Investigate the decisions that could go wrong in this batch — for example, who can write a newly projected fact, how a caller recovers from a partial write, or where a seam leaks across layers. Read directly when the batch fits cleanly in one window. When the batch spans several subsystems or independent adversarial reads (including another model via `-a`) would catch more, spawn focused headless Sessions in this checkout with `lf -b : '<brief>'`.

For any child reviewer, give the relevant paths, exact batch range, and a concrete question; ask for file and line citations, counterevidence, implications, and feasible alternatives, keeping writes inside `.lf/scratch/arch-review/<angle>.md`. Wait for children you launch and use only reports from this run; check uncertain or conflicting claims against the batch rather than re-reading everything from scratch.

Rank and combine overlapping findings by the decision they need. Preserve genuine disagreement and include material doc drift from the map stage as a topic, citing the stale claim and current implementation.

## Write the discussion page

Write body HTML to `.lf/scratch/arch-topics.page.html` using `lf help page` and the built-in theme. In `.lf-rail-layout`, put numbered `data-show="topic:<n>"` buttons in a persistent `.lf-rail-list` beside `.lf-pane` sections with matching `data-panel="topic:<n>"`. Put the most consequential topic first. If there is no decision to discuss, say what was examined and leave out the rail.

Each topic needs the decision in its heading, real `<lf-file>` or `<lf-diff>` evidence, and two or three feasible options with their consequences. When distinct perspectives or reviewers disagree, show them side by side in `.lf-perspectives` labeled by angle. Keep proposed changes distinct from live evidence and include a recommendation where the evidence supports one. Use `data-choice` and `data-question` for decisions and direction sent via ⌘↩.

Link from each topic to its relevant nodes with `arch-map.html#node:<key>`. In the map source, replace any previous `<ul class="lf-topic-links">` as a unit at the end of each related node panel, using links like `arch-topics.html#topic:1`. Remove that list from nodes with no related topics and preserve the rest of the map.

Build both pages with `lf page build <source> --base <base-sha>`, using the base recorded by the map. Check the links in both directions and open `.lf/scratch/arch-topics.html` with `lf page open`. Keep the pages and any reviewer reports in scratch.
