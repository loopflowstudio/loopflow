exec(open('.lf/scratch/split.py').read().split('p=base/')[0])
p=tests/'WorkDesktopTests.swift'
s=p.read_text()
i=s.index('        let query = RegistryQuery(serve: { read in',s.index('private func withFixture('))
j=s.index('    let deck = WorkSessionDeckStore',i)
query=s[i:j].replace('\n','\n    ').rstrip()+'\n'
s=s[:i]+s[j:]
s=s.replace('func retainedPromptStaysInItsPane() async throws {\n        try await withLiveFixture {', 'func retainedPromptStaysInItsPane() async throws {\n'+query+'        try await withLiveFixture(query: query) {')
s=s.replace('    _ test: @MainActor (WorkWindow, WorkFixtureTransport)', '    query: RegistryQuery = RegistryQueryLocal.shared,\n    _ test: @MainActor (WorkWindow, WorkFixtureTransport)')
s=s.replace('    try await withFixture { workWindow, fixture in\n        try await withThrowingTaskGroup', '    try await withFixture(query: query) { workWindow, fixture in\n        try await withThrowingTaskGroup')
s=s.replace('''            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let transcripts = workWindow.deck.transcripts
            let deck = workWindow.deck''','''            let deck = workWindow.deck''').replace('await transcripts.open(key, query:', 'await deck.transcripts.open(key, query:')
p.write_text(s)
edit(tests/'WorkDesktopNavigationTests.swift',('            #expect(workWindow.state.expandedWork?.contains(parent) == true)','''            let other = workWindow.store.window(for: WorkWindowID())
            other.reveal(ended.id)
            #expect(other.state.expandedWork?.contains(parent) == true)
            #expect(!other.navigationTargets.contains(.work(ended.id)))
            #expect(!other.store.projection.portfolioRows(other.portfolioQuery).contains { $0.id == ended.id })
            #expect(workWindow.state.expandedWork?.contains(parent) == true)'''))
edit(tests/'WorkScopeTests.swift',('    @Test func pickerLists','''    @Test func twoWindowsKeepTheirOwnVisitsAndDecksAcrossSharedUpdates() async throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let directory = URL.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let store = WorkStore(transport: transport, directory: directory, snapshot: sample.snapshot)
        let all = store.window()
        let scoped = store.window(for: WorkWindowID())
        let wave = sample.list.works[2].id
        let task = ViewAddress.Place.work(sample.list.works[3].id)
        scoped.setScope(wave)
        scoped.navigate(to: .init(place: task))
        scoped.state.primarySplitRatio = 0.42
        scoped.state.sidebarCollapsed = true
        all.navigate(to: .init(place: .work(wave)))
        all.step(.back)
        #expect(all.scope == nil && all.canvas == .portfolio && all.canStep(.forward))
        #expect(!all.state.sidebarCollapsed && all.state.primarySplitRatio == nil)
        #expect(scoped.canvas == task && scoped.scope == wave && !scoped.canStep(.forward))
        #expect(all.deck.surfaces !== scoped.deck.surfaces)
        #expect(all.composer(for: task) !== scoped.composer(for: task))
        #expect(store.window(for: scoped.state.id) === scoped)
        await store.flushPreferences()
        let restored = WorkStore(transport: transport, directory: directory, snapshot: sample.snapshot)
        #expect(restored.window(for: all.state.id).state == all.state)
        #expect(restored.window(for: scoped.state.id).state == scoped.state)
    }

    @Test func pickerLists'''))
edit(tests/'ChatCheckpointTests.swift',('    @Test func cancellingAnOfflineAnswer','''    @Test func heldFailureGoesToTheWindowThatSubmittedTheAnswer() async throws {
        let checkpoint = try stop()
        let reply = CheckpointReply(target: .init(machine: "Mini", work: WorkId("task_fixture"), checkpoint: checkpoint))
        let origin = NoticeCenter()
        let other = NoticeCenter()
        let refuse: CheckpointReply.Submit = { _, _, _ in
            throw ServerError(code: "invalid_request", message: "Choice unavailable", data: .null)
        }
        await reply.submit("choice-0", connected: false, notices: origin, reply: refuse)
        await reply.submit("choice-1", connected: false, notices: other, reply: refuse)
        await reply.sendHeldAnswer(reply: refuse)
        #expect(origin.current?.text == "Choice unavailable")
        #expect(other.current == nil)
    }

    @Test func cancellingAnOfflineAnswer'''))
