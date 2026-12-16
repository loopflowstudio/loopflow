exec(open('.lf/scratch/bind.py').read().split("edit('LoopflowMobile")[0])
edit('LoopflowiOSTests/TaskFeedTests')
replace('    private let executions: [[String: Any]]','''    private var executions: [[String: Any]]
    private var answered = false
    private(set) var checkpointWrites = 0''')
replace('    private static var checkpoint:', '''    func recordAnswer(reopenOn number: Int? = nil) {
        answered = true
        for index in executions.indices where executions[index]["status"] as? String == "waiting" {
            executions[index]["status"] = "working"
            executions[index]["checkpoints"] = []
        }
        if let number { showQuestion(on: number, generation: 3) }
        else { publishWaiting() }
    }

    func showQuestion(on number: Int, generation: Int = 2) {
        var question = Self.checkpoint
        question["work_id"] = Self.task(number)
        question["generation"] = generation
        if generation == 3 { question["question"] = "Publish the revised changes?" }
        executions[number - 1]["status"] = "waiting"
        executions[number - 1]["checkpoints"] = [question]
        publishWaiting()
    }

    private func publishWaiting() {
        for (id, kind) in listReaders where kind == "waiting" { listReading(id, kind: kind, answers: nil) }
    }

    private static var checkpoint:''')
replace('["value": "continue", "label": "Publish for review"]]]','''["value": "continue", "label": "Publish for review"],
             ["value": "hold", "label": "Keep open"]]]''')
replace('            XCTAssertTrue(json["idempotency_key"] is NSNull)','''            checkpointWrites += 1
            XCTAssertTrue(json["idempotency_key"] is NSNull)''')
replace('            answer(id, result: ["kind": "waiting"])','''            if answered {
                XCTAssertEqual(operation?["generation"] as? Int, 2)
                answer(id, result: ["kind": "answered", "answer": [
                    "run_step_id": Self.checkpoint["run_step_id"]!, "generation": 2,
                    "answered_at": 10, "answered_value": "hold", "answered_from": "Studio",
                    "answered_by": ["kind": "session", "session_id": "reviewer"]
                ] as [String: Any]] as [String: Any])
            } else {
                answer(id, result: ["kind": "waiting"])
            }''')
save()
edit('LoopflowiOS/MobileReadyView')
replace('    private func detail(', '    func detail(')
save()
edit('LoopflowiOSTests/SessionChatTests')
replace('    func testOfflineWorkRestoresTerminalTextWithoutAttaching()',r'''    func testWaitingRestoresTheAnswerAfterItsLastRowLeaves() async throws {
        let fixture = try await Fixture(waiting: true)
        defer { fixture.forget() }
        let ready = fixture.feed.ready
        let watch = Task { await ready.follow(fixture.client) }
        defer { watch.cancel() }
        let work = WorkId(fixture.task.id)
        try await Self.until { ready.readyTarget(for: work) != nil }
        let target = try XCTUnwrap(ready.readyTarget(for: work))
        let waiting = try fixture.root.inspect().find(MobileReadyView.self).actualView()
        let entry = MobileReadyView.Entry(machine: target.machine, title: fixture.task.title,
            work: try XCTUnwrap(ready.reports[target.machine]?.state?.works.first))
        try waiting.detail(entry).inspect().find(button: "Publish for review").tap()
        try await Self.until { ready.receipt(for: target)?.canSubmit == true }
        XCTAssertNoThrow(try waiting.detail(entry).inspect().find(button: "Check status"))
        fixture.feed.invalidate()

        let server = try HeldServer(machineID: fixture.cache.machineID)
        await server.recordAnswer()
        let feed = TaskFeed(client: server.client(), notices: NoticeCenter())
        defer { try? feed.forget() }
        let root = MobileDeckView(feed: feed, machineTheme: MachineTheme(), onForget: {}, onChangeAddress: {})
        let reply = try XCTUnwrap(feed.ready.receipt(for: target))
        XCTAssertEqual(reply.state, .unconfirmed("continue"))
        let theme = ThemeDefinition.light
        try await capture(root.environment(\.scenePhase, .active).environment(\.theme, theme)
            .environment(\.palette, theme.palette).environment(\.colorScheme, theme.colorScheme), name: "waiting-winner") { _ in
            try await Self.until { feed.ready.loaded && !reply.isPending }
            XCTAssertNil(feed.ready.readyTarget(for: work))
            XCTAssertEqual(reply.sentence, "Recorded answer · Keep open · by Session reviewer from Studio")
            XCTAssertNoThrow(try root.inspect().find(text: "You chose Publish for review"))
        }
        XCTAssertTrue(TaskFeed(client: server.client(), notices: NoticeCenter()).ready.receipts.isEmpty)
        try root.inspect().find(MobileCheckpointReceiptView.self).find(button: "Dismiss").tap()
        XCTAssertTrue(feed.ready.receipts.isEmpty)
        let writes = await server.checkpointWrites
        XCTAssertEqual(writes, 0)
    }

    func testWorkWithoutSessionChecksTheOriginalAnswerOfflineAndAfterReturn() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let feed = fixture.feed
        let row = try XCTUnwrap(feed.row(HeldServer.task(3)))
        XCTAssertNil(row.primarySession)
        await fixture.server.showQuestion(on: 3)
        let watch = Task { await feed.ready.follow(fixture.client) }
        defer { watch.cancel() }
        try await Self.until { feed.ready.readyTarget(for: row.id) != nil }
        fixture.root.deck.select(MobileTask(row))
        fixture.root.deck.rest(on: .chat)
        let workspace = try fixture.root.inspect().find(TaskWorkspaceView.self).actualView()
        try workspace.inspect().find(button: "Publish for review").tap()
        try await Self.until { feed.ready.receipts.first?.canSubmit == true }
        feed.pendingChanges.linkLost()
        feed.ready.markCached()
        XCTAssertTrue(try workspace.inspect().find(button: "Check status").isDisabled())
        XCTAssertThrowsError(try workspace.inspect().find(button: "Publish for review"))
        await fixture.server.recordAnswer(reopenOn: 3)
        try await Self.until { feed.ready.readyTarget(for: row.id)?.id.generation == 3 }
        feed.pendingChanges.linkReturned()
        try workspace.inspect().find(button: "Check status").tap()
        try await Self.until { feed.ready.receipts.first?.isPending == false }
        XCTAssertNoThrow(try workspace.inspect().find(text: "Publish the revised changes?"))
        XCTAssertNoThrow(try workspace.inspect().find(text: "Recorded answer · Keep open · by Session reviewer from Studio"))
        fixture.root.deck.select(fixture.task)
        XCTAssertThrowsError(try fixture.root.inspect().find(MobileCheckpointReceiptView.self))
        let writes = await fixture.server.checkpointWrites
        XCTAssertEqual(writes, 1)
    }

    func testChatKeepsOffscreenWinnerUntilViewedBesideNextGeneration() async throws {
        let fixture = try await Fixture(waiting: true)
        defer { fixture.forget() }
        let root = fixture.root
        root.deck.select(fixture.task)
        let work = WorkId(fixture.task.id)
        let ready = fixture.feed.ready
        let stream = fixture.feed.sessionChats.stream(for: fixture.sessionID, task: fixture.task.id)
        await fixture.server.showTranscript(try fixture.page())
        try await ViewHosting.host(root.environment(\.scenePhase, .active)) {
            try await Self.until { stream.isLive && ready.readyTarget(for: work) != nil }
            stream.model.draft = "Keep my next edit"
            try root.inspect().find(SessionChatView.self).find(button: "Publish for review").tap()
            try await Self.until { ready.receipts.first?.canSubmit == true }
            root.deck.rest(on: .companion)
            await fixture.server.recordAnswer(reopenOn: 1)
            try await Self.until { ready.receipts.first?.isPending == false }
            XCTAssertEqual(stream.model.draft, "Keep my next edit")
        }
        fixture.feed.invalidate()

        let server = try HeldServer(machineID: fixture.cache.machineID)
        await server.recordAnswer(reopenOn: 1)
        await server.showTranscript(try fixture.page())
        let feed = TaskFeed(client: server.client(), notices: NoticeCenter())
        defer { try? feed.forget() }
        let reply = try XCTUnwrap(feed.ready.receipts.first)
        let deck = MobileDeckView(feed: feed, machineTheme: MachineTheme(), onForget: {}, onChangeAddress: {})
        deck.deck.select(fixture.task)
        let theme = ThemeDefinition.dark
        let view = deck.environment(\.scenePhase, .active).environment(\.theme, theme)
            .environment(\.palette, theme.palette).environment(\.colorScheme, theme.colorScheme)
        let chat = feed.sessionChats.stream(for: fixture.sessionID, task: fixture.task.id)
        try await capture(view, name: "chat-winner") { _ in
            try await Self.until { chat.isLive && !reply.isPending && feed.ready.readyTarget(for: work)?.id.generation == 3 }
            let panel = try deck.inspect().find(SessionChatView.self)
            XCTAssertNoThrow(try panel.find(text: "Publish the revised changes?"))
            XCTAssertNoThrow(try panel.find(text: "You chose Publish for review"))
            XCTAssertNoThrow(try panel.find(text: "Recorded answer · Keep open · by Session reviewer from Studio"))
        }
        XCTAssertTrue(TaskFeed(client: server.client(), notices: NoticeCenter()).ready.receipts.isEmpty)
        try deck.inspect().find(MobileCheckpointReceiptView.self).find(button: "Dismiss").tap()
        await server.recordAnswer()
        chat.model.draft = ""
        try await capture(view, name: "chat-resting") { _ in
            try await Self.until { chat.isLive && feed.ready.loaded && feed.ready.readyTarget(for: work) == nil }
            XCTAssertThrowsError(try deck.inspect().find(MobileCheckpointReceiptView.self))
        }
        let writes = await fixture.server.checkpointWrites
        let retries = await server.checkpointWrites
        XCTAssertEqual(writes, 1)
        XCTAssertEqual(retries, 0)
    }

    func testOfflineWorkRestoresTerminalTextWithoutAttaching()''')
save()
