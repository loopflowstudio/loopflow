The contrast rule claimed 4.5:1 on every audited ground, but the validator checks a narrower list, and text on selected or hovered rows had no rule. This PR states the grounds `PaletteDefinition.readabilityErrors` checks and adds a row-contrast rule, so a theme author can tell which pairings must pass.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Reconcile DESIGN.md textTertiary selected-row contrast claim with readabilityErrors · 76e568
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

- **Readability grounds listed.** The ≥ 4.5:1 rule now names the grounds checked for `text`, `textSecondary`, and `textTertiary` (`desk`, `background`, `surface`, `surfaceMuted`, `surfaceElement`, `stage`, `stageUnfocused`), plus `textTertiary` on `codeWell`, `commandBarBase`, and `requestTint`. It applies to built-in and personal themes.
- **Row contrast added.** Text on hoverable or selectable rows uses `text` or `textSecondary`. `textTertiary` is reserved for separators and glyphs. Over `selectionFill` on `desk`, `stage`, or `stageUnfocused`, `text` and `textSecondary` need 4.5:1 and tone inks need 3:1.
- The second commit splits the single rule into these two bullets.

## User interface changes

None.

## Model changes

None.

## Risks and checks

- CI repair: the Review integration test now stops its server before completing and pruning the fixture, so startup maintenance cannot compete for the worktree lease. It restarts the server to verify the retained pages.
- Every clause in the updated bullets was verified against `PaletteDefinition.readabilityErrors` (`swift/LoopflowDesign/Tokens/BrandColors.swift:143-190`), `WorkPaletteTests.contrast` (`swift/LoopflowTests/WorkPaletteTests.swift:11-88`), and all 24 bundled theme files (21/24 fail 4.5:1 for `textTertiary` on selected rows, worst 3.65:1; 10/24 on hovered rows, worst 4.14:1; zero readable words on selectable/hoverable rows use `textTertiary`).
- `scripts/check_repo_rules.py` and `scripts/check_architecture.py` pass locally.
