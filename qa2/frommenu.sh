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
tap -x 347 -y 44
tap --label 'Complete Work'
snap "$1" question
tap -x 168 -y 223
snap "$1" notice
tap --label Undo
tap -x 50 -y 642
snap "$1" list
