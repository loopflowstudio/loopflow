set -eu
q=.lf/scratch/qa2
t=swift/LoopflowiOSTests/SessionChatTests.swift
cp "$t" "$q/SessionChatTests.orig"
trap 'cp "$q/SessionChatTests.orig" "$t"' EXIT
uv run python - "$t" <<'PY'
from pathlib import Path
import sys
p=Path(sys.argv[1]); s=p.read_text()
a=s.index('    func testMobileHomeChatAndCompanion')
p.write_text(s[:a]+r'''    func testUndoNoticeCapture() async throws {
        let clay = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for (name, theme) in [("dark", ThemeDefinition.dark), ("light", .light), ("clay", clay)] {
            let fixture = try await Fixture()
            defer { fixture.forget() }
            let root = fixture.root
            await fixture.server.showTranscript(try fixture.page())
            let task = MobileTaskRow(id: WorkId(fixture.task.id), title: "Check the new branch with the next long reply on the smaller phone")
            if name != "clay" { _ = try fixture.openWorkspace() }
            try await capture(root.scene(theme), name: "reopen-" + name, width: 375) { _ in
                fixture.feed.complete(task, children: .rehome)
                try await Task.sleep(for: .milliseconds(400))
            }
        }
    }

'''+s[a:])
PY
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') zsh "$q/sim.sh" "$1" SessionChatTests/testUndoNoticeCapture < /dev/null
zsh "$q/previews.sh" "$1"
