# LOO-796 open questions

Assumptions taken headless on 2026-12-25; each is reversible.

1. **Does "host/server replacement" include relaunching Desktop itself?** Assumed no: it means the local server (and the relay's host process) being replaced under a running Desktop. If a Desktop relaunch counts, the Mac needs an on-disk draft, which carries a duplicate-send hazard (a restored draft another seat already claimed and sent). Left as a follow-up in the plan.

2. **An ended Session in TUI mode keeps its final screen** under "Session ended." until the person switches to Chat or the Session leaves a fresh projection. Today it swaps to Chat immediately. Assumed the retained screen is wanted, since the brief asks that ended execution be distinguished without clearing the workspace.

3. **Control held elsewhere.** Desktop has a "Sized by … · N views" line and the continuity notice for a draft held by another seat, and no Take back control in Swift (the Wave memory names one). Assumed this Task proves the existing line holds through reconnect and adds no takeover control. Not checked: what the relay's status stream reports to Desktop when a second viewer takes control. If it reports `unavailable`, the bar's copy would be wrong for that case.

4. **Should every Session watch retry forever?** Moving the Session reading, transcript and continuity to `.persistent()` means a pane keeps trying while the server is down, like the Work tree and fleet already do. `.afterBaseline` may exist for a reason not visible in the code (the comment says "a failed live link never chooses a new route"). Persistent retry reopens the same route, so assumed compatible.

5. **LOO-779 and LOO-719 were abandoned.** The brief defers the native restoration matrix to LOO-779. This plan covers only the reading, selection and focus behaviour inside this Task's proof and names the matrix as unowned.

6. **Ghostty read-only.** The plan relies on Ghostty's read-only mode to refuse PTY writes from binding actions while paused. Unverified against the pinned Ghostty; slice 4 starts with that check and falls back to running only scroll, jump and selection actions.

7. The five gaps in the plan were found by reading the code at `b2a9dbae8c`. None was reproduced by running Desktop. Slice 1 starts with a failing test for the first.
