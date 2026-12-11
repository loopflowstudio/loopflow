#!/usr/bin/env bash
# Prove the AttributeGraph zero-cycle acceptance criterion for the Mac surface
# (W2-178). Launches the built app, captures its unified-log stream, and fails if
# any "AttributeGraph: cycle detected" line appears while you exercise the
# interaction matrix.
#
# SwiftUI reports dependency cycles to the unified logging system (os_log) and
# can also print them to the app's stderr. Capture both, including startup,
# using the test executable's path to exclude the installed app's log events.
#
# Usage:
#   scripts/check_attributegraph_cycles.sh [--repo <path>] [--seconds N]
#
# Exercise the window during capture.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
SECONDS_TO_CAPTURE=15
TARGET_REPO="$REPO"

while [ $# -gt 0 ]; do
  case "$1" in
    --repo) TARGET_REPO="$2"; shift 2 ;;
    --seconds) SECONDS_TO_CAPTURE="$2"; shift 2 ;;
    *) echo "unknown arg: $1"; exit 2 ;;
  esac
done

# The Xcode build bundles this checkout's lf at Contents/MacOS/lf, which the
# app requires (it never falls back to PATH). Same derived data as the
# screenshot pipeline; it leaves an installed Loopflow Dev.app alone.
APP="$REPO/swift/.build/xcode-derived-data/Build/Products/Debug/Loopflow.app"
BIN="$APP/Contents/MacOS/Loopflow"
echo "Building Loopflow.app…"
( cd "$REPO/swift" && xcodegen generate >/dev/null && xcodebuild build \
    -project LoopflowSwift.xcodeproj -scheme LoopflowMac -destination 'platform=macOS' \
    -derivedDataPath .build/xcode-derived-data -disableAutomaticPackageResolution \
    CODE_SIGNING_ALLOWED=YES CODE_SIGNING_REQUIRED=YES CODE_SIGN_STYLE=Manual \
    CODE_SIGN_IDENTITY=- DEVELOPMENT_TEAM= >/dev/null )

LOG="$(mktemp -t lf_attributegraph.XXXXXX.log)"
LOG_PATH=${BIN//\\/\\\\}
LOG_PATH=${LOG_PATH//\"/\\\"}
/usr/bin/log stream --style compact --predicate "processImagePath == \"$LOG_PATH\"" >>"$LOG" 2>&1 &
LOG_PID=$!
sleep 1.5

"$BIN" --repo "$TARGET_REPO" >>"$LOG" 2>&1 &
APP_PID=$!

echo "App launched (pid $APP_PID). Exercise the matrix now:"
echo "  cold launch · open a Work · open a conversation · refresh · open a sheet/dialog"
for ((s=SECONDS_TO_CAPTURE; s>0; s--)); do printf "\r  capturing… %2ds " "$s"; sleep 1; done
printf "\n"

kill "$APP_PID" 2>/dev/null || true; wait "$APP_PID" 2>/dev/null || true
sleep 1
kill "$LOG_PID" 2>/dev/null || true; wait "$LOG_PID" 2>/dev/null || true

COUNT="$(grep -iEc 'cycle detected|AttributeGraph' "$LOG" || true)"
echo "Captured $(wc -l <"$LOG") log lines; AttributeGraph/cycle mentions: $COUNT"
if [ "$COUNT" -gt 0 ]; then
  echo "FAIL — AttributeGraph cycles detected:"
  grep -im 10 -E 'cycle detected|AttributeGraph' "$LOG"
  echo "log: $LOG"
  exit 1
fi
echo "PASS — zero AttributeGraph cycles across the captured window."
rm -f "$LOG"
