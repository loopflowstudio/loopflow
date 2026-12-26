# LOO-796 open questions

Updated during kickoff on 2026-12-25 after code and runtime probes. Questions 3, 4, 6, and 7 from design were answered by probes and folded into `plan.md`; the reversible assumptions below remain.

1. **Does "host/server replacement" include relaunching Desktop itself?** Assumed no: it means replacing the local server / relay host under a running Desktop. Persisting Mac drafts across a Desktop quit/relaunch carries a duplicate-send hazard if another seat claimed and sent the draft while offline; left as a follow-up Task that pairs on-disk drafts with confirmed draft revision + flush-on-submit.

2. **An ended Session in TUI mode keeps its final screen** under `"Session ended."` until the person switches to Chat or leaves the page (rather than auto-swapping to Chat). Reversible in one check on `GhosttyMetalView.handleSurfaceClose` / `WorkSessionPresentation`.

3. **LOO-779 and LOO-719 were abandoned.** The brief defers the native restoration matrix to LOO-779. This PR covers the reading, selection, copy, draft, and focus behavior inside this Task's proof and leaves the broader restoration matrix unowned.

4. **Raw `.shell` test fixtures vs uniform `LF_SERVER_STATUS`.** Opening `ServerConnection` uniformly for `.session` and `.shell` in `GhosttyMetalView.createSurface` requires adding the 1-line `connected` status handshake (matching `echoingSessionRelay`) to the raw `.shell` Ghostty tests (`GhosttyTerminalInputTests`, `GhosttyModifierInputTests`, `TerminalFeedbackTests`, `WorkFixtureTransport.shellAttachment`) rather than adding a production flag. Reversible if we prefer gating `ServerConnection` on `GhosttyTerminalView` only.

5. **A terminal whose relay dies without reporting `ended` keeps its screen** under `"Terminal disconnected."` with Reattach / reopen, the same as a reported end (concept review, 2026-12-25). Previously such exits freed the surface and showed a text excerpt. Reversible in `GhosttyMetalView.handleSurfaceClose`.

6. **Desktop persistent line watches signal an outage in-band only**; `SessionTranscriptStore.reconnecting` is deleted rather than guarded. Rests on the ordering test in Pass 1; if it fails, keep the handler with the idempotence guard.

7. Pass 2 follows docs/sessions.md for Session exits. Keep the screen and use the existing Chat switch to leave. There is no Session reopen action, and executing a fresh Session open could restart a provider. Shell gets New shell or Reattach. Rust supplies shell-specific status messages. Treat only an owner-specific not-found as ended, since a missing peer route does not establish an exit.

8. With no selection, Shift–Page Up/Down scrolls while input is paused. With a selection it keeps Ghostty's existing adjust_selection binding. Connected key routing stays unchanged.

9. The native reconnect proof uses a second Ghostty surface running lf session resume in the private fixture. Offscreen windows never become key, so the test sends Ghostty the same focus change as AppKit and separately checks the actual first responder throughout.

10. Compression keeps automatic Desktop recovery pinned to the original owner. Only the ordinary CLI may follow a different running terminal after losing a launch race. Keep Mobile's separate watch policy.

- CI repair uses the SDK's explicit IOSurface-to-IOSurfaceRef bridge. A focused Core Image capture on local Xcode 26.2 verifies the conversion. The macOS CI runner will verify the full Swift target.

- CI repair for #2269 keeps the private `lf` server fixture for the real recovery reading. The test controls when the status probe reports readiness so it can observe the outage before releasing recovery.
