import Foundation
import Testing

@testable import Loopflow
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

    @Test func asciiSearchBufferAppendJoinedPreservesCrossFieldSpacesAndRollback() {
        var buffer = ASCIISearchBuffer()
        let commandRange = buffer.appendJoined(["Companion", "Workflow"])
        let nonASCIIRange = buffer.appendJoined(["Café", "Work", "df86a9"])
        let workRange = buffer.appendJoined(["All Work", "Work", ""])
        let taskRange = buffer.appendJoined(["Short", "Work", "df86a9", "Full Title"])

        #expect(commandRange != nil)
        #expect(nonASCIIRange == nil)
        #expect(workRange != nil)
        #expect(taskRange != nil)

        let companionQuery = PreparedQuery("companion workflow")
        let workSpaceQuery = PreparedQuery("work ")
        let crossFieldQuery = PreparedQuery("work df86a9")

        #expect(buffer.contains(companionQuery.asciiNeedle!, in: commandRange!))
        #expect(!buffer.contains(workSpaceQuery.asciiNeedle!, in: commandRange!))
        #expect(buffer.contains(workSpaceQuery.asciiNeedle!, in: workRange!))
        #expect(buffer.contains(crossFieldQuery.asciiNeedle!, in: taskRange!))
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

    @Test func projectionSearchMatchesReferenceSemanticsAcrossTreeAndFilters() throws {
        let works = try [
            makeWork(id: "root_alpha", parent: nil, shortName: "platform", title: "Alpha Root", rank: 1),
            makeWork(id: "child_cafe", parent: "root_alpha", shortName: "cafe-area", title: "Café — ⌘K Palette", rank: 2),
            makeWork(id: "leaf_zeta", parent: "child_cafe", shortName: nil, title: "Zeta Leaf", rank: 3),
            makeWork(id: "parent_id_only", parent: nil, shortName: "ops", title: "Unrelated Parent", rank: 4),
            makeWork(id: "child_under_id_parent", parent: "parent_id_only", shortName: nil, title: "Unrelated Child", rank: 5),
            makeWork(id: "deep_target_99", parent: "child_under_id_parent", shortName: "Straße", title: "Deep Target", rank: 6),
            makeWork(id: "ended_item", parent: "parent_id_only", shortName: "archived", title: "Archived Done Item", ended: true, rank: 7),
        ]

        let projection = WorkTreeProjection(works: works, machines: [:])

        // Verify ancestorMatches split explicitly:
        // 1. Title/shortName match propagates to descendants.
        let platformEntries = projection.entries(.all, search: "platform")
        #expect(platformEntries.map(\.id.rawValue) == ["root_alpha", "child_cafe", "leaf_zeta"])
        #expect(platformEntries.map(\.depth) == [0, 1, 2])

        // 2. ID-only match on parent does NOT propagate to unrelated descendants.
        let parentIDEntries = projection.entries(.all, search: "parent_id_only")
        #expect(parentIDEntries.map(\.id.rawValue) == ["parent_id_only"])
        #expect(parentIDEntries.map(\.depth) == [0])

        // 3. ID match on deep descendant keeps ancestor chain and prunes unrelated siblings.
        let deepIDEntries = projection.entries(.all, search: "deep_target_99")
        #expect(deepIDEntries.map(\.id.rawValue) == ["parent_id_only", "child_under_id_parent", "deep_target_99"])
        #expect(deepIDEntries.map(\.depth) == [0, 1, 2])

        // Exhaustive parity against reference localizedStandardContains implementation across all filters and queries.
        let queries = [
            "",
            "alpha",
            "PLATFORM",
            "cafe",
            "café",
            "cafe-area",
            "⌘k",
            "zeta",
            "parent_id_only",
            "deep_target_99",
            "straße",
            "strasse",
            "archived",
            "no-match-anywhere",
        ]
        for filter in WorkStatusFilter.allCases {
            for query in queries {
                let actual = projection.entries(filter, search: query).map { ($0.id, $0.depth) }
                let expected = referenceEntries(works: works, projection: projection, filter: filter, search: query)
                #expect(
                    actual.map(\.0) == expected.map(\.0) && actual.map(\.1) == expected.map(\.1),
                    "Parity mismatch for filter=\(filter) query=\(query.debugDescription)"
                )
            }
        }
    }

    @Test func searchIndexBuildsLazilyAndCarriesAcrossMachineFrames() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let studio = try #require(snapshot.machines.first { $0.value.label == "Studio Mac" })

        let first = WorkTreeProjection(works: works, machines: snapshot.machines)
        #expect(!first.hasSearchIndex)
        #expect(first.entryWalks == 1)

        _ = first.entries(.all)
        #expect(!first.hasSearchIndex)
        #expect(first.entryWalks == 1)

        let delivered = first.entries(.all, search: "Delivery")
        #expect(!delivered.isEmpty)
        #expect(first.hasSearchIndex)
        #expect(first.entryWalks == 2)

        // Repeat query hits memo without extra walk.
        #expect(first.entries(.all, search: "Delivery").map(\.id) == delivered.map(\.id))
        #expect(first.entryWalks == 2)

        // Machine frame with identical works carries both .all search results and WorkSearchIndex.
        var machines = snapshot.machines
        machines[studio.key]?.stateReach = .live
        let carried = WorkTreeProjection(works: works, machines: machines, carrying: first)
        #expect(carried.hasSearchIndex)
        #expect(carried.entries(.all, search: "Delivery").map(\.id) == delivered.map(\.id))
        #expect(carried.entryWalks == 0)

        // New query on carried projection reuses carried WorkSearchIndex.
        let workingSearch = carried.entries(.working, search: "Fixture")
        #expect(carried.entryWalks == 1)
        let expectedWorking = referenceEntries(works: works, projection: carried, filter: .working, search: "Fixture")
        #expect(workingSearch.map(\.id) == expectedWorking.map(\.0))

        // Different works drops carried WorkSearchIndex.
        let trimmed = WorkTreeProjection(works: Array(works.dropLast()), machines: machines, carrying: carried)
        #expect(!trimmed.hasSearchIndex)
        #expect(trimmed.entryWalks == 1)
    }

    @MainActor
    @Test func unfilteredColumnFlagsMatchScanAndIgnoreUnknownWorkReports() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let liveMachines = snapshot.machines.mapValues { report in
            var copy = report
            copy.stateReach = .live
            return copy
        }

        // 1. Full tree with live reports: unfiltered O(1) matches full scan in both modes.
        let full = WorkTreeProjection(works: works, machines: liveMachines)
        let fullEntries = full.entries(.all)
        for compact in [false, true] {
            for unboundCount in [0, 1] {
                let fast = WorkTable.fields(
                    entries: fullEntries,
                    unboundCount: unboundCount,
                    projection: full,
                    unfiltered: true,
                    compact: compact
                )
                let scanned = WorkTable.fields(
                    entries: fullEntries,
                    unboundCount: unboundCount,
                    projection: full,
                    unfiltered: false,
                    compact: compact
                )
                #expect(fast == scanned)
            }
        }
        #expect(full.hasAnyState)
        #expect(full.hasAnyFlow)
        #expect(full.hasAnyOpenCheckpoint)

        // 2. Tree containing only works absent from machine reports: flags stay false even though machines report other works.
        let unrelatedWork = try makeWork(id: "unrelated_work", parent: nil, shortName: nil, title: "Standalone", rank: 1)
        let isolated = WorkTreeProjection(works: [unrelatedWork], machines: liveMachines)
        #expect(!isolated.hasAnyState)
        #expect(!isolated.hasAnyFlow)
        #expect(!isolated.hasAnyOpenCheckpoint)
        #expect(
            WorkTable.fields(
                entries: isolated.entries(.all),
                unboundCount: 0,
                projection: isolated,
                unfiltered: true
            ) == [.work, .attendance]
        )
        #expect(
            WorkTable.fields(
                entries: isolated.entries(.all),
                unboundCount: 2,
                projection: isolated,
                unfiltered: true
            ) == [.work, .state, .attendance]
        )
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
        let workingWork = try #require(projection.workingOrder.first?.rawValue)
        let queries = ["", "Delivery", "fixture", waitingWork, workingWork, "no-such-work"]

        for filter in WorkStatusFilter.allCases {
            for query in queries {
                let actual = projection.entries(filter, search: query)
                let expected = referenceEntries(works: works, projection: projection, filter: filter, search: query)
                #expect(
                    actual.map(\.id) == expected.map(\.0) && actual.map(\.depth) == expected.map(\.1),
                    "Live filter parity mismatch for filter=\(filter) query=\(query.debugDescription)"
                )
            }
        }
    }

    private func makeWork(
        id: String,
        parent: String?,
        shortName: String?,
        title: String,
        ended: Bool = false,
        rank: UInt32
    ) throws -> Work {
        let json: [String: Any] = [
            "id": id,
            "parent_id": parent ?? NSNull(),
            "short_name": shortName ?? NSNull(),
            "title": title,
            "repository": NSNull(),
            "tracker": NSNull(),
            "doc": NSNull(),
            "chat": NSNull(),
            "ended": ended ? ["reason": "completed", "at": 1_700_000_000] : NSNull(),
            "rank": rank,
            "owner": NSNull(),
        ]
        let data = try JSONSerialization.data(withJSONObject: json)
        return try JSONDecoder().decode(Work.self, from: data)
    }

    private func referenceEntries(
        works: [Work],
        projection: WorkTreeProjection,
        filter: WorkStatusFilter,
        search: String
    ) -> [(WorkId, Int)] {
        let byId = Dictionary(works.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var roots: [WorkId] = []
        var children: [WorkId: [WorkId]] = [:]
        for work in works {
            if let parent = work.parentId, byId[parent] != nil {
                children[parent, default: []].append(work.id)
            } else {
                roots.append(work.id)
            }
        }
        let matches: [WorkId] = switch filter {
        case .all: []
        case .waiting: works.map(\.id).filter { !projection.waitingItems(for: $0).isEmpty }
        case .working: projection.workingOrder
        case .stopped: projection.states.keys.filter { projection.status(for: $0)?.status == .stopped }
        case .idle: projection.states.keys.filter { projection.status(for: $0)?.status == .idle }
        case .done: byId.values.filter { $0.ended != nil }.map(\.id)
        }
        let matching = Set(matches)
        var visible: Set<WorkId> = []
        for id in matches {
            var next: WorkId? = id
            while let work = next, visible.insert(work).inserted {
                next = byId[work]?.parentId
            }
        }
        var result: [(WorkId, Int)] = []
        func collect(_ id: WorkId, at depth: Int, ancestorMatches: Bool) {
            guard filter == .all || visible.contains(id), let work = byId[id] else { return }
            let matches = ancestorMatches || work.title.localizedStandardContains(search)
                || work.shortName?.localizedStandardContains(search) == true
            let index = result.count
            result.append((work.id, depth))
            for child in children[id] ?? [] { collect(child, at: depth + 1, ancestorMatches: matches) }
            if result.count == index + 1 {
                let matchesSearch = matches || id.rawValue.localizedStandardContains(search)
                if !matchesSearch || (filter != .all && !matching.contains(id)) {
                    result.removeLast()
                }
            }
        }
        for root in roots { collect(root, at: 0, ancestorMatches: search.isEmpty) }
        return result
    }
}
