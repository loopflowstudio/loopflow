#!/bin/zsh
set -eu
dir=$PWD/.lf/scratch/qa2
name=$1
shift
device=$(cat "$dir/device")
xcodegen generate --spec swift/ios.yml
typeset -a args
for sel in "$@"; do args+=("-only-testing:LoopflowiOSTests/$sel"); done
rc=0
xcodebuild test -collect-test-diagnostics never -project swift/LoopflowMobile.xcodeproj -scheme LoopflowiOS -destination "platform=iOS Simulator,id=$device" -derivedDataPath swift/.build/ios -skipPackagePluginValidation -parallel-testing-enabled NO -jobs 2 CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- -resultBundlePath "$dir/$name.xcresult" "${args[@]}" > "$dir/$name.log" 2>&1 || rc=$?
grep -E 'error:|Executed |TEST (SUCCEEDED|FAILED)' "$dir/$name.log" | tail -14
xcrun xcresulttool export attachments --path "$dir/$name.xcresult" --output-path "$dir/$name"
exit $rc
