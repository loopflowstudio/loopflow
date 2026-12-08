---
description: Map a living CLI, Server API, or GUI and inventory what it exposes at HEAD.
produces: .lf/scratch/surface-map.page.html and surface-inventory.md
---
Map the whole selected public interface at the checkout's `HEAD`. Show where its vocabulary, callers, and ownership line up and where they do not.

## Select the surface

Use the named interface or discover the candidates from command definitions, endpoint schemas, or screen and action registries. A repo extension can supply surface names, definition paths, read-only probes, and caller or doc boundaries.

With no explicit selection, read `.lf/scratch/arch-diff.md` if its `> Batch: <base-sha>..<head-sha>` header ends at the current `HEAD`. Trace the batch's changed paths and contracts to every affected public surface and map those surfaces in full. If no public surface moved or there is no current batch, map the interfaces relevant to the Work, all declared interfaces if they fit cleanly, or the primary one. Name any omitted interfaces in the inventory. Missing architecture artifacts do not block a standalone surface map.

## Measure the interface

Resolve `HEAD` to its full commit ID. Count from committed definitions and schema with reproducible queries. Read existing help or registry output to corroborate them, but check the installed binary or attached GUI against `HEAD` before treating a probe as evidence. When it lags, use the committed source and label what could not be probed. Leave local edits intact. Page excerpts read the working tree, so use paths whose excerpts agree with `HEAD`, and call out any essential evidence that needs a clean checkout.

Count what the interface exposes, with a stated unit and denominator. For a CLI, separate canonical commands, aliases, hidden entries, and flags. For an API, count operations and shared request or response shapes. For a GUI, distinguish screens, actions, and alternate entry points. Trace representative callers across repo languages. Check docs and help against the definitions and cite both sides of any drift. Separate observed counts and call sites from judgments about naming or pressure.

## Write the orientation page

Read `lf help page` and the review-page authoring section of `lf docs orchestration`. Write body HTML to `.lf/scratch/surface-map.page.html` and label the snapshot with the mapped surface names and full head SHA.

- Put the `<lf-map>` in `.lf-sticky` inside `.lf-split`, beside a `.lf-pane`. Use stable, distinct node keys and only the edges needed to orient a caller. Use the same nodes and edges in two lenses. Put `structure` (**Surface Structure**) first for namespaces, endpoints, or screens. Arrange `callers` (**Who Calls It**) by actual callers and their entry points, including daily use, automation or integrations, and operator plumbing. Reorder tiers or trim incidental edges if the compiler rejects a route.
- Pair node `delta` badges with “Show surface badges” and “Hide badges” buttons targeting `delta:on` and `delta:off` and corresponding summary strips in that order. Badges show measured weight or pressure at `HEAD`, never a batch delta.
- Give each node a `data-panel="node:<key>"` with its live surface, defining `<lf-file>` excerpts, and verified drift or pressure. Use `.lf-tabs` with a distinct group per node and `surface`, `def`, and `drift` tabs. Note batch-touched nodes in the pane when reviewing a batch. A fresh map has no topic lists.
- If a current `arch-diff.md` and `arch-map.page.html` exist, link to sibling `arch-map.html`. Do not edit the architecture map.

Build with `lf page build .lf/scratch/surface-map.page.html` without a diff base. Write `.lf/scratch/surface-inventory.md` with the literal first-line format `> Surface: <surface> @ <head-sha>` (one name or comma-separated names, full SHA, no backticks). Include snapshot totals, counting commands or queries, per-node weight and health keyed to the map, and verified doc or help drift. When using a current batch, record which interfaces it touched and the paths or contracts that establish coverage, including when it touched none.

Open `.lf/scratch/surface-map.html` with `lf page open` and give the inventory path. When presenting both maps, give both compiled paths or URLs so the map checkpoint can be read from either entry point.
