---
description: Map a living CLI, Server API, or GUI and inventory what it exposes at HEAD.
produces: .lf/scratch/surface-map.page.html and surface-inventory.md
---
## Select the surface

Map the named public interface in full at `HEAD`. Find candidates in the repo extension or discover them from command definitions, endpoint schemas, and screen or action registries.

With no explicit selection, use `.lf/scratch/arch-diff.md` if its batch header ends at `HEAD`. Trace changed paths and contracts to every affected interface. Without a current batch or affected interface, map those relevant to the Work, all declared interfaces if they fit, or the primary one. Name omissions in the inventory.

## Measure the interface

Count from committed definitions or schemas with reproducible queries and state the units and denominator. Distinguish canonical commands, aliases, hidden entries, and flags for a CLI, operations and shared payload shapes for an API, or screens, actions, and alternate entry points for a GUI. Trace callers across repo languages. Distinguish observations from judgments about naming or pressure. Check docs and help against the definitions and cite both sides of any drift.

Corroborate counts with read-only help or registry probes at the same revision. If the installed binary or GUI lags, use the committed counts and record the probe's limitation. Page excerpts read the working tree. Use excerpts that agree with `HEAD` and identify any essential evidence that needs a clean checkout.

## Write the orientation page

Read `lf help page` and the review-page authoring section of `lf help orchestration --docs`. Write body HTML to `.lf/scratch/surface-map.page.html` and label the snapshot with the mapped surface names and full head SHA.

- Put the `<lf-map>` in `.lf-sticky` inside `.lf-split`, beside a `.lf-pane`. Use stable, distinct node keys and only the edges needed to orient a caller. Use the same nodes and edges in two lenses. Put `structure` (**Surface Structure**) first for namespaces, endpoints, or screens. Arrange `callers` (**Who Calls It**) by actual callers and their entry points, including daily use, automation or integrations, and operator plumbing. Reorder tiers or trim incidental edges if the compiler rejects a route.
- Pair node `delta` badges with “Show surface badges” and “Hide badges” buttons targeting `delta:on` and `delta:off` and corresponding summary strips in that order. Use measured weight or pressure at `HEAD` for badges, including on batch reviews.
- Give each node a `data-panel="node:<key>"` with its live surface, defining `<lf-file>` excerpts, and verified drift or pressure. Use `.lf-tabs` with a distinct group per node and `surface`, `def`, and `drift` tabs. Note batch-touched nodes in the pane when reviewing a batch. A fresh map has no topic lists.
- If a current `arch-diff.md` and `arch-map.page.html` exist, link to sibling `arch-map.html`. Do not edit the architecture map.

Write `.lf/scratch/surface-inventory.md` with the literal first-line format `> Surface: <surface> @ <head-sha>` (one name or comma-separated names, full SHA, no backticks). Include snapshot totals, counting commands or queries, per-node weight and health keyed to the map, and verified doc or help drift. When using a current batch, record which interfaces it touched and the paths or contracts that establish coverage, including when it touched none.

Build with `lf page build .lf/scratch/surface-map.page.html` without a diff base. Open it with `lf page show .lf/scratch/surface-map.html` and give the inventory path. At a joint map checkpoint, give both compiled map paths or URLs.
