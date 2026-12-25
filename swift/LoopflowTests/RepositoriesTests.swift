import Foundation
import Loopflow
import LoopflowDesign
import Testing
@testable import LoopflowMac

struct RepositoriesTests {
    @Test func cacheReadsRiseAndNewInputAndOutputShareTheLowerWing() throws {
        let data = Data("""
        {"turns":7106,"metered_turns":7105,"priced_turns":0,"cost_usd":null,
         "cached_input_tokens":15300000000,"uncached_input_tokens":700000000,"output_tokens":500000000}
        """.utf8)
        let fields = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let bucket = fields.merging(["start": 1_796_428_800]) { _, value in value }
        let series = try JSONDecoder().decode(UsageScaleSeries.self, from: JSONSerialization.data(withJSONObject: [
            "bucket_seconds": 3600, "totals": fields, "buckets": [bucket],
        ] as [String: Any]))
        #expect(series.bars == [.init(above: 15_300_000_000, below: 1_200_000_000)])
        let totals = series.totals
        #expect(totals.newTokens == 1_200_000_000)
        #expect(totals.totalTokens == 16_500_000_000)
        #expect(TokenCount.usedSentence(totals) == "16.5B tokens in \(7106.formatted()) turns, 95% from cache, 1 turn unmetered")
        #expect([850, 42_000, 178_000_000].map(TokenCount.compact) == ["850", "42K", "178M"])
    }

    @Test func unmeteredAndEmptyBucketsAreDifferentGaps() throws {
        let usage = try JSONDecoder().decode(RepositoryUsageSeries.self, from: loadFixtureData("contract_repository_usage.json"))
        let hour = try #require(usage.repositories.first?.series.hours24)
        #expect(hour.bars == [.init(above: nil, below: nil)])
        #expect(hour.totals.totalTokens == nil)
        #expect(TokenCount.usedSentence(hour.totals) == "1 turn unmetered")
        #expect(TokenCount.usedSentence(usage.unattributed.days30.totals) == "No tokens used")
    }

    @Test func magnificationFitsTheLargestLowerWingAcrossAllBuckets() {
        for (below, expected) in [(5.0, 10.0), (10, 5), (25, 2), (50, 1), (100, 0.5)] {
            let bars: [UsageButterfly.Bar] = [
                .init(above: 99, below: 1), .init(above: nil, below: nil), .init(above: 0, below: below),
            ]
            #expect(UsageButterfly.magnification(bars: bars) == expected)
        }
        #expect(UsageButterfly.magnification(bars: []) == 1)
    }
}

extension PortfolioFixture {
    static func usage() throws -> RepositoryUsageSeries {
        typealias Fields = [String: Any]
        var payload = try loadFixture("contract_repository_usage.json")
        let original = try #require((payload["repositories"] as? [Fields])?.first)
        func series(_ tokens: Int) throws -> Fields {
            var scales = try #require(original["series"] as? Fields)
            let anchor = try #require(payload["as_of"] as? Int)
            for (key, count) in [("hours_24", 24), ("days_7", 28), ("days_30", 30)] {
                var scale = try #require(scales[key] as? Fields)
                var totals = try #require(scale["totals"] as? Fields)
                totals["cached_input_tokens"] = tokens
                totals["uncached_input_tokens"] = 2
                totals["output_tokens"] = 1
                totals["turns"] = 1
                totals["metered_turns"] = 1
                scale["totals"] = totals
                let width = try #require(scale["bucket_seconds"] as? Int)
                let empty = try #require((payload["unattributed"] as? Fields)?[key] as? Fields)
                let gap = try #require(empty["totals"] as? Fields)
                scale["buckets"] = (0..<count).reversed().map { offset in
                    var bucket = offset == 0 ? totals : gap
                    bucket["start"] = anchor - offset * width
                    return bucket
                }
                scales[key] = scale
            }
            return scales
        }
        payload["repositories"] = try [("repo_north", 20), ("repo_one", 150), ("repo_temp1", 500)].map { id, tokens in
            var row = original
            row["repository_id"] = id
            row["series"] = try series(tokens)
            return row
        }
        payload["unattributed"] = try series(40)
        payload["sync_error"] = "Hub unavailable"
        var machines = try #require(payload["machines"] as? [Fields])
        machines.append(["machine_id": "away", "status": "never_reported", "daily_synced_at": NSNull(),
                         "hourly_synced_at": NSNull(), "missing_hourly_turns": 0])
        payload["machines"] = machines
        return try JSONDecoder().decode(RepositoryUsageSeries.self, from: JSONSerialization.data(withJSONObject: payload))
    }
}

extension RepositoriesTests {
    @Test func brushAlignsToTheReportedBucketsWithinTheMonth() throws {
        let series = try PortfolioFixture.usage().unattributed
        let day = UsageWindow.hours24.shade(in: series)
        let week = UsageWindow.days7.shade(in: series)
        #expect(abs(day.upperBound - day.lowerBound - 1 / 30.0) < 0.00001)
        #expect(abs(week.upperBound - week.lowerBound - 7 / 30.0) < 0.00001)
        #expect(day.upperBound < week.upperBound && week.upperBound < 1)
        #expect(UsageWindow.days30.shade(in: series) == 0...1)
    }

    @Test func portfolioProjectsAndMonthTurnsReconcileEvenWhenTheBusiestIsSetAside() throws {
        let tree = try PortfolioFixture(largeCatalog: false).tree
        let series = try PortfolioFixture.usage()
        let stage = RepositoryStage(usage: series, portfolio: nil, projection: tree, attended: [], localMachine: "desk")
        let projects = tree.portfolioRows(.init()).filter(\.work.isRepository)
        #expect(Set(stage.seats.map(\.id)) == Set(projects.map(\.id)))
        #expect(stage.seats.map(\.title).prefix(3) == ["local (first)", "studio", "api (north/api)"])
        #expect(stage.seats[1].activity.waiting == 1)
        #expect(stage.seats[1].activity.stopped == 1)
        #expect(stage.seats[1].monthTotal == "No tokens this month")
        #expect(stage.setAside == 4)
        #expect(stage.setAsideTurns == 1)
        let displayed = stage.seats.reduce(UInt64(0)) { $0 + ($1.usage?.series.days30.totals.turns ?? 0) }
        let total = series.repositories.reduce(UInt64(0)) { $0 + $1.series.days30.totals.turns }
        #expect(displayed + stage.setAsideTurns + series.unattributed.days30.totals.turns == total + 1)
        let notes = stage.notes(series) { $0 == "away" ? "Travel" : "mini" }
        #expect(notes.first?.contains("mini has no hourly detail for 1 turn") == true)
        #expect(notes.dropFirst() == ["Travel has never reported usage.", "Hub unavailable",
                                     "1 turn this month belongs to no repository.",
                                     "1 turn this month came from set-aside repositories."])
    }

    @Test func discoveryOnlyOffersUnregisteredHealthyCheckoutsOnThisMac() throws {
        let portfolio = try JSONDecoder().decode(Portfolio.self, from: Data("""
        {"configured":true,"mode":"folder","root":"/src","error":null,"repos":[
          {"path":"/src/api","explicitly_added":true,"error":null},
          {"path":"/src/app","explicitly_added":false,"error":null},
          {"path":"/src/new","explicitly_added":false,"error":null},
          {"path":"/src/broken","explicitly_added":false,"error":"Missing checkout"}]}
        """.utf8))
        let tree = try PortfolioFixture(largeCatalog: false).tree
        let series = try PortfolioFixture.usage()
        func stage(_ machine: String?) -> RepositoryStage {
            RepositoryStage(usage: series, portfolio: portfolio, projection: tree, attended: [], localMachine: machine)
        }
        #expect(stage(nil).untracked.isEmpty)
        let local = stage("desk")
        #expect(local.untracked == ["/src/new"])
        let api = try #require(local.seats.first { $0.id == WorkId("repo_north") })
        #expect(api.checkout == "/src/api" && api.explicitlyAdded)
        #expect(local.seats.first { $0.id == WorkId("repo_test") }?.checkout == nil)
    }

    @MainActor @Test func paletteOpensStudioAndSwappingKeepsOtherSlotsThroughLiveUpdates() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let transport = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let work = WorkStore(transport: transport, directory: directory, snapshot: fixture.snapshot, localMachineId: "desk")
        var opened = false
        work.openRepositoriesWindow = { opened = true }
        work.switcher.open(.search, in: work)
        work.switcher.text = "Open Repositories"
        work.switcher.commit(in: work)
        #expect(opened)
        let store = RepositoriesStore(work: work)
        await store.refresh()
        let initial = store.order
        #expect(initial.first == fixture.list.works[1].id)
        let selection = try #require(initial.last)
        store.swap(selection)
        var expected = initial
        expected.swapAt(0, expected.count - 1)
        let changed = store.stage(try PortfolioFixture.usage())
        #expect(changed.seats.map(\.id) == expected)
        #expect(changed.seats.first { $0.id == WorkId("repo_one") }?.monthTotal == "153 tokens")
        await store.change(.folder(path: nil))
        #expect(await transport.portfolioChanges == [.folder(path: nil)])
        #expect(store.order.first == selection)
        #expect(store.curationError == nil)
    }
}
