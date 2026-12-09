---
description: Map the architecture seams changed by a batch and write its structural diff.
requires: a base revision or Work with delivered children
produces: .lf/scratch/arch-map.page.html and .lf/scratch/arch-diff.md
---
Map a batch of shipped changes so someone can follow the important seams, inspect the actual contracts, and see what moved.

## Resolve the batch

Use the supplied base revision and the current checkout's `HEAD`. The message can also supply contract and schema paths to inspect. With no explicit base, look at the selected Work's delivered children. Find their integration commits in the checkout's history and use the first parent of the earliest one. Include squash merges. Say how you picked it. If there is no usable base, ask for one, or report the missing base and stop when headless.

Resolve both revisions to full commit IDs. Read the committed diff `git diff <base> <head>`. Page builds read files and diffs from the working tree, so use the checkout at the batch head and keep any excerpts and hunks faithful to that commit. If local edits would change essential evidence, report which paths need a checkout at that head. Leave local edits intact.

## Find the seams

Diff the repository's supplied surface files first, then trace the changes to their callers, storage, and entry points. Without a supplied list, discover the relevant contracts, schema, and public APIs from the changed paths. Derive the map from code and schema. Verify generated surfaces against the definitions and migrations that produce them. Use executable boundary checks you find to corroborate what actually holds.

Once the map is grounded, compare existing architecture docs with the seams this batch changed. Record concrete drift with a doc location and the code or schema that contradicts it. Keep architecture prose out of the map's evidence.

## Write the orientation page

Read `lf help page` and the review-page authoring section of `lf help orchestration --docs` for the grammar. Write `.lf/scratch/arch-map.page.html` as body HTML using the built-in theme and layout classes.

- Put the `<lf-map>` in `.lf-sticky` inside `.lf-split`, beside a `.lf-pane`. Give each node a stable key and a short name. Draw the load-bearing relationships needed to understand this batch.
- Give the map two lenses with the same nodes and edges. Put `core` (Core → Out) first, starting with the concepts and moving to their consumers. Put `ux` (Experience → In) second, starting at the entry points and following their implementations. Arrange each lens's tiers independently. If the compiler rejects a route, reorder the nodes or simplify the map to the relationships the reader needs.
- Write one `<section data-panel="node:<key>">` per node. Start each pane with its heading and a concise line naming what the node owns, what it projects, and any leaving or cutover seam touched by the batch. Show one or more precise, real `<lf-file>` excerpts for the defining structs, tables, or contracts. Use `<lf-diff>` for the changes readers need to see. Use `.lf-tabs` with a distinct focus group per node when a pane needs several excerpt tabs.
- Put factual `delta` badges on changed nodes. Pair buttons targeting `delta:on` and `delta:off` with two summary-strip panels in that order when there are badges to toggle. Show the batch summary in the first strip and indicate that badges are hidden in the second.
- Call out the few non-obvious decisions worth testing with a reader. Link these to the relevant node or excerpt tab with `data-show`. The discussion stage adds topic links later.

Write `.lf/scratch/arch-diff.md` with the literal first-line format `> Batch: <base-sha>..<head-sha>` (full hashes without backticks). Make the remainder usable in a PR or milestone: changed API seams, data structures and schema, cutovers, and non-obvious design calls with evidence links. Include a doc-drift section with the verified discrepancies or a brief account of what was checked.

Build with `lf page build .lf/scratch/arch-map.page.html --base <base-sha>`. Resolve build errors in the source and inspect both lenses at wide and narrow widths when a browser is available. Open the compiled page with `lf page show .lf/scratch/arch-map.html` and give the path to the Markdown diff. Keep generated files in scratch.
