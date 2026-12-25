import Foundation
import Testing

@testable import Loopflow
@testable import LoopflowDesign
@testable import LoopflowMac

struct WorkSearchProjectionTests {
    @Test func preparedQueryAndASCIISearchBufferMatchLocalizedStandardContains() {
        let haystacks = [
            "",
            "Alpha",
            "Reduce Desktop Outliner draw time",
            "df86a9-reduce-desktop-outliner",
            "Café — ⌘K Palette",
            "Cafe\u{0301} decomposed",
            "Straße in Berlin",
            "ﬁle ligature",
            "🚀 Ship fast",
            "作業アイテム",
            NSString(string: "Bridged NSString Value") as String,
        ]
        let queries = [
            "",
            "a",
            "ALPHA",
            "outliner",
            "DF86A9",
            "reduce-desktop",
            "cafe",
            "café",
            "CAFÉ",
            "Cafe\u{0301}",
            "—",
            "⌘k",
            "straße",
            "strasse",
            "file",
            "🚀",
            "作業",
            "bridged",
            "nonexistent-needle-longer-than-short-haystack",
        ]

        var buffer = ASCIISearchBuffer()
        let ranges = haystacks.map { buffer.append($0) }

        for queryText in queries {
            let query = PreparedQuery(queryText)
            for (index, haystack) in haystacks.enumerated() {
                let expected = haystack.localizedStandardContains(queryText)
                #expect(
                    query.matches(haystack) == expected,
                    "PreparedQuery mismatch for haystack=\(haystack.debugDescription) query=\(queryText.debugDescription)"
                )
                let buffered: Bool
                if let range = ranges[index], let needle = query.asciiNeedle {
                    buffered = buffer.contains(needle, in: range)
                } else {
                    buffered = haystack.localizedStandardContains(queryText)
                }
                #expect(
                    buffered == expected,
                    "ASCIISearchBuffer mismatch for haystack=\(haystack.debugDescription) query=\(queryText.debugDescription)"
                )
            }
        }
    }

    @Test func localeGuardDisablesASCIIFastPathForSpecialCollationLocales() {
        for id in ["en_US", "en_GB", "fr_FR", "de_DE", "ja_JP", "es_ES"] {
            #expect(PreparedQuery.supportsASCIIFastPath(locale: Locale(identifier: id)), "Expected fast path for \(id)")
            #expect(PreparedQuery("abc", locale: Locale(identifier: id)).asciiNeedle == Array("abc".utf8))
        }
        for id in ["tr_TR", "az_AZ", "da_DK", "nb_NO", "cs_CZ", "sk_SK", "hu_HU", "hr_HR", "cy_GB", "es_ES@collation=traditional"] {
            #expect(!PreparedQuery.supportsASCIIFastPath(locale: Locale(identifier: id)), "Expected fallback for \(id)")
            #expect(PreparedQuery("abc", locale: Locale(identifier: id)).asciiNeedle == nil)
        }
    }

    @MainActor @Test func workIDPrefixesAgreeAcrossWorkSearches() async throws {
        struct Case: Decodable {
            let id: WorkId
            let term: String
            let matches: Bool
        }
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../tests/fixtures/work_id_search.json")
        let cases = try JSONDecoder().decode([Case].self, from: Data(contentsOf: url))
        let works = try Set(cases.map(\.id)).map {
            try makeWork(id: $0.rawValue, parent: nil, shortName: nil, title: "Queue", rank: 0)
        }
        let list = WorkList(works: works, revisions: Revisions([:]))
        try await withPalette(.init(work: list)) { store, palette in
            palette.open(.search, in: store)
            for test in cases {
                let id = test.id
                let query = PreparedQuery(test.term, locale: Locale(identifier: "tr_TR"))
                #expect(query.leadsID(NSString(string: id.rawValue) as String) == test.matches, "\(test)")
                let catalog = store.projection.catalog(matching: test.term)
                #expect(catalog.contains { $0.id == id } == test.matches, "\(test)")
                let rows = store.projection.portfolioRows(.init(search: test.term))
                #expect(rows.contains { $0.id == id } == test.matches, "\(test)")
                palette.text = test.term
                let found = palette.results.contains { result in
                    guard case .visit(let address) = result.destination else { return false }
                    return address.place == .work(id)
                }
                #expect(found == test.matches, "\(test)")
            }
        }
        #expect(PreparedQuery("ITEM", locale: Locale(identifier: "tr_TR")).leadsID("item"))
    }

    @MainActor @Test func projectionSearchMatchesReferenceSemanticsAcrossTreeAndFilters() async throws {
        let works = try [
            makeWork(id: "root_alpha", parent: nil, shortName: "platform", title: "Alpha Root", rank: 1),
            makeWork(id: "child_cafe", parent: "root_alpha", shortName: "cafe-area", title: "Café — ⌘K Palette", rank: 2),
            makeWork(id: "leaf_zeta", parent: "child_cafe", shortName: nil, title: "Zeta Leaf", rank: 3),
            makeWork(id: "parent_id_only", parent: nil, shortName: "ops", title: "Unrelated Parent", identifier: "LOO-913", rank: 4),
            makeWork(id: "child_under_id_parent", parent: "parent_id_only", shortName: nil, title: "Unrelated Child", rank: 5),
            makeWork(id: "deep_target_99", parent: "child_under_id_parent", shortName: "Straße", title: "Deep Target", rank: 6),
            makeWork(id: "ended_item", parent: "parent_id_only", shortName: "archived", title: "Archived Done Item", ended: true, rank: 7),
        ]

        let projection = WorkTreeProjection(works: works, machines: [:])

        // Verify ancestorMatches split explicitly:
        // 1. Title/shortName match propagates to descendants.
        let platformEntries = projection.catalog(matching: "platform")
        #expect(platformEntries.map(\.id.rawValue) == ["root_alpha", "child_cafe", "leaf_zeta"])
        #expect(platformEntries.map(\.depth) == [0, 1, 2])

        // 2. ID-only match on parent does NOT propagate to unrelated descendants.
        let parentIDEntries = projection.catalog(matching: "parent_id_only")
        #expect(parentIDEntries.map(\.id.rawValue) == ["parent_id_only"])
        #expect(parentIDEntries.map(\.depth) == [0])

        let tracked = projection.catalog(matching: "loo-913")
        #expect(tracked.map(\.id.rawValue) == ["parent_id_only"])
        #expect(projection.catalog(matching: "issue-parent_id_only").isEmpty)

        // 3. ID match on deep descendant keeps ancestor chain and prunes unrelated siblings.
        let deepIDEntries = projection.catalog(matching: "deep_target_99")
        #expect(deepIDEntries.map(\.id.rawValue) == ["parent_id_only", "child_under_id_parent", "deep_target_99"])
        #expect(deepIDEntries.map(\.depth) == [0, 1, 2])

        let queries = [
            "",
            "alpha",
            "PLATFORM",
            "cafe",
            "café",
            "cafe-area",
            "⌘k",
            "zeta",
            "loo-913",
            "913",
            "target_99",
            "parent_id_only",
            "deep_target_99",
            "straße",
            "strasse",
            "archived",
            "no-match-anywhere",
        ]
        checkPortfolio(projection, queries: queries)

        let list = WorkList(works: works, revisions: Revisions([:]))
        try await withPalette(.init(work: list)) { store, palette in
            palette.open(.search, in: store)
            for query in queries {
                palette.text = query
                let hits = palette.results.compactMap { result -> WorkId? in
                    guard case .visit(let address) = result.destination, case .work(let id) = address.place else { return nil }
                    return id
                }
                let prepared = PreparedQuery(query)
                let expected = works.filter { work in
                    query.isEmpty || prepared.leadsID(work.id.rawValue)
                        || [work.title, work.shortName, work.tracker?.identifier]
                        .contains { $0?.localizedStandardContains(query) == true }
                }
                #expect(hits == expected.map(\.id), "Palette mismatch for \(query)")
            }
        }
        #expect(projection.catalog(matching: "archived").last?.id == WorkId("ended_item"))
    }

    @Test func searchIndexBuildsLazilyAndCarriesAcrossMachineFrames() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let studio = try #require(snapshot.machines.first { $0.value.label == "Studio Mac" })

        let first = WorkTreeProjection(works: works, machines: snapshot.machines)
        #expect(!first.hasSearchIndex)

        let delivered = first.catalog(matching: "Delivery")
        #expect(!delivered.isEmpty)
        #expect(first.hasSearchIndex)
        #expect(first.entryWalks == 1)

        var machines = snapshot.machines
        machines[studio.key]?.stateReach = .live
        let carried = WorkTreeProjection(works: works, machines: machines, carrying: first)
        #expect(carried.hasSearchIndex)
        #expect(carried.catalog(matching: "Delivery").map(\.id) == delivered.map(\.id))
        #expect(carried.entryWalks == 0)

        let trimmed = WorkTreeProjection(works: Array(works.dropLast()), machines: machines, carrying: carried)
        #expect(!trimmed.hasSearchIndex)
    }

    @Test func liveMachineFiltersAndSearchMatchReferenceImplementation() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let liveMachines = snapshot.machines.mapValues { report in
            var copy = report
            copy.stateReach = .live
            return copy
        }
        let projection = WorkTreeProjection(works: works, machines: liveMachines)
        let waitingWork = try #require(projection.waiting.first?.work.rawValue)
        let workingWork = try #require(works.first { projection.status(for: $0.id)?.status == .working })
        checkPortfolio(projection, queries: ["", "Delivery", "fixture", waitingWork, workingWork.id.rawValue, "no-such-work"])
    }

    @MainActor @Test func exactIdentityLeadsEvenBeyondThePaletteLimit() async throws {
        let partial = try (0...84).map { number in
            try makeWork(id: "item-\(number)", parent: nil, shortName: nil, title: "Queue \(number)",
                         identifier: "LOO-12\(number)", rank: UInt32(number))
        }
        let exact = try makeWork(id: "item", parent: nil, shortName: nil, title: "Review queue",
                                 identifier: "LOO-12", rank: 85)
        let list = WorkList(works: partial + [exact], revisions: Revisions([:]))
        try await withPalette(.init(work: list)) { store, palette in
            store.navigate(to: .init(place: .work(partial[1].id)))
            palette.open(.search, in: store)
            for term in ["ITEM", "loo-12"] {
                palette.text = term
                #expect(palette.rows.count == 80)
                #expect(palette.index == 0 && palette.highlighted == .work(exact.id))
                #expect(palette.rows[1].title == partial[1].title)
                #expect(store.projection.portfolioRows(.init(search: term)).map(\.id) == list.works.map(\.id))
            }
            palette.commit(in: store)
            #expect(store.canvas == .work(exact.id))
        }
    }

    private func checkPortfolio(_ tree: WorkTreeProjection, queries: [String]) {
        let expanded = Set(tree.rollups.keys)
        for filter in WorkStatusFilter.allCases {
            for search in queries {
                let query = PortfolioQuery(filter: filter, search: search, expanded: expanded)
                let rows = tree.portfolioRows(query)
                let expected = referenceEntries(tree, query)
                #expect(rows.map(\.id) == expected.map(\.0) && rows.map(\.depth) == expected.map(\.1),
                        "Portfolio mismatch for filter=\(filter) query=\(search.debugDescription)")
            }
        }
    }

    private func makeWork(
        id: String,
        parent: String?,
        shortName: String?,
        title: String,
        identifier: String? = nil,
        ended: Bool = false,
        rank: UInt32
    ) throws -> Work {
        let json: [String: Any] = [
            "id": id,
            "parent_id": parent ?? NSNull(),
            "short_name": shortName ?? NSNull(),
            "title": title,
            "repository": NSNull(),
            "tracker": identifier.map { [
                "provider": "linear", "kind": "issue", "external_id": "issue-\(id)",
                "identifier": $0, "url": NSNull(),
            ] as [String: Any] } ?? NSNull(),
            "doc": NSNull(),
            "chat": NSNull(),
            "ended": ended ? ["reason": "completed", "at": 1_700_000_000] : NSNull(),
            "rank": rank,
            "owner": NSNull(),
        ]
        let data = try JSONSerialization.data(withJSONObject: json)
        return try JSONDecoder().decode(Work.self, from: data)
    }

    private func referenceEntries(_ tree: WorkTreeProjection, _ query: PortfolioQuery) -> [(WorkId, Int)] {
        var visible: Set<WorkId> = []
        let prepared = PreparedQuery(query.search)
        for entry in tree.catalog {
            let work = entry.work
            let included = switch query.filter {
            case .all: !query.filtered || work.ended == nil
            case .waiting: !tree.waitingItems(for: work.id).isEmpty
            case .done: work.ended != nil
            default: tree.status(for: work.id)?.status.rawValue == query.filter.rawValue
            }
            guard included else { continue }
            let path = [work] + tree.branchPath(to: work.id).compactMap(tree.work)
            if query.search.isEmpty || prepared.leadsID(work.id.rawValue)
                || work.tracker?.identifier?.localizedStandardContains(query.search) == true
                || path.contains(where: {
                    $0.title.localizedStandardContains(query.search)
                        || $0.shortName?.localizedStandardContains(query.search) == true
                }) {
                visible.formUnion(path.map(\.id))
            }
        }
        return tree.catalog.compactMap { entry in
            guard visible.contains(entry.id), entry.depth > 0 || tree.topLevelIds.contains(entry.id) else { return nil }
            return (entry.id, tree.branchPath(to: entry.id).count)
        }
    }
}
