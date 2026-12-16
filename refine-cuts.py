from pathlib import Path
mac=Path('swift/LoopflowMac/Work')
p=mac/'WorkTreeProjection.swift'
s=p.read_text()
def cut(a,b,t):
    global s
    start=s.index(a)
    s=s[:start]+t+s[s.index(b,start):]
cut('        mutating func index(for search:', '    }\n\n    private let memo:', '''        mutating func withMatcher<T>(for search: String, works: [Work],
                                     _ body: (WorkSearchIndex.Matcher?) -> T) -> T {
            guard !search.isEmpty else { return body(nil) }
            let index = searchIndex ?? WorkSearchIndex(works: works)
            searchIndex = index
            return index.withMatcher(for: PreparedQuery(search), body)
        }
''')
s=s.replace('catalog = entries(roots: roots, index: nil)','catalog = entries(roots: roots)')
s=s.replace('''            let index = cache.index(for: search, works: sourceWorks)
            let result = entries(roots: rootIds, index: index, search: search)''','''            let result = cache.withMatcher(for: search, works: sourceWorks) {
                entries(roots: rootIds, matcher: $0)
            }''')
cut('    private func entries(roots:', '    // Visit live stops', '''    private func entries(roots: [WorkId], matcher: WorkSearchIndex.Matcher? = nil,
                         portfolio: PortfolioQuery? = nil) -> [Entry] {
        let filter = portfolio.flatMap { $0.filtered ? $0 : nil }
        let expanded = filter == nil ? portfolio?.expanded : nil
        var result: [Entry] = []
        result.reserveCapacity(portfolio == nil && matcher == nil ? works.count : roots.count)
        func visit(_ id: WorkId, depth: Int, inBranch: Bool, ancestorMatches: Bool) {
            guard let work = works[id] else { return }
            let inBranch = inBranch || filter?.focusBranch == id
            let titleMatches = ancestorMatches || matcher?.matchesTitleOrShortName(work) == true
            let matches = inBranch && (titleMatches || matcher?.matchesID(work) == true)
                && (filter.map { matchesFilter(work, $0) } ?? true)
            let position = result.count
            result.append(Entry(work: work, depth: depth, isMatch: matches))
            if let children = childIds[id], expanded?.contains(id) != false {
                for child in children {
                    visit(child, depth: depth + 1, inBranch: inBranch, ancestorMatches: titleMatches)
                }
            }
            if !matches && result.count == position + 1 { result.removeLast() }
        }
        for root in roots { visit(root, depth: 0, inBranch: filter?.focusBranch == nil, ancestorMatches: matcher == nil) }
        return result
    }

''')
cut('            let index = cache.index(for: query.search', '            let rows = entries.map', '''            let expanded = query.filtered ? nil : query.expanded
            let entries = cache.withMatcher(for: query.search, works: sourceWorks) { matcher in
                self.entries(roots: roots, matcher: matcher, portfolio: query)
            }
''')
cut('        let index = memo.withLock', '    private func matchesFilter', '''        return memo.withLock { cache in
            cache.withMatcher(for: query.search, works: sourceWorks) { matcher in
                entries(roots: topLevelIds.filter(hidden.contains), matcher: matcher, portfolio: query)
                    .count(where: \\.isMatch)
            }
        }
    }

''')
p.write_text(s)
p=mac/'WorkStore.swift'
s=p.read_text().replace('if row.expanded == !right {','if let expanded = row.expanded, expanded != right {')
p.write_text(s)
p=mac/'WorkOutlinerTable.swift'
s=p.read_text().replace('if let detail = row?.disambiguator {','if let labelDetail = row?.disambiguator {').replace('string: "   \\(detail)"','string: "   \\(labelDetail)"')
p.write_text(s)
p=Path('swift/LoopflowTests/WorkSearchProjectionTests.swift')
s=p.read_text()
s=s[:s.index('    private func referenceEntries')]+'''    private func referenceEntries(_ tree: WorkTreeProjection, _ query: PortfolioQuery) -> [(WorkId, Int)] {
        let roots = Set(tree.topLevelIds)
        var visible: Set<WorkId> = []
        for entry in tree.catalog {
            let work = entry.work
            let included = switch query.filter {
            case .all: !query.filtered || work.ended == nil
            case .waiting: !tree.waitingItems(for: work.id).isEmpty
            case .done: work.ended != nil
            default: tree.status(for: work.id)?.status.rawValue == query.filter.rawValue
            }
            guard included else { continue }
            let path = [work] + tree.ancestors(of: work.id).prefix(tree.branchPath(to: work.id).count)
            if query.search.isEmpty || work.id.rawValue.localizedStandardContains(query.search)
                || path.contains(where: {
                    $0.title.localizedStandardContains(query.search)
                        || $0.shortName?.localizedStandardContains(query.search) == true
                }) {
                visible.formUnion(path.map(\\.id))
            }
        }
        return tree.catalog.compactMap { entry in
            guard visible.contains(entry.id), roots.contains(entry.id) || entry.depth > 0 else { return nil }
            return (entry.id, tree.branchPath(to: entry.id).count)
        }
    }
}
'''
s=s.replace('        let roots = Set(tree.topLevelIds)\n','').replace('            let path = [work] + tree.ancestors(of: work.id).prefix(tree.branchPath(to: work.id).count)','            let path = [work] + tree.branchPath(to: work.id).compactMap(tree.work)').replace('guard visible.contains(entry.id), roots.contains(entry.id) || entry.depth > 0 else', 'guard visible.contains(entry.id), entry.depth > 0 || tree.topLevelIds.contains(entry.id) else')
p.write_text(s)
