#!/bin/zsh
set -eu
xcodegen generate --spec swift/ios.yml
device=$(xcrun simctl create "b998f9-chat-$$" com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro com.apple.CoreSimulator.SimRuntime.iOS-26-2)
cleanup_chat_simulator() {
  xcrun simctl shutdown "$device" || true
  xcrun simctl delete "$device"
}
trap cleanup_chat_simulator EXIT
xcrun simctl bootstatus "$device" -b
xcodebuild test -project swift/LoopflowMobile.xcodeproj -scheme LoopflowiOS -destination "platform=iOS Simulator,id=$device" -derivedDataPath swift/.build/ios -skipPackagePluginValidation -parallel-testing-enabled NO -jobs 2 CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- \
-only-testing:LoopflowiOSTests/SessionChatTests/testRestoredSteerResendsFromTheSharedComposerOnlyWhenLive \
-only-testing:LoopflowiOSTests/SessionChatTests/testDismissInTheSharedComposerClearsThePersistedSteer \
-only-testing:LoopflowiOSTests/SessionChatTests/testForgettingTheMachineRemovesItsSavedChat \
-only-testing:LoopflowiOSTests/SessionChatTests/testWakingChatShowsCachedRowsAndHoldsAnUnsentDraft
