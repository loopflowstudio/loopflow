from pathlib import Path
ios = Path("swift/LoopflowiOS")
tests = Path("swift/LoopflowiOSTests")
p=Path("swift/Loopflow/Services/CheckpointReply.swift")
s=p.read_text().replace('    public var sentence: String? {','''    public var sentence: String? {
        sentence { "by \\($0.answeredBy.answerer) from \\($0.answeredFrom)" }
    }

    public func sentence(attribution: (CheckpointAnswer) -> String) -> String? {''').replace(' · by \\(answer.answeredBy.answerer) from \\(answer.answeredFrom)',' · \\(attribution(answer))')
p.write_text(s)
p=ios/"TaskListView.swift"
s=p.read_text().replace('    var loaded: Bool { tasks.value != nil }','''
    func machineName(_ id: String) -> String {
        machineLabels[id] ?? ready.reports[id]?.label
            ?? (id == client.savedMachine.machineID ? "the paired Machine" : "another Machine")
    }

    func sessionTitle(_ id: String) -> String? {
        repositories.lazy.flatMap(\\.tasks).flatMap(\\.placements).flatMap(\\.execution.sessions)
            .first { $0.id == id }?.title
    }

    var loaded: Bool { tasks.value != nil }''')
p.write_text(s)
p=ios/"MobileReadyView.swift"
s=p.read_text().replace('ready.titles[work.workId] ?? work.workId.rawValue','ready.titles[work.workId] ?? feed.row(work.workId.rawValue)?.title ?? "Work"').replace('if work == nil {\n                        Text(verbatim: ready.titles[reply.target.work] ?? reply.target.work.rawValue)','if work == nil, let title = ready.titles[reply.target.work] ?? feed.row(reply.target.work.rawValue)?.title {\n                        Text(verbatim: title)').replace('    var body: some View {\n        let ready = feed.ready\n        if let sentence = reply.sentence {','''    private func attribution(_ answer: CheckpointAnswer) -> String {
        let party = switch answer.answeredBy {
        case .person: "you"
        case .session(let id): feed.sessionTitle(id).map { "Session \\($0)" } ?? "a Session"
        }
        return "by \\(party) from \\(feed.machineName(answer.answeredFrom))"
    }

    var body: some View {
        let ready = feed.ready
        if let sentence = reply.sentence(attribution: attribution) {''')
p.write_text(s)
p=ios/"TerminalView.swift"
s=p.read_text().replace('    let showChanges: () -> Void','    let replyTitle: (TerminalAddress) -> String\n    let showChanges: () -> Void').replace('TerminalRecoveryView(replies: link.replies, showAttempts:', 'TerminalRecoveryView(replies: link.replies, title: replyTitle, showAttempts:').replace('    var showAttempts = true','    let title: (TerminalAddress) -> String\n    var showAttempts = true')
s=s[:s.index('\n    private func title(_ target: TerminalAddress)')].rstrip()+'\n}\n'
p.write_text(s)
p=ios/"TaskWorkspaceView.swift"
s=p.read_text().replace('    private var chatPanel: some View {','''    private func replyTitle(_ address: TerminalAddress) -> String {
        switch address {
        case .session(let id):
            return feed.sessionTitle(id).map { "Session · \\($0)" } ?? "Session"
        case .shell(let machine, let workspace, _):
            let source = row?.placements.first { $0.machine == machine }
            let branch = source?.execution.workspaces.first { $0.id == workspace }?.branch
            return ["Shell", branch, feed.machineName(machine)].compactMap { $0 }.joined(separator: " · ")
        }
    }

    private var chatPanel: some View {''').replace('TerminalRecoveryView(replies: client.terminalReplies(for: task.id))','TerminalRecoveryView(replies: client.terminalReplies(for: task.id), title: replyTitle)').replace('TerminalView(link: raw) {','TerminalView(link: raw, replyTitle: replyTitle) {').replace('TerminalView(link: link) {','TerminalView(link: link, replyTitle: replyTitle) {')
p.write_text(s)
p=tests/"SessionTerminalTests.swift"
s=p.read_text().replace('copy.find(text: "Session \\(session)")','copy.find(text: "Session · Chat")').replace('TerminalView(link: link, showChanges: {})','TerminalView(link: link, replyTitle: { _ in "Session" }, showChanges: {})')
p.write_text(s)
p=tests/"TaskFeedTests.swift"
s=p.read_text().replace('"answered_from": "Studio"','"answered_from": machineID').replace('"session_id": "reviewer"','"session_id": "session_fixture_1"')
p.write_text(s)
p=tests/"SessionChatTests.swift"
s=p.read_text().replace('XCTAssertEqual(reply.sentence, "Recorded answer · Keep open · by Session reviewer from Studio")','XCTAssertNoThrow(try root.inspect().find(text: "Recorded answer · Keep open · by Session Chat from studio"))').replace('by Session reviewer from Studio','by Session Chat from studio')
p.write_text(s)
