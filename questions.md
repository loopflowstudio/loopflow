# Open questions — 7ea427

Nothing here blocks implementation.

## Assumptions (reversible)

- **Scope follows the rule, not the Task's line list.** A caught `Error` reaches its view as `FailureText`. Six
  catch-fed sites the list missed (`LoopflowApp` opening error, `RepositoryCheckout`, `SettingsTargetPicker`,
  `MachineConnections` ×2, `MobileSetup`) are folded into this Task; `AppearanceStore` is the one left behind
  and is recorded under `## Deferred findings` in `plan.md` with its cost. To shrink back to the named list,
  drop the six rows marked in the plan's surfaces table.
- `MachineConnectionHealth`'s two Desktop-authored reasons ("Not answering; last read …", "Machine … is no
  longer registered") become `.sentence` and move from mono to Atkinson `meta`.
- `PrBody.unavailable(reason:)` and transcript `.unreadable(reason:)` are tagged `.machine`. Both are raw
  Machine output today; if the Machine starts authoring those as sentences, the tag flips at two lines.
- The chat turn-diff failure is not given its own snapshot scene.
- Snapshot fixtures for session-feed and shell-close failures change their thrown errors to show the split;
  those two PNG baselines will differ.
- During compress, paired read results and failures use the existing `Reading` type in Work details, chat and PR summaries. PR retries still clear the previous read. Work and chat retain the last success. A failed follow-up keeps its submission and error together until the note changes.
- The follow-up retry test now simulates `outcome_unknown`. The old test failed on Atkinson guidance because it expected a machine font for an authored sentence. The new test checks guidance, the diagnostic font and request reuse.
