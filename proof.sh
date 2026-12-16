#!/bin/zsh
set -u
for theme in "Loopflow Dark" "Loopflow Light" Terracotta; do
  for suite in shared catalog; do
    extra=()
    if [[ $suite == catalog ]]; then extra=(--catalog); fi
    out=".lf/scratch/screenshots/$theme/$suite"
    uv run python scripts/loopflow-dev.py screenshots --skip-build --themes "$theme" "${extra[@]}" --output "$out" > "$out.log" 2>&1
    echo "$theme $suite $?"
    tail -2 "$out.log"
  done
done
