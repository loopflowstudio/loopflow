from pathlib import Path
tests=Path('swift/LoopflowTests')
def cut(a,b,t):
    global s
    start=s.index(a)
    s=s[:start]+t+s[s.index(b,start):]
p=tests/'WorkSearchProjectionTests.swift'
s=p.read_text()
cut('        // Exhaustive parity','        let queries = [','')
cut('        for filter in WorkStatusFilter.allCases','    @Test func searchIndex','''        checkPortfolio(projection, queries: queries)
        #expect(projection.catalog(matching: "archived").last?.id == WorkId("ended_item"))
    }

''')
cut('        #expect(first.entryWalks', '        let delivered', '\n')
s=s.replace('first.entryWalks == 2','first.entryWalks == 1')
cut('        // Repeat query', '        var machines = snapshot.machines', '')
cut('        // New query', '        let trimmed =', '')
s=s.replace('        #expect(trimmed.entryWalks == 1)\n','')
cut('        let workingWork =', '    private func makeWork', '''        let workingWork = try #require(works.first { projection.status(for: $0.id)?.status == .working })
        checkPortfolio(projection, queries: ["", "Delivery", "fixture", waitingWork, workingWork.id.rawValue, "no-such-work"])
    }

    private func checkPortfolio(_ tree: WorkTreeProjection, queries: [String]) {
        let expanded = Set(tree.rollups.keys)
        for filter in WorkStatusFilter.allCases {
            for search in queries {
                let query = PortfolioQuery(filter: filter, search: search, expanded: expanded)
                let rows = tree.portfolioRows(query)
                let expected = referenceEntries(tree, query)
                #expect(rows.map(\\.id) == expected.map(\\.0) && rows.map(\\.depth) == expected.map(\\.1),
                        "Portfolio mismatch for filter=\\(filter) query=\\(search.debugDescription)")
            }
        }
    }

''')
s=s[:s.index('    private func referenceEntries')]+'''    private func referenceEntries(_ tree: WorkTreeProjection, _ query: PortfolioQuery) -> [(WorkId, Int)] {
        var result: [(WorkId, Int)] = []
        func visit(_ work: Work, depth: Int, ancestorMatches: Bool) {
            let titleMatches = ancestorMatches || work.title.localizedStandardContains(query.search)
                || work.shortName?.localizedStandardContains(query.search) == true
            let included = switch query.filter {
            case .all: !query.filtered || work.ended == nil
            case .waiting: !tree.waitingItems(for: work.id).isEmpty
            case .done: work.ended != nil
            default: tree.status(for: work.id)?.status.rawValue == query.filter.rawValue
            }
            let position = result.count
            result.append((work.id, depth))
            for child in tree.children(of: work.id) {
                visit(child, depth: depth + 1, ancestorMatches: titleMatches)
            }
            let matches = titleMatches || work.id.rawValue.localizedStandardContains(query.search)
            if result.count == position + 1 && !(included && matches) { result.removeLast() }
        }
        for root in tree.topLevelIds.compactMap(tree.work) {
            visit(root, depth: 0, ancestorMatches: query.search.isEmpty)
        }
        return result
    }
}
'''
p.write_text(s)
p=tests/'WorkStoreTests.swift'
s=p.read_text()
cut('    @Test(.timeLimit(.minutes(1)))\n    func entryListsWalkOnce','    @Test func expandedSidebar', '')
cut('        #expect(first.entries(.working)', '        var machines = snapshot.machines', '''        #expect(first.portfolioRows(filter).isEmpty)
        #expect(first.portfolioRows(.init(filter: .idle)).isEmpty)

''')
cut('        _ = next.catalog', '        for _ in 0..<3', '')
s=s.replace('next.entryWalks == 2','next.entryWalks == 1')
s=s.replace('next.entries(.idle)', 'next.portfolioRows(.init(filter: .idle))').replace('next.entries(.idle, search: "Fixture Work 4")','next.portfolioRows(.init(filter: .idle, search: "Fixture Work 4"))')
s=s.replace('store.projection.entries(.waiting)','store.projection.portfolioRows(.init(filter: .waiting))').replace('store.projection.ancestors(of: task).reversed().map(\\.id) + [task]','store.projection.branchPath(to: task).reversed() + [task]')
s=s.replace('machineFrameCarriesWorkTreeEntryListsButRewalksStateFilters','machineFrameRefreshesPortfolioFiltersOnce')
p.write_text(s)
p=tests/'WorkDesktopTests.swift'
s=p.read_text().replace('store.projection.entries(.working)','store.projection.portfolioRows(.init(filter: .working))').replace('store.projection.entries(.waiting, search: "Delivery").map(\\.id) == matches.map(\\.id)','store.projection.portfolioRows(.init(filter: .waiting, search: "Delivery")).map(\\.id) == matches.dropFirst().map(\\.id)')
p.write_text(s)
p=tests/'WorkDesktopNavigationTests.swift'
s=p.read_text().replace('live.workingOrder == [work.workId]','live.portfolioRows(.init(filter: .working)).last?.id == work.workId').replace('projection.workingOrder == [work]', 'projection.portfolioRows(.init(filter: .working)).last?.id == work').replace('projection.workingOrder.isEmpty','projection.workingWorkCount == 0')
p.write_text(s)
