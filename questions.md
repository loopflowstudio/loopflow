# Open assumptions — 6acf8c

Headless design; each is a one-line reversal.

1. **Dark themes drop to 0.22 too.** The brief says "soften `palette.shadow` on light themes"; `DESIGN.md:88` gives the recipe for both (`0.12` light / `0.22` dark), and the opaque shadow is also a visible black glow on Loopflow Dark. Chosen: follow the documented recipe for both. If the dark captures show the pill losing its lift, keep dark opaque: `isDark ? 1 : 0.12`, and correct `DESIGN.md:88`.

2. **Radius and border stay as they are.** `DESIGN.md:88` says `blur: 8` and `1 pt borderStrong`; the Notice has SwiftUI `radius: 8` (roughly twice that spread) and `palette.border`. The brief names only opacity. If the Light capture at 0.12 still reads wide rather than tight, the next lever is `radius: 4` in `Notice.swift:159`, not a lower opacity.

3. **This Run is on the `desktop` flow, but the visible change is iPhone-only.** Desktop windows show AppKit's panel shadow, not `palette.shadow`. The plan's verification runs the Simulator captures from this flow; the Desktop screenshot step can only confirm no change.
