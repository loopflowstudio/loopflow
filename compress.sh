set -eu
logs=.lf/scratch
sim=$(uv run python scripts/test_ios.py --action prepare-simulator 2>"$logs/compress-boot.log")
echo "$sim"
trap 'xcrun simctl shutdown "$sim"; xcrun simctl delete "$sim"' EXIT
uv run python scripts/test_ios.py --action test-without-building --simulator "$sim" \
-only-testing:LoopflowiOSTests/SessionChatTests/testAgentsJumpScrollsToActiveTile \
-only-testing:LoopflowiOSTests/SessionChatTests/testJumpWithoutAnActiveTileScrollsOnlyIfThereIsAnAgentsHeading \
-only-testing:LoopflowiOSTests/SessionChatTests/testLinkBeforeWorkListRestoresAncestorsAndBackUpdatesScope \
-only-testing:LoopflowiOSTests/SessionTerminalTests/testTerminalTapChoosesFileOrDiffFromTheReportedDirectory \
-only-testing:LoopflowiOSTests/SessionTerminalTests/testTerminalLinkNoticeAndFileSheet \
-only-testing:LoopflowiOSTests/SessionTerminalTests/testOpeningSheetWhileReplyStallsLeavesOriginalInChat \
-only-testing:LoopflowiOSTests/SessionTerminalTests/testReplyFieldKeepsRejectedTextAndShowsDisconnectedCopy \
-only-testing:LoopflowiOSTests/SessionTerminalTests/testCloseWithReplyStalled \
-only-testing:LoopflowiOSTests/MachineThemeTests/testWorkDiffViewRendersDiffSurfaceAcrossThemes \
> "$logs/compress.log" 2>&1 || { grep -E 'error:|failed' "$logs/compress.log" | tail -20; exit 1; }
grep -E 'Executed |TEST .*SUCCEEDED' "$logs/compress.log" | tail -3
screens=$(mktemp -d "$logs/screens/compress.XXXXXX")
uv run python scripts/test_ios.py --action test-without-building --simulator "$sim" --screenshots --output "$screens/head" \
-only-testing:LoopflowiOSTests/SessionChatTests/testModelFilterTakesKeyboardFocus \
-only-testing:LoopflowiOSTests/SessionChatTests/testWorkScopesAcrossThemes \
-only-testing:LoopflowiOSTests/SessionTerminalTests/testReplyFieldDisablesAutocorrectionAndAutocapitalization \
> "$logs/compress-screens.log" 2>&1 || { grep -E 'error:|failed' "$logs/compress-screens.log" | tail -20; exit 1; }
grep -E 'Executed |TEST .*SUCCEEDED' "$logs/compress-screens.log" | tail -3
mkdir "$screens/base"
cp "$logs"/screens/base/{model-filter,terminal-reply,work-*}.png "$screens/base/"
uv run python scripts/diff_screenshots.py "$screens/base" "$screens/head"
