from pathlib import Path
p=Path('swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift')
s=p.read_text().replace('        case workNoticeLeafWaiting =', '''        case queuedTable = "LoopflowMac.WorkWindowView · Queued completion rows"
        case queuedWaiting = "LoopflowMac.WorkWindowView · Completes on merge"
        case queuedFailed = "LoopflowMac.WorkWindowView · Completion failed"
        case queuedChildren = "LoopflowMac.WorkWindowView · Queued children"
        case workNoticeLeafWaiting =''').replace('        static let all = detailed + [','''        static let queued = [
            desktop(.queuedTable, "queued-table", .narrow),
            desktop(.queuedWaiting, "queued-waiting"),
            desktop(.queuedFailed, "queued-failed"),
            desktop(.queuedChildren, "queued-children"),
        ]
        static let all = detailed + queued + [''').replace('case .portfolio, .allRecords, .unread, .children, .disambiguated:', '''case .portfolio, .allRecords, .unread, .children, .disambiguated,
                 .queuedTable, .queuedWaiting, .queuedFailed, .queuedChildren:''').replace('                    } else if [.portfolio, .allRecords, .unread].contains(surface.scene) {','''                    } else if surface.scene == .queuedTable {
                        let view = WorkWindowView(window: try #require(fixture.page))
                        bitmap = try renderPortfolio(view, row: "Completion failed", size: size, theme: theme, density: density)
                    } else if [.queuedWaiting, .queuedFailed, .queuedChildren].contains(surface.scene) {
                        let window = try #require(fixture.page)
                        let work = try #require(window.store.projection.workID(for: window.canvas))
                        let visible = window.store.projection.status(for: work)?.completion?.sentence ?? "Children"
                        bitmap = try await renderMounted(WorkWindowView(window: window), press: nil,
                            visible: visible, size: size, theme: theme, density: density)
                    } else if [.portfolio, .allRecords, .unread].contains(surface.scene) {''').replace('''        let sample = try PortfolioFixture(attended: scene == .portfolio, conductor: scene == .children,
                                          largeCatalog: false, deskId: local)''','''        let queued = [.queuedTable, .queuedWaiting, .queuedFailed, .queuedChildren].contains(scene)
        let sample = try PortfolioFixture(attended: scene == .portfolio, conductor: scene == .children,
                                          largeCatalog: false, deskId: local, queued: queued)''').replace('''        if scene == .allRecords { workWindow.state.portfolioRecords = .allRecords }''','''        if queued {
            let parent = WorkId("release")
            workWindow.setScope(parent)
            if scene != .queuedTable {
                let id = scene == .queuedChildren ? parent : WorkId(scene == .queuedFailed ? "cli" : "docs")
                workWindow.navigate(to: .init(place: .work(id), target: .brief))
            }
            try #require(workWindow.notices.current == nil)
        }
        if scene == .allRecords { workWindow.state.portfolioRecords = .allRecords }''')
p.write_text(s.replace('arguments: Surface.all)', 'arguments: Surface.queued)'))
