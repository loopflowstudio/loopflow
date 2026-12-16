set -eu
q=.lf/scratch/qa2
device=$(xcrun simctl create "b998f9-review-$$" com.apple.CoreSimulator.SimDeviceType.iPhone-SE-3rd-generation com.apple.CoreSimulator.SimRuntime.iOS-26-2)
cleanup_mobile_simulator() {
  xcrun simctl shutdown "$device" || true
  xcrun simctl delete "$device"
}
trap cleanup_mobile_simulator EXIT
echo "$device" > "$q/device"
xcrun simctl bootstatus "$device" -b > "$q/reopen-boot.log"
zsh "$q/reopen.sh" reopenthemes
zsh "$q/selected.sh" publishreview
zsh "$q/previews.sh" publishreview
