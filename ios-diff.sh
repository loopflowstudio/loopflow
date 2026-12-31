uv run python scripts/test_ios.py --screenshots --output "$1" \
-only-testing:LoopflowiOSTests/SessionChatTests/testChatShowsCheckoutSnapshots \
-only-testing:LoopflowiOSTests/SessionChatTests/testTranscriptFileLinksOpenADiffOrTheWholeFile \
-only-testing:LoopflowiOSTests/SessionChatTests/testWorkSessionPickerBoundsTheMenuButOpensOlderSessionsFromTheFullList \
-only-testing:LoopflowiOSTests/MachineThemeTests/testWorkDiffViewRendersDiffSurfaceAcrossThemes
