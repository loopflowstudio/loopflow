# Open questions — a21d45

Assumptions taken headless; each is reversible before implementation.

1. **Keep the click, or reconnect automatically?** When exactly one candidate exists and the old path is gone, the evidence is the same one `lf` already acts on when a command runs inside the moved checkout (`reconnect_current`). The plan keeps a click because a served read must not write and the Task asks for one-click Reconnect. A server-side sweep that reconnects unambiguous moves would remove the row entirely.

2. **Scan scope.** Only `repo_root`. A rename outside the portfolio folder still needs **Locate…**. Scanning the old path's parent was set aside for the privacy-prompt risk under `~`; an allowlisted variant (parent only when it is not the home directory) is possible.

3. **Protocol revision 38.** The plan bumps it so an old peer reads `incompatible`. #2248 changed `portfolio.set` without a bump and relied on the release note alone; if that is the preferred pattern, drop the bump.

4. **Sentence wording.** `Checkout missing at X. Found at Y.` is draft copy. It also flows into the Run-start refusal only if the follow-up is taken.

5. **Several candidates.** Drafted as one line per path, each with **Reconnect**. This only happens when a Git directory was copied; a single **Reconnect** that is hidden in that case (leaving **Locate…**) is simpler if the case is too rare to draw.

6. **Removed registrations.** A checkout forgotten with **Remove** reports no candidates, on the reading that forgetting was deliberate. **Add repo** still restores it.
