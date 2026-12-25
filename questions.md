# LOO-1131 open questions

Drafted headless; each has the assumption the plan took.

1. **One tap or two for web links?** Plan: two — the tap posts a Notice naming
   the destination, **Open link** leaves the app. In-app destinations (file
   sheet, Work) open on the first tap. The alternative is every link opening on
   one tap, as Messages does; it costs wrong-link opens on 17 pt rows and
   hides OSC 8 targets. Changing it is one branch in
   `TaskWorkspaceView.openTerminalLink`.

2. **Is the Notice's six seconds right for a link?** Plan: yes, unchanged. A
   second tap on any link refreshes it (same key).

3. **Row slop.** Plan: a tap that misses probes one row up and one row down.
   If that opens surprising links in dense output, drop to the exact point.

4. **`GHOSTTY_ACTION_OPEN_URL` stays unhandled on the phone.** The Task brief
   names it as the gap; the plan closes the gap without it, because touch
   asks Ghostty what is under the finger instead of clicking. Unverified
   until slice 1 runs on the Simulator: the synchronous answer is proven only
   on the macOS slice.

5. **Do file links show up in practice?** Only absolute paths and `file://`
   OSC 8 links resolve today. Whether Ghostty at the pinned revision reports
   bare relative paths, and what agents actually emit, is unmeasured; the
   relative-path follow-up depends on it.
