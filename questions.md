# LOO-1062 open questions

Assumptions taken headless; each is reversible.

1. **`diff-added` / `diff-removed` are left out.** They exist nowhere at HEAD
   (the brief says the catalogue follows them). Adding them is two new roles in
   24 files, the editor and the generator. Options: (a) separate Task, with the
   changed-word contrast finding (3.5:1 in 22 built-ins) as its reason;
   (b) fold into this PR; (c) leave diffs on the status fills. Taken: (a), not filed.

2. **Default text is repaired too**, not only cursor and selection. 22 bundled
   themes sit under 4.5:1 (Alien Blood 4.13:1) and would stay refused otherwise.
   The nudge is small (`#637D75` → `#6B847C`) and listed. Alternative: lower the
   bar for a file's own default text and leave it as authored.

3. **Repair happens on every read of a partial file**, so themes in
   `~/.config/ghostty/themes` apply from their cards without a repair line; the
   list shows on Import and on Customize only if the store keeps it. Taken:
   quiet cards. Alternative: carry the lines on `ThemeLibrary` and show them
   when Customize opens, or in the "Theme saved" notice.

4. **Invisible cursors and selections stay as authored** (40 and 62 of 463).
   The brief's "cursor in the theme's accent" could instead replace a cursor
   under 3:1 against the background. Taken: accent cursor only when the file
   states none.

5. **Four bundled themes still put text under 4.5:1 on a selected diff line**
   (Grass 3.75:1): the text is already at pure black or white. Fixing them means
   lowering the 24% focus tint for those grounds. Left.

6. **The new focus-on-selected-row rule is not in `readabilityErrors`.** Adding
   it would refuse personal themes saved from earlier imports (their stated
   fill fails at about 1.5:1). Taken: a test holds the rule for built-ins and
   fresh derivations.
