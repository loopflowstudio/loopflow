set -eu
logs=.lf/scratch
uv run python scripts/test_ios.py --action build-for-testing > "$logs/probe-build.log" 2>&1 || { grep -E 'error:|warning:' "$logs/probe-build.log" | head -24; exit 1; }
uv run python scripts/test_ios.py --action test-without-building --simulator "$(cat "$logs/sim")" -only-testing:LoopflowiOSTests/UntilProbe/testStopsAtCaller > "$logs/probe.log" 2>&1 && exit 1
grep -E 'error:|UntilTimeout|reached|Executed 1 test' "$logs/probe.log"
