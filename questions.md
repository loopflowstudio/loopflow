# Decisions for 3ff70f

- Resolved (concept-review): Split `SessionNotice.tone` by `Reason` — clean session feed EOF (`machine: nil`) stays `.neutral`, while thrown stream errors (`machine: error.localizedDescription`) use `.failure`, matching `DESIGN.md` and every other `machine:` error callout in the codebase. Reversible 1-line computed property; supersedes kickoff's earlier assumption that both cases stay `.neutral`.
- Resolved (concept-review): Use `SessionStatus.title` (`"Session “\(title)” unavailable"` / `"Session “\(title)” feed closed"`, falling back to `"Session unavailable"` / `"Session feed closed"` when blank) instead of interpolating raw `address.id` (`LfSessionId`) into Atkinson prose. Reversible UI copy; aligns with `DESIGN.md` and `WorkSessionPane.sessionLabel` / `WorkDetailView.sessionLine`.
- Resolved: `ThemeEditor.swift:75` (`detail: $0`) reads `AppearanceStore.draftErrors` (`theme.readabilityErrors`), which are Loopflow-authored contrast validation sentences, not machine bytes — stays on `detail:`.
- Implement chose one computed `SessionNotice.callout` for both renderers. A single switch keeps the sentence, tone and optional machine error together.
- Compress removed the PR success seed. Only the revert scene requests a PR. `ReviewContents.selection` keeps the other scenes on a page, a list or an empty state.
- A session keeps its last reading when its stream ends. Store both in one feed entry so a fresh reading clears the interruption and pruning drops both together.
- The revert screenshot also showed an unrelated missing Work error where the fixture supplied proof. Explicit proof for a landed row now takes precedence over active Work lookup in the test transport. Capture waits for the receipt and Offline alongside the original form and list checks.
- Review tests verify the rendered mono face using the mounted accessibility tree. This exercises the actual async reads and submissions without inspection hooks on private SwiftUI state.
