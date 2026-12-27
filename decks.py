exec(open('.lf/scratch/split.py').read().split('p=base/')[0])
edit(tests/'ChatCheckpointTests.swift',('code: "invalid_request"', 'code: "invalid"'))
for name in ['WorkSessionDeckView','WorkWindowView','WorkDetailView','WorkShellDock']:
 p=work/(name+'.swift')
 edit(p, ('let deck: WorkSessionDeckStore','private var deck: WorkSessionDeckStore { window.deck }'),('var deck = WorkSessionDeckStore()', 'private var deck: WorkSessionDeckStore { window.deck }'),(', deck: deck',''))
p=tests/'WorkDesktopTests.swift'
edit(p, (', deck: WorkSessionDeckStore())',')'),('let deck = WorkSessionDeckStore()','let deck = workWindow.deck'),('selection: selection, deck: deck)', 'selection: selection)'))
p=tests/'WorkDesktopTerminalTests.swift'
edit(p,('try await withLiveFixture {','try await withLiveFixture(query: RegistryQuery()) {'),('''            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let deck = WorkSessionDeckStore(query: RegistryQuery(), transcripts: SessionTranscriptRegistry(directory: directory))''','''            let deck = workWindow.deck'''),('selection: selection, deck: deck)', 'selection: selection)'))
p=tests/'WorkCompanionTests.swift'
s=p.read_text()
for name,lines in [('remoteFileLink',2),('turnJump',3),('cachedChanges',2),('failedReload',2)]:
 i=s.index('            let workWindow = try #require(fixture.page)',s.index('func '+name))
 j=s.index('\n',s.index('            let query = Fixture.query',i))
 parts=s[i:j].splitlines()
 s=s[:i]+'\n'.join(parts[-lines:]+['            let workWindow = try companionWindow(fixture, query: query)']+parts[1:-lines])+s[j:]
s=s.replace(', deck: WorkSessionDeckStore(query: query)','').replace('    @Test func changesChooses','''    private func companionWindow(_ fixture: WorkWindowSnapshotFixture, query: RegistryQuery) throws -> WorkWindow {
        let source = try #require(fixture.page)
        let window = source.store.window(for: WorkWindowID(), deck: WorkSessionDeckStore(query: query))
        window.navigate(to: .init(place: source.canvas))
        return window
    }

    @Test func changesChooses''')
p.write_text(s)
p=tests/'WorkDesktopNavigationTests.swift'
edit(p,('func readyVisitAndRunningFilterMigrateInSavedPreferences()', 'func flatPreferencesMigrateToOneWindowWithSharedShellTabs()'),('''            {"sidebarFilter":{"run":"running","machine":"studio"},"sidebarCollapsed":true,''','''            {"sidebarFilter":{"run":"running","machine":"studio"},"sidebarCollapsed":true,
             "shellTabs":[{"workspace":"ws_review","machine":"studio"},["first","second"]],
             "primarySplitRatio":0.55,"portfolioScope":"allRecords","expandedWork":["task_old"],'''),('        #expect(state.sidebarCollapsed)\n','''        #expect(state.sidebarCollapsed)
        #expect(state.primarySplitRatio == 0.55 && state.portfolioRecords == .allRecords)
        #expect(state.expandedWork == [WorkId("task_old")])
        let checkout = WorkspaceAddress(workspace: WorkspaceId(rawValue: "ws_review"), machine: "studio")
        #expect(saved.shellTabs[checkout] == ["first", "second"])
'''))
