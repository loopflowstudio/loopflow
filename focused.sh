set -e
uv run python scripts/test_ios.py --action test-without-building --simulator "$(cat .lf/scratch/sim)" \
-test-iterations 5 -run-tests-until-failure \
-only-testing:LoopflowiOSTests/MachineThemeTests \
-only-testing:LoopflowiOSTests/SessionChatTests/testModelFilterTakesKeyboardFocus \
-only-testing:LoopflowiOSTests/SessionChatTests/testWorkScopesAcrossThemes \
-only-testing:LoopflowiOSTests/SessionChatTests/testReviewLinkDownHidesBannerAndRestoresPeerAway
