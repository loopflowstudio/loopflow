# LOO-1131 open questions

Drafted headless; each records the assumption `.lf/scratch/plan.md` took.

1. **One tap or two for web/mail links?** Plan: two — first tap posts a
   `Notice` naming the punycoded host[:port]+path (or mailto path) with
   **Open link**; second tap calls `openURL`. In-app destinations (checkout
   file sheet, `loopflow://` Work) open on the first tap. Alternative: open
   every link on one tap (risks accidental app switches on ~16 pt rows and
   hides OSC 8 targets). Changing it is one branch in
   `TaskWorkspaceView.openTerminalLink`. Chat already opens agent-written
   links, hidden targets and app schemes included, on one tap
   (`SessionChatView`'s `OpenURLAction`), so the Task screen has two rules
   until one of them moves.

2. **Notice six-second lifetime?** Plan: keep `NoticeCenter.eventLifetime`
   unchanged (6 s). Tapping a link again refreshes the timer (same key
   `"terminal-link"`).

3. **±1 row touch slop.** Plan: probe the exact tap point in `terminal`
   coordinates first, then one `rowHeight` above and below. Easy to drop to
   exact-point only if dense link output causes mis-taps.

4. **Port and root-slash formatting in `Notice` `shown` text.** Plan: show
   `encodedHost` + optional `:port` + path (omitting a lone `"/"`), and `path`
   for `mailto:`. Drops query/fragment to keep the one-line Notice readable on
   375–390 pt widths while preserving host/port identity.

5. **File link closes the raw terminal via `MobileDeckView`.** Existing
   `MobileDeckView` closes `terminal` whenever any sheet presents
   (`.onChange(of: sheet.top != nil)`). Plan keeps that behavior (releasing the
   grid takeover while reading the file sheet) rather than adding a special
   sheet-retention mode.

6. **Links while a program tracks every mouse move (DEC mode 1003).** Plan:
   do not probe, so no link is tappable there and a touch still sends nothing.
   Asking Ghostty what is under the finger moves a pretend mouse, and in mode
   1003 the program receives that move (read in Ghostty source at `0149fd7`;
   pass 1 proves it at the pin and deletes the guard if no bytes arrive).
   Alternative: probe anyway and let the program see one hover move per tap.
   Changing it is one guard in `GhosttySurfaceView.linkTarget(at:)`.

7. **File link with no line.** Plan: open the page a Chat file reference opens
   (`.fileReference`: a changed file shows its diff), so tapping a path means
   the same thing in Chat and the terminal. A link with `#L12` opens the file
   at that line. Alternative: always open the file. One expression in
   `TaskWorkspaceView.openTerminalLink`.

## Resolved by probe (no longer open)

- **GhosttyKit iOS `GHOSTTY_ACTION_MOUSE_OVER_LINK`:** Proven live on iOS
  Simulator (`GhosttyKit-a60e9e2-lf8`): `link-previews = true` and
  `mouse-shift-capture = never` load with 0 diagnostics; `mouse_pos` takes
  UIKit points and answers `GHOSTTY_ACTION_MOUSE_OVER_LINK` synchronously with
  `GHOSTTY_MODS_SUPER` (and `SUPER | SHIFT` under mouse capture with 0 bytes on
  `onWrite`).
- **Bare paths in Ghostty at this pin:** Proven live on iOS Simulator that
  Ghostty reports both `swift/Foo.swift:42` and `/tmp/abs.txt` from the hover
  probe. Relative-path and `path:line` parsing in `TerminalHyperlink` remains a
  separate cross-platform follow-up because `TerminalHyperlinkTests` explicitly
  asserts relative paths are refused today.
