set -eu
q=.lf/scratch/qa2
U=$(cat "$q/device")
snap() {
    sleep .68
    xcrun simctl io "$U" screenshot "$q/$1-$2.png"
}
tap() {
    axe tap --udid "$U" "$@"
    sleep .5
}
for i in {1..160}; do
  if grep -q 'testTouchParent.*started' "$q/$1.log" 2>/dev/null; then break; fi
  sleep 0.5
done
sleep 1
tap --id mobile-tab-work
tap -x 144 -y 286
tap -x 347 -y 44
tap --label 'Complete Work'
snap "$1" question
tap -x 168 -y 235
snap "$1" notice
tap --label Undo
tap -x 50 -y 642
snap "$1" list
