#!/bin/zsh
set -eu
D=.lf/scratch/qa
U=$(cat $D/device)
for i in {1..100}; do
  if grep -q 'testOfflineWorkRestoresTerminalTextWithoutAttaching.*started' "$D/gesture3.log" 2>/dev/null; then break; fi
  sleep 0.5
done
sleep 1.5
xcrun simctl io "$U" screenshot "$D/start.png"
for i in {1..7}; do
  axe swipe --udid "$U" --start-x 190 --start-y 204 --end-x 190 --end-y 78 --duration 0.1 --delta 5 --post-delay 0.35
done
sleep 1
xcrun simctl io "$U" screenshot "$D/end.png"
for i in {1..7}; do
  axe swipe --udid "$U" --start-x 190 --start-y 78 --end-x 190 --end-y 204 --duration 0.1 --delta 5 --post-delay 0.35
done
sleep 1
xcrun simctl io "$U" screenshot "$D/top.png"
axe tap -x 325 -y 90 --udid "$U"
sleep 0.5
xcrun simctl io "$U" screenshot "$D/dismiss.png"
