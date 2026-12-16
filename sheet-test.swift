    func testOpeningSheetWhileReplyStallsLeavesOriginalInChat() async throws {
        let carrier = HeldTerminal()
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", terminalTicket: true)
        let client = server.client(openTerminal: { _, _ in carrier })
        let feed = TaskFeed(client: client, notices: NoticeCenter())
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let task = MobileTask(try XCTUnwrap(feed.shownRepositories().first?.tasks.first))
        let session = try XCTUnwrap(task.primarySession)
        let root = MobileDeckView(feed: feed, machineTheme: MachineTheme(), onForget: {}, onChangeAddress: {})
        root.deck.select(task)
        let workspace = try root.inspect().find(TaskWorkspaceView.self).actualView()
        workspace.terminal.open(.session(session), client: client, task: task)
        defer { workspace.terminal.close() }
        let link = try XCTUnwrap(workspace.terminal.link)
        try await ViewHosting.host(root.environment(\.scenePhase, .active)) {
            try await self.until { carrier.waiting }
            try carrier.attach()
            try await self.until { link.state == .live }
            let original = "Check the last command"
            link.replies.edit(original, for: .session(session))
            XCTAssertTrue(link.reply(original, bracketed: false))
            try await self.until { carrier.stalled }
            workspace.sheet.present(.headlessSessions)
            try await self.until { workspace.terminal.link == nil }
            workspace.sheet.dismissAll()
            let copy = try workspace.inspect().find(TerminalRecoveryView.self)
            XCTAssertNoThrow(try copy.find(text: original))
            XCTAssertNoThrow(try copy.find(text: "Session \(session)"))
            XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))
        }
        XCTAssertTrue(carrier.closed)
        XCTAssertEqual(carrier.inputs.count, 1)
        let operations = await server.terminalOperations
        XCTAssertEqual(operations, ["session.attach"])
    }

