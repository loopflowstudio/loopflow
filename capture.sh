set -e
uv run python scripts/test_ios.py --action test-without-building --simulator "$(cat .lf/scratch/sim)" --screenshots --output ".lf/scratch/screens/$1" \
-only-testing:LoopflowiOSTests/SessionChatTests/testModelFilterTakesKeyboardFocus \
-only-testing:LoopflowiOSTests/SessionChatTests/testWorkScopesAcrossThemes \
-only-testing:LoopflowiOSTests/SessionChatTests/testReviewLinkDownHidesBannerAndRestoresPeerAway \
-only-testing:LoopflowiOSTests/MachineThemeTests/testComposerSelectionFollowsTheMachineTheme \
-only-testing:LoopflowiOSTests/SessionTerminalTests/testReplyFieldDisablesAutocorrectionAndAutocapitalization
