---
description: Map internal seams and public surfaces at HEAD, mark what changed since one base, and bring the decisions into one ranked discussion.
produces: .lf/scratch/tech-map.html, .lf/scratch/tech-map.md and .lf/scratch/tech-topics.html
---
Build the living map of the code's seams and interfaces at `HEAD`, mark on it what changed since one base, then turn it into ranked discussion topics, all in one pass. A snapshot is the same page with the base at `HEAD`. When the request asks only for the map, stop after the companion and build the map without the topic links.

# Map

### Choose scope and base

Scope and base are independent choices.

**Scope** is which maps to draw: internal seams, named public surfaces (`cli`, `api`, `desktop`, or what the repo extension declares), or both. Match it to the request or the Work. With no request, map the seams and surfaces the changed paths touch; name what you left out in the companion file.

**Base** is one revision; everything on the page is marked against it. Never stop for a missing base. Take the first that applies and say which rule picked it:

1. A revision in the message or `--reason`.
2. On a Work with delivered children, the first parent of the earliest child's integration commit (squash merges included).
3. The base `lf page build` resolves for this checkout.
4. `HEAD`.

A request for a snapshot sets the base to `HEAD`. When base equals head there are no `diff` marks, no `delta` badges, and no toggle. Resolve both revisions to full commit IDs. Page builds read the working tree, so excerpts must agree with `HEAD`; name any essential evidence that needs another checkout, and leave local edits intact.

### Find the seams and surfaces

Start from the repo extension's contract, schema, and surface lists; otherwise discover them from the changed paths, command definitions, endpoint schemas, and screen or action registries. Trace each to its callers, storage, and entry points. Derive the map from code and schema, and verify generated surfaces against what produces them.

Count from committed definitions with reproducible queries, stating units and denominator: canonical commands versus aliases, hidden entries and flags for a CLI; operations and shared payloads for an API; screens, actions, and alternate entry points for a GUI. Corroborate with read-only help or registry probes; when an installed binary lags `HEAD`, the committed definitions win. Compare docs and help with the definitions and record drift with both sides cited.

### Write the page

Read `lf help page` and the review-page authoring section of `lf help orchestration --docs`. Write `.lf/scratch/tech-map.page.html` as body HTML with the built-in theme and layout classes.

- Put each `<lf-map>` in `.lf-sticky` inside `.lf-split`, beside a `.lf-pane`. Give nodes stable keys and short names; draw only the relationships a reader needs.
- Spanning several domains, draw one focused `<lf-map group="<id>">` each (it holds `<lf-node>`, `<lf-tier>` and `<lf-edge>` directly), in `view:<id>` tabs or stacked `.lf-split` sections. Reorder tiers or trim edges if the compiler rejects a route.
- Mark change on the map itself: `diff="added|changed|removed"` on nodes and edges. Any map can carry marks.
- Badges have one name each. `delta` states what changed since the base (`+3 RPC`) and goes only on nodes that also carry `diff`; pair `delta:on` and `delta:off` buttons with two summary strips. Measured size or pressure at `HEAD` (`31 verbs`) goes in `kicker`, which always shows.
- One `<section data-panel="<group>:<key>">` per node (`node:<key>` on a single default map): its heading, a line on what it owns or exposes, and the contracts that define it. Show data structures, schemas, and API contracts only, never implementation bodies. Use `<lf-file path="…" lines="…" changes="inline">` for every contract that exists at `HEAD`, changed or not; when a new type or file replaces an earlier concept, never print a wall of all-green `<lf-diff>` lines: pair it with the predecessor that served the closest role at the base in `<lf-component name="before-after">` (`<lf-file rev="base" path="…" lines="…">` in the `before` slot, `<lf-file path="…" lines="…">` in `after`), and keep the replaced node on the map with `diff="removed"`. Use `<lf-file rev="base">` or `<lf-diff>` for a contract the range deleted. Use `.lf-tabs` with a distinct group per node for several excerpts, and verified drift where found.
- Link the few non-obvious decisions worth testing to their node or excerpt with `data-show`. Topic links are added in the review step below.

### Write the companion

Write `.lf/scratch/tech-map.md` with the literal first line `> Scope: <scope> | Base: <base-sha> | Head: <head-sha>` (full SHAs, no backticks; base equals head for a snapshot). Follow with only the sections the scope calls for: structural diff and cutovers, surface counts and their queries, verified doc and help drift, and omissions.

Build with `lf page build .lf/scratch/tech-map.page.html --base <base-sha>` in every case. Fix build errors in the source and, when a browser is available, check each map at wide and narrow widths. Open `.lf/scratch/tech-map.html` with `lf page open` and give the companion's path. Keep generated files in scratch.

# Review

Review the actual code and schema alongside the map you just wrote; no handoff check is needed, since the map and its `Base:` are yours.

### Choose angles

Pick starting angles from the mapped scope, such as internal write and recovery seams, naming and concepts, caller journeys, or public boundaries and doc drift. Each angle has a concrete question and the paths it needs.

Read directly when the scope fits in one window. When breadth or independent reads warrant it, fan out headless Sessions in this checkout with `lf -b : '<brief>'` (add `-a <agent>` for another model). Each brief gives the range, the map paths, and one question; tells the reviewer to test its claim against counterevidence; and allows writes only to `.lf/scratch/tech-review/<angle>.md` with file and line citations, implications, and alternatives. Probes stay read-only: no builds or test runners, and committed definitions win when an installed binary lags `HEAD`. Wait for the commands to exit and use only reports from this run; name any missing perspective.

Spot-check claims that are uncertain, surprising, or in conflict. Combine findings that need the same decision and rank by the cost of getting it wrong. Keep genuine disagreement and material doc drift from the map.

### Write the discussion page

Write `.lf/scratch/tech-topics.page.html` with `lf help page` and the built-in theme. In `.lf-rail-layout`, put numbered `data-show="topic:<n>"` buttons in a persistent `.lf-rail-list` beside `.lf-pane` sections with matching `data-panel="topic:<n>"`, most consequential first. With no decision to discuss, say what was examined and leave out the rail.

Each topic has its decision in the heading, real `<lf-file>` or `<lf-diff>` evidence, and two or three feasible options with consequences, plus a recommendation where the evidence supports one. Render `.lf-perspectives` only where perspectives actually disagree, labeled by angle. Use `data-choice` and `data-question` for decisions and direction sent with ⌘↩.

Link each topic to the map with `tech-map.html#<panel-keys>`; on a multi-map page use `view:<map>&<group>:<key>`. In the map source, replace each related node panel's `<ul class="lf-topic-links">` as a unit with links to `tech-topics.html#topic:<n>`, and remove the list from nodes with no topic. Rebuild the map once, then the topics, each with `lf page build <source> --base <base-sha>`, check links in both directions, and open `.lf/scratch/tech-topics.html` with `lf page open`.
