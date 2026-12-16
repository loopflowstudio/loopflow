set -e
file=swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift
sed -i '' 's/surfaces: \[Surface\] = Surface.all/surfaces: [Surface] = Surface.portfolio/' "$file"
trap 'sed -i "" "s/surfaces: \\[Surface\\] = Surface.portfolio/surfaces: [Surface] = Surface.all/" "$file"' EXIT
uv run python .lf/scratch/run-portfolio.py 'OffscreenSnapshotHarnessTests/captureRequestedSnapshots'
uv run python .lf/scratch/screenshots.py
