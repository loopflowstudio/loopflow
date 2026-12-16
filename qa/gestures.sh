#!/bin/zsh
set -eu
dir=.lf/scratch/qa
file=swift/LoopflowiOSTests/SessionChatTests.swift
cp "$file" "$dir/native.saved"
trap 'cp "$dir/native.saved" "$file"' EXIT
uv run python - "$file" <<'PY'
from pathlib import Path
import sys
p=Path(sys.argv[1])
s=p.read_text().replace('try await capture(fixture.root.scene(theme, phase: .inactive), name: "offline-shell")\n        try copy.find(button: "Dismiss").tap()', '''try await capture(fixture.root.scene(theme, phase: .inactive), name: "offline-shell", width: 375) { _ in
            try await Task.sleep(for: .seconds(40))
        }''')
p.write_text(s)
PY
zsh "$dir/swipe.sh" > "$dir/swipe.log" 2>&1 &
swipe=$!
rc=0
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') zsh "$dir/sim.sh" gesture3 SessionChatTests/testOfflineWorkRestoresTerminalTextWithoutAttaching < /dev/null || rc=$?
wait $swipe || rc=$?
cat "$dir/swipe.log"
exit $rc
