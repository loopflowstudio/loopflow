# LOO-1062 open questions

Assumptions taken headless; each is reversible.

1. **`diff-added` / `diff-removed` are left out.** They exist nowhere at HEAD
   (the brief lists them as a rule the catalogue follows). Adding them is two
   new roles across 24 built-in files, `scripts/theme_catalogue.py`, and
   `ThemeEditor`. Options: (a) separate Task, paired with the changed-word
   contrast observation (3.5:1 in 22/24 built-ins); (b) fold into this PR;
   (c) leave diffs on `successTone` / `failureTone`. Taken: (a), not filed.

2. **Default `foreground` is repaired too**, not only cursor and selection.
   22 bundled Ghostty themes sit under 4.5:1 (Alien Blood 4.13:1) and would stay
   refused otherwise. The nudge is small (`#637D75` → `#6B847C`) and listed.
   Alternative: lower the bar for a file's own default text and leave it as
   authored.

3. **Only stated terminal keys emit `Repaired:` diagnostics.** Omitted
   `cursor-text` and `selection-foreground` are derived cleanly against their
   final fill (after accent cursor and foreground repair) and stay under
   `Derived:` rather than logging a repair of a fallback Loopflow invented.
   Alternative: repair defaults and log `Repaired:` on omitted keys too.

4. **Repair happens on every partial read**, so themes in
   `~/.config/ghostty/themes` apply quietly from their cards; the `Repaired:`
   list displays on **Import file…** in `ThemeEditor`. Taken: quiet cards,
   `ThemeLibrary` unchanged. Alternative: store diagnostics on `ThemeLibrary`
   and display them when clicking **Customize** on a Ghostty-folder theme.

5. **Invisible cursor and selection fills stay as authored** (40 cursors under
   3:1, 62 selection fills under 1.25:1, Everblush at 1.00). Accent cursor
   applies only when the file omits `cursor-color`. Alternative: also replace a
   stated cursor under 3:1 against the background with `accentInk`.

6. **Four bundled themes still put text under 4.5:1 on a selected diff line**
   (`Grass` 3.75:1, `Blue Dolphin` 4.05:1, `Fairyfloss` 4.17:1, `Hot Dog Stand`
   4.20:1): `text` is already pure white or black on those mid-tone grounds.
   Fixing them means lowering `ChatTurnDiffCard`'s 24% focus tint or shifting
   the app ground farther from the terminal background. Left as-is.

7. **The focus-on-selected-row rule is not added to `readabilityErrors`.**
   Adding it would refuse personal themes saved from earlier imports (whose
   explicit `loopflow-work-selected-fill` fails around 1.5:1). Taken: unit tests
   hold the rule for built-ins and fresh derivations.

8. **Accent cursor only where the file omits `cursor-color`** reaches none of
   the 463 themes bundled with Ghostty (measured at HEAD: every one states all
   four cursor and selection keys). Kept as planned because the brief asks for
   it and sparse hand-written files get it. See question 5 for the variant that
   would reach real themes.


9. Use the existing contrast search when 18% is too little for Work selection
   on saturated blue. The planned 7% fallback yielded only 1.03:1 there.
   Derive app roles directly from background, repaired foreground and indexed
   colors so no temporary terminal cursor or selection values are needed.

10. Import immediately recolors the window. To inspect all three requested
    palettes, the offscreen Settings fixture pinned each host palette around
    the same real Ghostty.app import, then rendered the actual Catppuccin Latte
    preview at minimum window size and its card after Apply in a temporary home.

11. Kept the public GhosttyThemeMapping.palette(_:, appearance:) call in
    LoopflowDesign for Swift package clients. Imports use only the three
    color inputs needed before cursor and selection defaults are known.
