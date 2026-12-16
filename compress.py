from pathlib import Path
mac=Path('swift/LoopflowMac/Work')
tests=Path('swift/LoopflowTests')
p=mac/'WorkTreeProjection.swift'
s=p.read_text().replace('import Loopflow\n','import Loopflow\nimport os\n',1)
def cut(a,b,t):
    global s
    start=s.index(a)
    s=s[:start]+t+s[s.index(b,start):]
s=s.replace('PortfolioScope: String, Codable, CaseIterable, Sendable','PortfolioScope: String, Codable, Sendable')
s=s.replace('struct Entry: Identifiable {','struct Entry: Identifiable, Sendable {').replace('        let depth: Int\n        var id:', '        let depth: Int\n        let isMatch: Bool\n        var id:')
cut('    enum RecordStanding','    struct Rollup','')
s=s.replace('        let standing: RecordStanding','        let setAside: [Report<RepositoryRegistration>]')
s=s.replace('        let filtered: Bool\n        let collapsed: Bool','        let expanded: Bool?').replace('        var hasChildren: Bool { rollup != nil }\n','')
cut('    private struct EntryKey:', '    private let sourceWorks:', '''    private struct Memo: Sendable {
        var searchIndex: WorkSearchIndex?
        var catalogSearch: (text: String, entries: [Entry])?
        var portfolios: [(query: PortfolioQuery, hiddenSelection: WorkId?, rows: [PortfolioRow])] = []
        var walks = 0

        mutating func index(for search: String, works: [Work]) -> WorkSearchIndex? {
            guard !search.isEmpty else { return nil }
            if searchIndex == nil { searchIndex = WorkSearchIndex(works: works) }
            return searchIndex
        }
    }

    private let memo: OSAllocatedUnfairLock<Memo>
    private(set) var catalog: [Entry] = []
''')
s=s.replace('    private var setAside: [WorkId: [Report<RepositoryRegistration>]] = [:]', '    private var setAside: Set<WorkId> = []')
s=s.replace('    /// Live, unended Work that is running and asks nothing of the person, in tree order.\n    private(set) var workingOrder: [WorkId] = []','    private(set) var workingWorkCount = 0')
s=s.replace('            memo = EntryMemo(carrying: previous.memo.machineIndependent)','''            catalog = previous.catalog
            memo = OSAllocatedUnfairLock(initialState: previous.memo.withLock {
                Memo(searchIndex: $0.searchIndex, catalogSearch: $0.catalogSearch)
            })''')
s=s.replace('            memo = EntryMemo()', '            memo = OSAllocatedUnfairLock(initialState: Memo())')
s=s.replace('                topLevelIds = roots\n            }','''                topLevelIds = roots
            }
            catalog = entries(roots: roots, index: nil)''')
s=s.replace('        summarize(entries(.all))','        summarize(catalog)')
cut('    func entries(_ filter:', '    // Visit live stops', '''    var entryWalks: Int { memo.withLock { $0.walks } }
    var hasSearchIndex: Bool { memo.withLock { $0.searchIndex != nil } }

    /// The binding and routing pickers include My Work and every saved record.
    func catalog(matching search: String) -> [Entry] {
        guard !search.isEmpty else { return catalog }
        return memo.withLock { cache in
            if let last = cache.catalogSearch, last.text == search { return last.entries }
            let index = cache.index(for: search, works: sourceWorks)
            let result = entries(roots: rootIds, index: index, search: search)
            cache.catalogSearch = (search, result)
            cache.walks += 1
            return result
        }
    }

    // A title match includes descendants. An ID match includes only that Work.
    // Reserve each ancestor's position, then prune it if its entire branch missed.
    private func entries(roots: [WorkId], index: WorkSearchIndex?, search: String = "",
                         expanded: Set<WorkId>? = nil, focus: WorkId? = nil,
                         include: (Work) -> Bool = { _ in true }) -> [Entry] {
        func collect(_ matcher: WorkSearchIndex.Matcher?) -> [Entry] {
            var result: [Entry] = []
            result.reserveCapacity(expanded == nil && matcher == nil ? works.count : roots.count)
            func visit(_ id: WorkId, depth: Int, inBranch: Bool, ancestorMatches: Bool) {
                guard let work = works[id] else { return }
                let inBranch = inBranch || focus == id
                let titleMatches = ancestorMatches || matcher?.matchesTitleOrShortName(work) == true
                let matches = inBranch && (titleMatches || matcher?.matchesID(work) == true) && include(work)
                let position = result.count
                result.append(Entry(work: work, depth: depth, isMatch: matches))
                if let children = childIds[id], expanded?.contains(id) != false {
                    for child in children {
                        visit(child, depth: depth + 1, inBranch: inBranch, ancestorMatches: titleMatches)
                    }
                }
                if !matches && result.count == position + 1 { result.removeLast() }
            }
            for root in roots { visit(root, depth: 0, inBranch: focus == nil, ancestorMatches: matcher == nil) }
            return result
        }
        guard let index else { return collect(nil) }
        return index.withMatcher(for: PreparedQuery(search), collect)
    }

''')
s=s.replace('case .working: workingOrder.append(entry.id)','case .working: workingWorkCount += 1').replace('setAside[entry.id] = records','setAside.insert(entry.id)')
cut('    func standing(of', '    // A pending Attend','')
s=s.replace('var hidden = Set(setAside.keys)','var hidden = setAside')
cut('        return memo.portfolio(query', '    private func matchesFilter', '''        return memo.withLock { cache in
            if let hit = cache.portfolios.first(where: { $0.query == query && $0.hiddenSelection == hiddenSelection }) {
                return hit.rows
            }
            let hidden = setAsideIDs(attended: query.attended)
            let roots = topLevelIds.filter { query.scope == .allRecords || !hidden.contains($0) }
            let labels = disambiguators(for: roots)
            let index = cache.index(for: query.search, works: sourceWorks)
            let expanded = query.filtered ? nil : query.expanded
            let entries = entries(roots: roots, index: index, search: query.search,
                                  expanded: expanded, focus: query.focusBranch) {
                expanded != nil || matchesFilter($0, query)
            }
            let rows = entries.map { entry in
                let id = entry.id
                let rollup = rollups[id]
                let disclosure = rollup == nil ? nil : expanded?.contains(id)
                let direct = entry.isMatch ? execution(for: id, machine: query.machine) : nil
                let machine = entry.work.owner?.machineId ?? attendedOwners[id]?.min() ?? direct?.machine
                return PortfolioRow(
                    work: entry.work, depth: entry.depth, rollup: rollup,
                    setAside: hidden.contains(id) ? registrations[id] ?? [] : [], disambiguator: labels[id],
                    expanded: disclosure, hidesActive: id == hiddenSelection,
                    execution: disclosure == false ? rollup?.strongestExecution : direct,
                    machine: query.machine ?? machine
                )
            }
            // Keep the sidebar and canvas hot without retaining every search keystroke.
            if cache.portfolios.count == 2 { cache.portfolios.removeFirst() }
            cache.portfolios.append((query, hiddenSelection, rows))
            cache.walks += 1
            return rows
        }
    }

    /// Called only when a Projects search returns no rows. Count hits, excluding context rows.
    func setAsideMatchCount(_ query: PortfolioQuery) -> Int {
        guard query.scope == .projects, !query.search.isEmpty else { return 0 }
        let hidden = setAsideIDs(attended: query.attended)
        guard !hidden.isEmpty else { return 0 }
        let index = memo.withLock { $0.index(for: query.search, works: sourceWorks) }
        return entries(roots: topLevelIds.filter(hidden.contains), index: index, search: query.search,
                       focus: query.focusBranch) { matchesFilter($0, query) }.count(where: \\.isMatch)
    }

''')
p.write_text(s)
for p in [*mac.glob('*.swift'),*tests.glob('*.swift')]:
    s=p.read_text()
    s=s.replace('.entries(.all, search: ','.catalog(matching: ').replace('.entries(.all)', '.catalog')
    s=s.replace('.workingOrder.count', '.workingWorkCount')
    if p.name=='WorkSidebarView.swift':
        s=s.replace('entry.hasChildren && !entry.collapsed && !entry.filtered','entry.expanded == true').replace('entry.collapsed && entry.hasChildren', 'entry.expanded == false').replace('entry.hasChildren && !entry.filtered ? !entry.collapsed : nil', 'entry.expanded')
    if p.name=='WorkOutlinerTable.swift':
        s=s.replace('if case .setAside(let reports) = standing {\n            return reports.map','if !setAside.isEmpty {\n            return setAside.map').replace('row.hasChildren && !row.filtered && right == row.collapsed','row.expanded == !right').replace('if let row, row.hasChildren && !row.filtered {','if let expanded = row?.expanded {').replace('row.collapsed ? palette.collapsed : palette.expanded','expanded ? palette.expanded : palette.collapsed').replace('row.collapsed ? "Expand " : "Collapse "','expanded ? "Collapse " : "Expand "')
    if p.name=='WorkPortfolioTests.swift':
        cut('            guard case .setAside', '            #expect(reports.first', '')
        s=s.replace('reports.first?.value.sentence','row.setAside.first?.value.sentence').replace('&& $0.collapsed','&& $0.expanded == false').replace('first?.collapsed == true','first?.expanded == false').replace('allSatisfy { $0.filtered }','allSatisfy { $0.expanded == nil }')
    if p.name=='WorkFixtureTransport.swift':
        s=s.replace('    private(set) var runReadIds: [RunId] = []\n','').replace('        runReadIds.append(id)\n','')
        cut('    func registerRun(', '    func run(_ id:', '')
    if s!=p.read_text(): p.write_text(s)
