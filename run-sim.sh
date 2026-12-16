#!/bin/zsh
set -eu
xcodegen generate --spec swift/ios.yml
device=$(xcrun simctl create "b998f9-ui-$$" com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro com.apple.CoreSimulator.SimRuntime.iOS-26-2)
cleanup_mobile_simulator() {
  xcrun simctl shutdown "$device" || true
  xcrun simctl delete "$device"
}
trap cleanup_mobile_simulator EXIT
xcrun simctl bootstatus "$device" -b
typeset -a testargs
for selector in "$@"; do testargs+=("-only-testing:LoopflowiOSTests/$selector"); done
xcodebuild test -collect-test-diagnostics never -project swift/LoopflowMobile.xcodeproj -scheme LoopflowiOS -destination "platform=iOS Simulator,id=$device" -derivedDataPath swift/.build/ios -skipPackagePluginValidation -parallel-testing-enabled NO -jobs 2 CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- "${testargs[@]}"
