exec(open('.lf/scratch/bind.py').read().split("edit('LoopflowMobile")[0])
edit('LoopflowiOS/SessionChatContainerView')
replace(r'    @Environment(\.palette)', r'''    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette)''')
replace('            .padding(.horizontal, Spacing.paneInset)','''            .padding(.horizontal, Spacing.paneInset)
            .readingColumn(density)''')
save()
edit('LoopflowiOSTests/SessionChatTests')
replace('    func testChatKeepsOffscreenWinnerUntilViewedBesideNextGeneration()',r'''    func testCoveredReadOnlyChatDoesNotRetireTheAnswerUntilTheSheetCloses() async throws {
        let fixture = try await Fixture(waiting: true)
        defer { fixture.forget() }
        let feed = fixture.feed
        let work = WorkId(fixture.task.id)
        let watch = Task { await feed.ready.follow(fixture.client) }
        defer { watch.cancel() }
        try await Self.until { feed.ready.readyTarget(for: work) != nil }
        let target = try XCTUnwrap(feed.ready.readyTarget(for: work))
        await feed.ready.answer("continue", at: target)
        let reply = try XCTUnwrap(feed.ready.receipt(for: target))
        try await Self.until { reply.canSubmit }

        let ended = TranscriptSession(interactive: false, title: "Finished review", skill: "review",
            endedAt: UnixSeconds(rawValue: 1_000), harness: nil, model: nil, modelSwitch: nil)
        let page = try fixture.page(session: ended)
        fixture.save(page)
        await fixture.server.showTranscript(page)
        fixture.root.deck.select(fixture.task)
        let workspace = try fixture.root.inspect().find(TaskWorkspaceView.self).actualView()
        workspace.sheet.present(.headlessSessions)
        let theme = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        let view = workspace.environment(\.scenePhase, .active).environment(\.theme, theme)
            .environment(\.palette, theme.palette).environment(\.colorScheme, theme.colorScheme)
        try await ViewHosting.host(view) {
            await fixture.server.recordAnswer(reopenOn: 1)
            try await Self.until { !reply.isPending }
            XCTAssertNoThrow(try workspace.inspect().find(text: "Ended · read-only"))
            XCTAssertThrowsError(try workspace.inspect().find(button: "Publish for review"))
        }
        XCTAssertEqual(TaskFeed(client: fixture.server.client(), notices: NoticeCenter()).ready.receipts.count, 1)
        workspace.sheet.dismissAll()
        try await capture(view, name: "read-only-winner")
        XCTAssertTrue(TaskFeed(client: fixture.server.client(), notices: NoticeCenter()).ready.receipts.isEmpty)
        XCTAssertNoThrow(try workspace.inspect().find(text: "You chose Publish for review"))
    }

    func testWaitingStorageRetryLoadsTheSavedAttemptWithoutSendingIt() async throws {
        let fixture = try await Fixture(waiting: true)
        defer { fixture.forget() }
        let ready = fixture.feed.ready
        let work = WorkId(fixture.task.id)
        let watch = Task { await ready.follow(fixture.client) }
        defer { watch.cancel() }
        try await Self.until { ready.readyTarget(for: work) != nil }
        let target = try XCTUnwrap(ready.readyTarget(for: work))
        await ready.answer("continue", at: target)
        let file = fixture.cache.draftDirectory.appending(path: SessionTranscriptCache.File.checkpoints.name)
        let saved = try Data(contentsOf: file)
        fixture.feed.invalidate()
        try fixture.cache.save("unreadable", file: .checkpoints)
        let server = try HeldServer(machineID: fixture.cache.machineID)
        let feed = TaskFeed(client: server.client(), notices: NoticeCenter())
        defer { try? feed.forget() }
        let waiting = MobileReadyView(feed: feed, visible: true, retry: {}, open: { _ in })
        XCTAssertNoThrow(try waiting.inspect().find(text: XCTUnwrap(feed.ready.warning)))
        try saved.write(to: file)
        try waiting.inspect().find(button: "Retry").tap()
        XCTAssertNil(feed.ready.warning)
        XCTAssertEqual(feed.ready.receipt(for: target)?.state, .unconfirmed("continue"))
        let writes = await server.checkpointWrites
        XCTAssertEqual(writes, 0)
    }

    func testChatKeepsOffscreenWinnerUntilViewedBesideNextGeneration()''')
save()
