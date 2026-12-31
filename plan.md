# Sibling files in hand-written Review pages

## Decision

Native Review does not bridge sibling files into unstamped pages. It says, above
the page, that files beside it did not load and what makes them show. The one
Loopflow-owned producer of such pages, the screenshot catalog, moves onto
`lf page build` so its pictures arrive through the existing pinned capture path.

An **additive series**: the notice is the keystone, the catalog is a follow-up.

## Observations (this Machine, 2026-12-31)

Script: walk `*/.lf/scratch/**/*.html` minus `.page.html`, unstamped = no
`<script type="application/json" id="lf-page">`, relative = `<img src>` with no
scheme, no leading `/`.

| Where | Hand-written | With relative `<img>` | What they are |
|---|---|---|---|
| `~/src/*/.lf/scratch` (41 checkouts) | 242 | 107 | 101 in one `manabot.growth` checkout; 6 screenshot pages elsewhere |
| `~/.lf/workspaces/*/*/.lf/scratch` | 27 | 0 | — |
| `~/.lf/review/*` (retained) | 37 | 37 | all `screenshots/**/index.html` from `scripts/loopflow-dev.py screenshots` |

The 107 reproduces the ship-review figure (262 hand-written then, 242 now).

- **The 101** are logo galleries: 485 `.svg` and 20 `.png` references, median
  file 1.2 KiB. Pages carry their own `<style>` and `<script>`; viewers such as
  `folio-r14/viewer.html` set `img.src` from a `manifest.json` at run time. Some
  also use sibling stylesheets, `<iframe>` and `<video>`.
- **The 6** are screenshot pages: 1–5 PNG or JPEG each, 240 KiB–1.9 MiB a page.
- **The 37 retained catalogs** reference 2,992 PNGs; none exists beside the
  copy, because retention copies HTML only (`review_evidence.rs`). A live
  catalog directory holds 78 PNGs in 24 MiB; a full screenshots directory 351
  in 114 MiB.
- `lf page build` stamps PNG and JPEG under `.lf/scratch/` only, and refuses
  `<style>`, `<script>`, `<html>`, `<head>` in its source.
- Browser loopback serves an unstamped page's document only. Retained pages
  have no checkout to read from.

## Why not bridge

- It fixes one host of four. Bridging works only where a live checkout
  answers `workspace.file.read`. Browser loopback and retained pages stay
  broken, and the 37 retained catalogs are the pages already known to be blank.
- An image bridge misses the pages that prompted it. The 101 need SVG, run-time
  `src`, stylesheets and frames: a general scratch file server for author
  scripts on `about:blank`, which is the `file:` origin #2386 removed, rebuilt
  by hand on two hosts.
- `docs/security.md` promises one rule for file bytes entering a page: a
  stamped scratch path and its SHA-256. An unstamped bridge is a second,
  unpinned rule.

The tension stays: an agent that writes `<img src="shot.png">` gets a page that
works from disk and not in Review, and nothing compiles a page with its own
styles. The notice makes that visible; it does not remove it.

## Why "compile with `lf page build`" alone is the wrong hint

It is true for the 6 screenshot pages and the catalog. For the 101 it is false
twice (SVG, own scripts). The sentence has to name embedding first.

## Keystone: say what did not load

**Experience.** Open a hand-written page whose pictures sit beside it. Above
the page, in the slot `PageReader` already uses for *Machine is away*:

> 14 files beside this page did not load. Review shows only what a page embeds:
> use `data:` URIs, or `lf page build` for PNG and JPEG under `.lf/scratch/`.

A page that loads everything shows nothing. The count follows the page: a
rewrite that embeds the files clears the line on reload. Same line on Desktop
and Mobile, local and remote, live and retained.

**Mechanism.** Report real failures rather than parse HTML, so run-time `src`
counts and a page with only embedded files stays silent.

- `ReviewPageLinks.install(in:)` already adds a user script and the
  `reviewLink` handler in `.defaultClient` on both hosts. Add a capture-phase
  `error` listener on `window` there: for an element target, read the authored
  `src`, `href` or `data` attribute; if it has no scheme and does not start
  with `#`, post it once per distinct value. Main frame only.
- `ReviewPageLinks` gains `filesMissed: @MainActor (String) -> Void`.
- `PageReader` owns `@State private var missed: Set<String>`, cleared when
  `html` changes, capped at 200, and hands the reporter through
  `content(path, html, report)`. `display` renders one more
  `InlineCallout(_, tone: .neutral)` with no actions.
- The sentence lives in one shared function taking the count.

**Limits to state in docs.** CSS `url()` fonts and backgrounds fire no event
and go uncounted. Remote `https:` files are blocked by a different rule and are
not counted here.

**Verify.** `WorkReviewTests`: load a fixture page with two missing relative
images, one `data:` image and one `https:` image in a real `WebPage`; expect
`filesMissed` called with exactly the two relative values; reload with them
embedded, expect none. Headless:
`swift test --filter WorkReviewTests` (through `scripts/test.py --list` suite).

**Docs.** `docs/surfaces.md` line 175 paragraph: add the notice and its limits.

**Slices, riskiest first.**
1. `error` events reach a `.defaultClient` listener for `<img>`, `<link>`,
   `<script>`, `<video>` on `about:blank` with the network rule list attached,
   on `WebPage` and `WKWebView`. If they do not, fall back to the page world.
2. Reporter through `PageReader` and the callout.
3. Screenshots, docs.

## Visual Intent

- **Chrome budget.** No new header. One neutral `InlineCallout` in the existing
  notice stack above the browser, present only on failure. Nothing folded.
- **Hierarchy.** The page dominates; the notice reads as metadata above it and
  is absent by default. It stacks under the *away* notice when both apply.
- **Surfaces and themes.** `InlineCallout` neutral tone, `Spacing.sm` stack as
  today. No icon, no colour, no button.
- **Visual verification.** Add one fixture Review page with missed files to the
  catalog; inspect it in `Loopflow Dark`, `Loopflow Light`, `Terracotta`, plus
  one Simulator capture.

## Follow-up: catalog through `lf page build` (own Task, not Swift)

`_catalog_index` writes `index.page.html` (figures only, no `<style>`) and runs
`lf page build`. The catalog gains marks on screenshots and a reply queue, and
shows on remote Machines. Unknown until measured: `runtime.js` `loadImages`
reads every stamped capture in turn through the bridge at open — 78 PNGs,
24 MiB for one catalog. Measure open time on Desktop and Mobile first; lazy
loading on scroll is the likely prerequisite.

## Delete — do not maintain

- `review_evidence.rs` module comment "A compiled page contains its images":
  false since captures became stamped siblings. Correct it with the keystone.
- Nothing else; #2386 already removed the base-URL plumbing.

## Not doing

- SVG in page stamps.
- Retaining capture files with retained pages (64 MiB per Work budget).
- An **Open in Browser** action for local pages.

Each is in `questions.md`.

## Placement

Under LOO-1270 beside this Task. Follow-up Task not filed.
