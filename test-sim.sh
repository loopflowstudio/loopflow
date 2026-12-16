#!/bin/zsh
set -eu
xcodegen generate --spec swift/ios.yml
device=$(cat .lf/scratch/owned-sim)
typeset -a testargs
for selector in "$@"; do testargs+=("-only-testing:LoopflowiOSTests/$selector"); done
xcodebuild test -project swift/LoopflowMobile.xcodeproj -scheme LoopflowiOS -destination "platform=iOS Simulator,id=$device" -derivedDataPath swift/.build/ios -skipPackagePluginValidation -parallel-testing-enabled NO -jobs 2 CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- "${testargs[@]}"
