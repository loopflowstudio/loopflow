from pathlib import Path
p=Path('swift/LoopflowiOSTests/SessionTerminalTests.swift')
s=p.read_text().replace('import UIKit','import UIKit\nimport SwiftUI\nimport ViewInspector')
a=s.index('    func testCloseWithReplyStalled')
s=s[:a]+r'''    func testReplyFieldKeepsRejectedTextAndShowsDisconnectedCopy() async throws {
        let carrier = HeldTerminal()
        let (server, client, task) = try await remoteTask(terminal: carrier)
        let session = try XCTUnwrap(task.primarySession)
        let link = TerminalLink(client: client, task: task, target: .session(session))
        defer { link.close() }
        link.fit(columns: 46, rows: 40)
        try await until { carrier.waiting }
        try carrier.attach()
        try await until { link.state == .live }
        let view = TerminalView(link: link, showChanges: {})
        let text = "Check the changed files"
        try view.inspect().find(ViewType.TextField.self).setInput(text)
        // No controller is mounted yet. The button must leave the field alone.
        try view.inspect().find(ViewType.Button.self) { try $0.accessibilityLabel().string() == "Send reply" }.tap()
        XCTAssertEqual(try view.inspect().find(ViewType.TextField.self).input(), text)
        XCTAssertEqual(link.replies.draft(for: .session(session)), text)
        let directory = SessionTranscriptCache(machineID: client.savedMachine.machineID).draftDirectory
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: directory.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path) }
        XCTAssertFalse(link.reply(text, bracketed: false))
        XCTAssertEqual(try view.inspect().find(ViewType.TextField.self).input(), text)
        XCTAssertTrue(carrier.inputs.isEmpty)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
        try view.inspect().find(button: "Retry").tap()
        XCTAssertNil(link.replies.warning)
        XCTAssertTrue(link.reply(text, bracketed: false))
        XCTAssertEqual(try view.inspect().find(ViewType.TextField.self).input(), "")
        try await until { carrier.stalled }
        carrier.close()
        try await until { if case .disconnected = link.state { return true }; return false }
        XCTAssertNoThrow(try view.inspect().find(text: text))
        try view.inspect().find(button: "Dismiss").tap()
        XCTAssertTrue(link.replies.uncertain.isEmpty)
        XCTAssertEqual(carrier.inputs.count, 1)
        let operations = await server.terminalOperations
        XCTAssertEqual(operations, ["session.attach"])
    }

'''+s[a:]
p.write_text(s)
p=Path('swift/LoopflowiOSTests/SessionChatTests.swift')
s=p.read_text()
a=s.index('    func testRestoredSteerResends')
s=s[:a]+r'''    func testOfflineWorkRestoresTerminalTextWithoutAttaching() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let row = try XCTUnwrap(fixture.feed.shownRepositories().first?.tasks.last)
        XCTAssertNil(row.primarySession)
        let text = "Check the draft before continuing.\nCompare the original response with the saved copy.\nKeep the next edit intact."
        let saved = TerminalReplies(cache: fixture.cache, task: row.id.rawValue)
        let address = TerminalAddress.shell(machine: "mini", workspace: WorkspaceId("checkout"), shellID: "review")
        XCTAssertTrue(saved.submit(text, to: address) { _ in })
        fixture.feed.stop()
        fixture.root.deck.select(MobileTask(row))
        fixture.root.deck.rest(on: .chat)
        let workspace = try fixture.root.inspect().find(TaskWorkspaceView.self).actualView()
        let copy = try workspace.inspect().find(TerminalRecoveryView.self)
        XCTAssertNoThrow(try copy.find(text: "Shell review · checkout · mini"))
        XCTAssertNoThrow(try copy.find(text: text))
        let theme = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        try await capture(fixture.root.environment(\.theme, theme).environment(\.palette, theme.palette)
            .environment(\.colorScheme, theme.colorScheme).environment(\.scenePhase, .inactive), name: "offline-shell")
        try copy.find(button: "Dismiss").tap()
        XCTAssertTrue(TerminalReplies(cache: fixture.cache, task: row.id.rawValue).uncertain.isEmpty)
        let operations = await fixture.server.terminalOperations
        XCTAssertTrue(operations.isEmpty)
    }

    func testRecoveredSteerShowsFullTextBesideNewDraftAfterStorageRetry() async throws {
        for failed in [true, false] {
            let fixture = try await Fixture()
            defer { fixture.forget() }
            let original = "Read the saved replies.\nCheck the last line of the draft.\nKeep this final line visible."
            let pending = PendingSessionSteer(id: UUID().uuidString, body: original, machineID: fixture.cache.machineID,
                sessionID: fixture.sessionID, task: fixture.task.id, failed: failed)
            let next = "Check the logs, too."
            fixture.save(try fixture.page())
            try fixture.cache.save("Unreadable", file: .chat(fixture.sessionID))
            let stream = fixture.feed.sessionChats.stream(for: fixture.sessionID, task: fixture.task.id)
            let workspace = try fixture.openWorkspace()
            XCTAssertNoThrow(try workspace.inspect().find(text: XCTUnwrap(stream.draftWarning)))
            try fixture.cache.saveDraft(.init(text: next, pending: [pending]), sessionID: fixture.sessionID)
            try workspace.inspect().find(SessionChatContainerView.self).find(button: "Retry").tap()
            XCTAssertNil(stream.draftWarning)
            let chat = try workspace.inspect().find(SessionChatView.self)
            XCTAssertNil(try chat.find(text: original).lineLimit())
            XCTAssertNoThrow(try chat.find(text: failed ? "Steer failed" : "Delivery unconfirmed"))
            XCTAssertEqual(stream.model.draft, next)
            await fixture.server.showTranscript(try fixture.page())
            let theme = failed ? ThemeDefinition.dark : .light
            try await capture(fixture.root.environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme).environment(\.scenePhase, .active),
                name: failed ? "failed-steer" : "unconfirmed-steer") { _ in
                try await Self.until { stream.isLive }
            }
            stream.model.draft += " Edited."
            stream.persistDraft()
            XCTAssertEqual(try fixture.cache.loadDraft(fixture.sessionID).text, next + " Edited.")
            let writes = await fixture.server.sessionSteers
            XCTAssertTrue(writes.isEmpty)
        }
    }

'''+s[a:]
p.write_text(s)
