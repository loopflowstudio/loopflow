#!/bin/zsh
set -eu
export LOOPFLOW_TEST_LF=$PWD/target/debug/lf
export CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
swift build --build-tests --package-path swift --jobs 2 > .lf/scratch/qa2/build.log 2>&1 || { tail -22 .lf/scratch/qa2/build.log; exit 1; }
scripts/test_desktop.sh --skip-build --jobs 2 --filter 'MobileReadyTests|MobileControlConnectionTests|PendingChangesTests|ChatCheckpointTests|TerminalRepliesTests|SessionChatViewTests/restingComposer|SessionTranscriptStreamTests/(unreadableDraft|rejectedSteer|explicitResend|rejectionRestores|resendCannot|preUpgradeSteer)' > .lf/scratch/qa2/swift.log 2>&1 || { tail -32 .lf/scratch/qa2/swift.log; exit 1; }
tail -5 .lf/scratch/qa2/swift.log
uv run python scripts/loopflow-dev.py screenshots --skip-build > .lf/scratch/qa2/shared.log 2>&1 || { tail -20 .lf/scratch/qa2/shared.log; exit 1; }
for theme in 'Loopflow Dark' 'Loopflow Light' 'Terracotta'; do
  uv run python scripts/loopflow-dev.py screenshots --skip-build --catalog --themes "$theme" --output ".lf/scratch/screenshots/$theme/catalog" > ".lf/scratch/qa2/catalog-$theme.log" 2>&1 || { tail -12 ".lf/scratch/qa2/catalog-$theme.log"; exit 1; }
  grep 'Test run with' ".lf/scratch/qa2/catalog-$theme.log"
done
