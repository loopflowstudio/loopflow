# Assumptions (headless kickoff)

1. **No Swift UI changes on `code` flow**: This Task runs on the `code` flow rather than `desktop`/`mobile`. Only the non-UI wire mirror (`swift/Loopflow/Services/ServerProtocol.swift`, `swift/LoopflowMobile/RemoteMobileClient.swift`, `swift/LoopflowTests/ServerProtocolTests.swift`) is updated for protocol revision 75 (`SessionOpen.take_over`). Both Desktop (`LF_SERVER_STATUS` ended banner) and Mobile (`TerminalLink` non-`outcome_unknown` `ServerError` handler) already display the `Conflict` refusal sentence with `--take-over` / `--fork` guidance. If an interactive "Take over" confirmation button is wanted in Desktop/Mobile views, file a follow-up `desktop`/`mobile` Task.
2. **Retention diagnostic wording**: Generalized `task_retirement.rs`'s `VIEWED` reason string from `"Retained by an open Task Session viewer"` to `"Retained by an open Task terminal viewer"` since Workspace shell viewers now hold Task retirement alongside Session viewers.
3. **Adoption reconnect grace**: Set `VIEWER_RECONNECT_GRACE` to 10s (monotonic `Instant`) for previously-viewed terminals adopted across a server restart, matching `HEARTBEAT_INTERVAL` and comfortably covering `reconnect_held` (100ms–2s backoff) and Desktop's `Status::connect` retries without stalling cleanup when a viewer truly died while the server was down.
4. **Close cause instead of `force`** (concept review, reversible): `CloseNotice` carries `cause: CloseCause` and the host derives the sentence and whether viewers hold the close. Same held-terminal revision bump as the `force: bool` it replaces; switching back is a rename.
5. **Unknown stays unknown** (concept review, reversible): when the host cannot be asked about a stale `Viewed`, the old 30s rule applies, including while the server is still replaying. The host's `Busy` and the deletion blockers protect that window, so "replaying" is not read as "viewed".
6. **Idle query and close-notice queue left alone** (concept review, reversible): `session_idle.rs` and `Hosted.close_notice: Option` stay as they are; neither change protected a viewer.

7. **Abandonment** follows the documented immediate cleanup for unviewed Workspace shells. The direct path in `ops/task/lifecycle.rs` bypasses the completion sweep, so it now uses the same host refusal and waits for shell job settlement before removing the checkout.
8. **Restart** preserves the last store observation when registering a lifetime watcher. Registration used to write an empty hold, racing adoption. A failed read logs a warning and leaves the prior hold unknown.

9. **Explicit consent lasts one invocation.** Resume, fork, and takeover are exclusive modes. The SSH JSON relay forwards consent only to the immediate viewer. Saved `--prepare` commands stay safe to reuse. The launch lock now covers recording the start as well as checking the client so a refused opening leaves the prior status intact.

10. **Fixture readers.** Cargo groups `dto_fixtures` and `machine_commands` under `--test integration`. Use the DTO module and the two Machine tests that load `sessions.json`. Swift's `SessionActionFixtures.swift` contained only unused helpers, so a typed test in `DTOFixtureTests` now checks both listings against `session_actions.json`.

11. **Abandoned shell settlement.** A close can finish before the cleanup command checks for outstanding jobs. Accept immediate removal after settlement or a retained checkout followed by a scheduled sweep. Advance only the job retry deadline in the fixture.

12. **Compression.** A completed Task whose viewer already cleared its retirement deadline can skip the second conversation check after releasing a missing checkout. Abandonment still checks each conversation so unviewed siblings can close. A close notice lives only for the host pass that received it. The SSH test shares the local fixture's 10-second store observation wait.

# Open, cannot be undone once released

- **Server protocol `MIN_REVISION = 76`** (bumped from 75 after PR #2530 took 75 on `main`): older Desktop, Mobile and CLI builds stop talking to an upgraded server. Proceeding, since `SessionOpen.take_over` has no default by rule and the take-over refusal is recorded direction. Desktop and Mobile get the refusal sentence but no way to confirm until a `desktop`/`mobile` Task adds one.

13. **CI fixture repair.** Keep breakpoint coverage by recording the stopped agent before linking it to the Session. Let startup pruning finish before the abandonment fixture makes its checkout eligible. Use the built CLI explicitly for the wake fixture and pass `--take-over` in the two tests that intentionally move a live Session.
