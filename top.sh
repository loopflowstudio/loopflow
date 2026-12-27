#!/bin/zsh
set -eu
for p in "$@"; do
  dest=".lf/scratch/inspect/${p:t}"
  if [[ "$p" == *comfortable* ]]; then dest=".lf/scratch/inspect/comfortable-${p:t}"; fi
  sips --cropToHeightWidth 340 1760 --cropOffset 1 1 "$p" --out "$dest" > /dev/null
  sips -Z 880 "$dest" > /dev/null
done
