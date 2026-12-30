# Open questions — 7ea427

## Direct-catch sites the Task list does not name

The brief lists ~10 sites. These also store `error.localizedDescription` and render it via
`InlineCallout(machine:, tone: .failure)`:

- `LoopflowApp.swift:347` "Work did not open." (`openingError`, `:300`)
- `RepositoryCheckout.swift:50` "Couldn’t update checkout" (`:117`)
- `SettingsTargetPicker.swift:59` "Launch targets unavailable" (`:68,77`)
- `MachineConnections.swift:73` "Connections unavailable" (`:131`), and `:53` health detail
- `WorkMemoryView.swift:147` "Memory delivery status did not load."
- `ThemeChooser.swift:20,23` via `AppearanceStore` (eight catch sites, some prefixing a path)
- `MobileSettings.swift:54`, `RepositorySetup.swift:117` (`hub.error`)

Assumption taken: this Task migrates the named list only; the plan's closing grep expects these to remain.
Recommendation: one follow-up Task for the rest, after which `InlineCallout(machine:)` serves only non-error
text. Folding them in here is cheap for all but `AppearanceStore` — say so and implement can take them.

## Assumptions (reversible)

- `PrBody.unavailable(reason:)` and transcript `.unreadable(reason:)` are tagged `.machine`. Both are raw
  Machine output today; if the Machine starts authoring those as sentences, the tag flips at two lines.
- The chat turn-diff failure is not given its own snapshot scene.
- Snapshot fixtures for session-feed and shell-close failures change their thrown errors to show the split;
  those two PNG baselines will differ.
