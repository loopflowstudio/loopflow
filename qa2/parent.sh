set -eu
q=.lf/scratch/qa2
t=swift/LoopflowiOSTests/TaskFeedTests.swift
c=swift/LoopflowiOSTests/SimulatorCapture.swift
cp "$t" "$q/TaskFeedTests.orig"
cp "$c" "$q/SimulatorCapture.orig"
trap 'cp "$q/TaskFeedTests.orig" "$t"; cp "$q/SimulatorCapture.orig" "$c"' EXIT
sed -i '' 's/width: width, height: 844/width: width, height: 667/' "$c"
uv run python - "$t" <<'PY'
import sys
from pathlib import Path
p=Path(sys.argv[1])
s=p.read_text()
needle="    func testASwipedParentStaysUntilAskedWhatHappensToItsChildren() async throws {"
a=s.index(needle)
b=s.index('        let parent =',a)
s=s[:a]+s[a:b].replace('testASwipedParentStaysUntilAskedWhatHappensToItsChildren','testTouchParent')+r'''        let root = MobileDeckView(feed: feed, machineTheme: MachineTheme(), onForget: {}, onChangeAddress: {})
        try await capture(root.environment(\.scenePhase, .active), name: "parent", width: 375) { _ in
            try await Task.sleep(for: .seconds(27))
        }
        let sent = await server.children
        print("CHILD POLICIES", sent)
    }

'''+s[a:]
s=s.replace(r'identifier: "LOO-\(number)",',r'identifier: number == 2 ? nil : "LOO-\(number)",').replace('try await until { identifiers(feed) == ["LOO-1", "LOO-2", "LOO-3"] }','try await until { feed.loaded }')
p.write_text(s)
PY
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') zsh "$q/sim.sh" "$1" TaskFeedTests/testTouchParent < /dev/null
