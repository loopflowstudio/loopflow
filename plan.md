# Every painted ground publishes itself

Task 9aaf72. Indivisible change, one PR: the rule and the sites it newly catches land together, because the test fails until the last site is fixed.

## Problem

`DesignDisciplineTests.surfacesPublishTheirGround` matches one spelling: `.background(` followed immediately by `palette.<token>`, for five tokens. Anything else passes silently. Children that read `@Environment(\.ground)` (Mobile selection tint in `InputField`, `Composer`, `.codeWell()`, `MobileListSearch`) then compute against a color they are not drawn on.

## Observations (HEAD fb860e4bac)

- The brief names three ternary sites. A rule that matches a ground token anywhere in a `.background(` call finds **14**: two more ternaries the brief missed, and nine sites that escape because the token list is short.
- The rule's token list (`stage`, `background`, `surface`, `desk`, `codeWell`) omits `stageUnfocused`, `surfaceMuted`, `surfaceElement`. Those three are grounds by the repo's own definition: `PaletteDefinition.readabilityErrors` contrast-checks text on exactly `desk`, `background`, `surface`, `surfaceMuted`, `surfaceElement`, `stage`, `stageUnfocused` (DESIGN.md:103).
- `KeyPath` ternaries already type-check against the existing `.ground(_:)` signature, including `flag ? \.a : nil` once the parameter is optional (checked with `swiftc`).
- All 14 rewrites are paint-identical. Only the published environment value changes. No newly publishing site has an `InputField`, `MobileListSearch`, or code well beneath it, so nothing visible should move.
- `ChatComposerView.swift:73` is correct today only by coincidence: it paints `stage` without publishing, and the inherited ground happens to be `stage` (Desktop focused pane; Mobile default).

## What to build

1. **One rule: a `.background(` call that mentions a ground token is a violation.**

   ```swift
   #"\.background\s*\(.*\bpalette\.(?:desk|background|surface|surfaceMuted|surfaceElement|stage|stageUnfocused|codeWell)\b"#
   ```

   Lift it to a `static let groundPaint` so a second test can feed it strings. Line-wide `.*` covers ternaries, `shape.fill(palette.x)` arguments, and `theme.palette.`. A later modifier on the same line that mentions a ground token would false-positive; none exists today, and the fix is a line break.

2. **`.ground` takes an optional token.** `nil` paints nothing and leaves the inherited ground alone. This is the conditional-surface form four sites need.

   ```swift
   func ground(_ token: KeyPath<PaletteDefinition, ThemeRGB>?) -> some View
   func ground(_ token: KeyPath<PaletteDefinition, ThemeRGB>?, in shape: some Shape) -> some View
   // SurfaceGround.token becomes optional; body: `if let token { …existing… } else { content }`
   ```

   No new modifier name, no second type.

3. **Fix the 14 sites.**

   | Site | Now | Becomes |
   |---|---|---|
   | `Loopflow/Views/Chat/ChatComposerView.swift:73` | `stageFocused ? palette.stage : Color.clear` | `.ground(stageFocused ? \.stage : nil)` |
   | `LoopflowDesign/Data/RepositoryCard.swift:45` | `hovered ? palette.surfaceMuted : palette.stage, in: shape` | `.ground(hovered ? \.surfaceMuted : \.stage, in: shape)` |
   | `LoopflowDesign/Data/RowChrome.swift:54` | `raised ? palette.stageUnfocused : .clear` | `.ground(raised ? \.stageUnfocused : nil)` |
   | `Loopflow/Views/Chat/ChatComposerInputMac.swift:171` | `… ? palette.surfaceMuted : palette.surface, in:` | `.ground(… ? \.surfaceMuted : \.surface, in:)` |
   | `LoopflowDesign/Signals/Chip.swift:33` | `quiet ? palette.surface : tone.fill(in: palette), in: shape` | `.background(tone.fill(in: palette), in: shape).ground(quiet ? \.surface : nil, in: shape)` (neutral tone fill is already `.clear`) |
   | `Loopflow/Views/Chat/ChatReadingControls.swift:160` | `offset == index ? palette.surfaceMuted : .clear, in:` | `.ground(offset == index ? \.surfaceMuted : nil, in:)` |
   | `LoopflowDesign/Controls/MonogramTile.swift:14` | `palette.surfaceElement, in:` | `.ground(\.surfaceElement, in:)` |
   | `Loopflow/Services/Notice.swift:190` | `RoundedRectangle(…).fill(palette.surfaceElement)` | `.ground(\.surfaceElement, in: RoundedRectangle(…))` |
   | `Loopflow/Views/Chat/SessionChatView.swift:636` | `palette.surfaceMuted` | `.ground(\.surfaceMuted)` |
   | `LoopflowiOS/SessionChatContainerView.swift:32`, `:93` | same | same |
   | `LoopflowiOS/MobileDeckView.swift:287` | same | same |
   | `LoopflowiOS/MobileReadyView.swift:80` | same | same |
   | `LoopflowiOS/TaskWorkspaceView.swift:820` | same (a line highlight behind one `Text`) | same |

4. **DESIGN.md:69.** Name all seven grounds plus `codeWell`, the optional-token form for a conditional surface, and that the test rejects any `.background(` mentioning them.

## Tests

- `DesignDisciplineTests`: a parameterized test feeding `groundPaint` the escaped spellings (`flag ? palette.stage : Color.clear`, `flag ? .clear : palette.stageUnfocused`, `shape.fill(palette.surfaceElement)`, `theme.palette.surfaceMuted`) and two that must pass (`palette.selectionFill`, `ground.color`). The gap this Task closes was a pattern narrower than its name; this pins the pattern.
- `WorkPaletteTests`, beside `composerGround`, using the existing `GroundProbe`: `.ground(nil)` under `.ground(\.background)` observes `background`; `RowChrome(raised:)` observes `stageUnfocused` when raised and the inherited ground when not.

## Demo and verification

```bash
cd swift && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') swift test --filter 'DesignDisciplineTests|WorkPaletteTests' < /dev/null
```

Expected: pass. Then restore the old line at `RowChrome.swift:54`, rerun, and see `LoopflowDesign/Data/RowChrome.swift:54: use .ground or .codeWell() to publish the background`. Put the fix back.

Measurement: escaping ground paints the rule misses, 14 before, 0 after (same grep, tightened pattern, against HEAD and the branch).

## Visual Intent

- **Chrome budget.** None added, folded, or removed.
- **Hierarchy.** Unchanged; no pixel is meant to move.
- **Surfaces and themes.** Reuses `.ground(_:)` / `.ground(_:in:)` from `LoopflowDesign/Tokens/Ground.swift`. No new token, no new primitive.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots --catalog` and `screenshots`, compared against `origin/main` renders in Loopflow Dark, Loopflow Light and Terracotta: repository cards (rest and hover), raised sidebar rows, chips, monogram tiles, composer with the candidate list open. Expect identical PNGs. Mobile sites are leaf banners; the `ios` suite compiles them.

## Constraints

- Paint-identical: any screenshot diff is a bug in the rewrite, not a design change.
- `ground` stays `internal(set)`; app targets publish only through `.ground` and `.codeWell`.
- `Composer.swift:20` (`focused ? well.color : .clear`) and `Pane.swift` set the environment by hand and already publish. They stay as they are.

## Delete — do not maintain

- The narrow pattern in `surfacesPublishTheirGround`. Replace it; do not keep it beside the new one.
- Nothing else. `Color` accessors such as `palette.stage` survive: `.listRowBackground`, `NSColor(…)`, and button fills still read them.

## Slices

1. Optional token in `Ground.swift` + the two `WorkPaletteTests` cases.
2. New pattern + pattern test; watch it fail on exactly the 14 sites.
3. Fix the 14 sites; test passes.
4. DESIGN.md:69; screenshots.

## Not in this change

- `.listRowBackground(palette.<ground>)`, about 22 Mobile sites, including `MobileRepositoryPicker` rows on `surface` and `background` that may hold inputs. Publishing there can change Mobile selection tints and the `MobileListSearch` bar, so it needs Simulator captures on the `mobile` flow.
- Closure and shape forms the line rule cannot see: `.background { … }` bodies and `.fill(palette.codeWell)` (`MarkdownBlocks.swift:259`, `SettingRow.swift:61`).
- Making the mistake unspellable by removing the ground `Color` accessors from `LoopflowPalette`. Worth it only after the two items above, which are their remaining legitimate callers.

Wave placement: Task already sits in `flow`.
