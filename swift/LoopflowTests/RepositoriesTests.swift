import Foundation
import Loopflow
import LoopflowDesign
import Testing
import ViewInspector
@testable import LoopflowMac

struct RepositoriesTests {
    @Test func cacheReadsRiseAndNewInputAndOutputShareTheLowerWing() throws {
        let fields: [String: Any] = [
            "turns": 7106, "metered_turns": 7105, "priced_turns": 0, "cost_usd": NSNull(),
            "cached_input_tokens": 15_300_000_000, "uncached_input_tokens": 700_000_000, "output_tokens": 500_000_000,
        ]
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
        #expect(hour.bars == [nil])
        #expect(hour.totals.totalTokens == nil)
        #expect(TokenCount.usedSentence(hour.totals) == "1 turn unmetered")
        #expect(TokenCount.usedSentence(usage.unattributed.days30.totals) == "No tokens used")
    }

    @MainActor @Test func magnificationFitsTheLargestLowerWingAcrossAllBuckets() {
        for (below, expected) in [(5.0, 10.0), (10, 5), (25, 2), (50, 1), (100, 0.5)] {
            let bars: [UsageButterfly.Bar?] = [
                .init(above: 99, below: 1), nil, .init(above: 0, below: below),
            ]
            #expect(UsageButterfly(bars: bars, label: "Usage").magnification == expected)
        }
        #expect(UsageButterfly(bars: [], label: "Usage").magnification == 1)
    }
}

extension PortfolioFixture {
    static func usage() throws -> RepositoryUsageSeries {
        typealias Fields = [String: Any]
        var payload = try loadFixture("contract_repository_usage.json")
        let anchor = try #require(payload["as_of"] as? Int)
        let gaps = try #require(payload["unattributed"] as? Fields)
        let hour = try #require(gaps["hours_24"] as? Fields)
        let empty = try #require(hour["totals"] as? Fields)

        func series(_ tokens: Int) -> Fields {
            var totals = empty
            totals["turns"] = 1
            totals["metered_turns"] = 1
            totals["cached_input_tokens"] = tokens
            totals["uncached_input_tokens"] = 2
            totals["output_tokens"] = 1

            func scale(_ count: Int, seconds: Int) -> Fields {
                let buckets = (0..<count).reversed().map { offset in
                    var bucket = offset == 0 ? totals : empty
                    bucket["start"] = anchor - offset * seconds
                    return bucket
                }
                return ["bucket_seconds": seconds, "buckets": buckets, "totals": totals]
            }
            return ["hours_24": scale(24, seconds: 3600), "days_7": scale(28, seconds: 21600),
                    "days_30": scale(30, seconds: 86400)]
        }
        payload["repositories"] = [("repo_101", 20), ("repo_one", 150), ("repo_temp1", 500)].map { id, tokens in
            ["repository_id": id, "last_activity_at": anchor, "series": series(tokens)] as Fields
        }
        payload["unattributed"] = series(40)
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
        let api = try #require(local.seats.first { $0.id == WorkId("repo_101") })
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
        #expect(await transport.portfolioChanges.map(\.change) == [.folder(path: nil)])
        #expect(store.order.first == selection)
        #expect(store.curationError == nil)
    }
}

extension RepositoriesTests {
    @MainActor @Test func manualListPreservesEveryDisplayedLocalCheckoutBeforeRemoval() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let transport = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let work = WorkStore(transport: transport, directory: directory, snapshot: fixture.snapshot, localMachineId: "desk")
        let store = RepositoriesStore(work: work)
        let portfolio = try JSONDecoder().decode(Portfolio.self, from: Data("""
        {"configured":true,"mode":"manual","root":"/src","error":null,"repos":[
          {"path":"/src/api","explicitly_added":true,"error":null}]}
        """.utf8))
        let stage = RepositoryStage(usage: try PortfolioFixture.usage(), portfolio: portfolio,
                                    projection: work.projection, attended: [], localMachine: "desk")
        let api = try #require(stage.seats.first { $0.id == WorkId("repo_101") })
        #expect(api.membership(in: .folder) == .folder)
        #expect(api.membership(in: .manual) == .removable("/src/api"))
        let excluded = try #require(stage.seats.first { $0.title == "studio" })
        #expect(excluded.membership(in: .manual) == .retained("Excluded."))
        let remote = try #require(stage.seats.first { $0.id == WorkId("repo_test") })
        #expect(remote.membership(in: .manual) == .noCheckout)
        let unlisted = try #require(stage.seats.first { $0.id == WorkId("repo_one") })
        #expect(unlisted.membership(in: .manual) == .retained("Checkout at /first/local."))
        await store.useManualList(stage)
        #expect(await transport.portfolioChanges.map(\.change) == [.add(paths: ["/first/local", "/second/local", "/src/api"]), .manual])
    }

    @MainActor @Test(.timeLimit(.minutes(1)))
    func inlineReplyUsesTheWaitingGenerationAndOpensTheSameWork() async throws {
        let transport = try WorkFixtureTransport()
        var snapshot = await transport.snapshot()
        let machine = await transport.localMachine()
        snapshot.machines[machine]?.stateReach = .live
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let work = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: machine)
        let store = RepositoriesStore(work: work)
        let repository = try #require(snapshot.work?.works.first(where: \.isRepository)?.id)
        var opened = false
        let rows = RepositoryWaiting(store: store, repository: repository) { opened = true }
        try rows.inspect().find(button: "Reply").tap()
        let dock = try rows.inspect().find(WorkCheckpointDock.self)
        let stop = try dock.actualView().stop
        #expect(store.expandedReply == stop.id)
        let choice = try #require(dock.findAll(KeycapButton.self).first { (try? $0.find(text: "Keep open")) != nil })
        try choice.button().tap()
        try await awaitWorkChange {
            if case .submitted = work.checkpointReply(for: stop)?.state { return true }
            return false
        }
        #expect(await transport.checkpointWrites == [stop.answerRequest("hold")])
        try dock.actualView().steer()
        #expect(opened && work.canvas.selection == .work(stop.work))
        #expect(work.checkpointTarget(for: stop.work)?.id == stop.id)

        snapshot.machines[machine]?.stateReach = .unreachable(lastSeenAt: nil, reason: "Offline")
        let offline = WorkTreeProjection(works: try #require(snapshot.work).works, machines: snapshot.machines)
        #expect(offline.attention(in: repository, expanded: nil).waiting.isEmpty)
        #expect(offline.attention(in: repository, expanded: stop.id).waiting.map(\.id) == [.stop(stop.id)])
    }

    @MainActor @Test(arguments: [RunState.failed, .interrupted])
    func resumeTargetsTheStoppedRunOnItsReportingMachine(_ state: RunState) async throws {
        let fixture = try PortfolioFixture(largeCatalog: false, stoppedRun: state)
        let transport = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        var snapshot = fixture.snapshot
        if state == .interrupted {
            // A live working peer outranks an interrupted Run in Portfolio.
            #expect(fixture.tree.stoppedExecution(for: WorkId("failed")) == nil)
            snapshot.machines.removeValue(forKey: "travel")
        }
        let work = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: "other")
        let store = RepositoriesStore(work: work)
        let repository = fixture.list.works[1].id
        let rows = work.projection.attention(in: repository, expanded: nil)
        #expect(rows.stopped.map(\.machine) == ["desk"])
        let report = try #require(rows.stopped.first)
        #expect(report.value.resumeTitle == (state == .failed ? "Run again" : "Continue"))
        await store.resume(report)
        let calls = await transport.continuedRuns
        #expect(calls.count == 1)
        #expect(calls.first?.0 == WorkId("failed"))
        #expect(calls.first?.1 == "desk")
        let incident = try PortfolioFixture(largeCatalog: false).tree.stoppedExecution(for: WorkId("failed"))
        #expect(incident?.value.resumeTitle == nil)
        await store.resume(try #require(incident))
        #expect(await transport.continuedRuns.count == 1)
    }

    @MainActor @Test func repositoryOverridesClearToTheInheritedValueAndJumpToTheCheckout() async throws {
        let transport = try WorkFixtureTransport()
        let snapshot = await transport.snapshot()
        let machine = await transport.localMachine()
        let tree = WorkTreeProjection(works: try #require(snapshot.work).works, machines: snapshot.machines)
        let stage = RepositoryStage(usage: try PortfolioFixture.usage(), portfolio: nil, projection: tree,
                                    attended: [], localMachine: machine)
        let seat = try #require(stage.seats.first)
        let settings = RepositorySettings(seat, transport: transport)
        await settings.load()
        #expect(settings.tracker.current?.provider == "linear")
        let remote = try await RepositorySettings.Tracker.read(transport, repository: seat.id, checkout: nil)
        #expect(remote.provider == "asana" && remote.hub == nil)
        let initial = try #require(settings.agent.current)
        await settings.save("claude", for: initial)
        let changed = try #require(settings.agent.current)
        #expect(changed.stringValue == "claude")
        #expect(changed.winningLayer?.source == .workSetting(workId: seat.id))
        #expect(changed.repositoryProvenance == nil)
        await settings.save(nil, for: changed)
        #expect(settings.agent.current?.value == initial.value)
        await settings.save(machine, for: try #require(settings.machine.current))
        #expect(try await transport.setting("machine.tasks", in: seat.id).stringValue == machine)
        let inherited = try await transport.setSetting(nil, for: "agents.implement", in: seat.id)
        #expect(inherited.repositoryProvenance == "Set in the repository’s config file")
        var navigation = SettingsNavigation(search: "previous")
        navigation.open(.project, row: "repo.tracker", checkout: seat.checkout)
        #expect(navigation.pane == .project && navigation.search.isEmpty)
        #expect(navigation.checkout == "/src/app" && navigation.highlightedKey == "repo.tracker")
    }

    @MainActor @Test func setupSeparatesTrackerAndThisMacRows() async throws {
        let transport = try WorkFixtureTransport()
        let folder = try JSONDecoder().decode(Portfolio.self, from: Data("""
        {"configured":true,"mode":"folder","root":"/src","error":null,"repos":[]}
        """.utf8))
        await transport.reportUsage(try PortfolioFixture.usage(), portfolio: folder)
        let snapshot = await transport.snapshot()
        let machine = await transport.localMachine()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let work = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: machine)
        let store = RepositoriesStore(work: work)
        await store.refresh()
        let stage = store.stage(try PortfolioFixture.usage())
        let seat = try #require(stage.seats.first)
        let settings = RepositorySettings(seat, transport: transport)
        await settings.load()
        store.settings = settings
        let setup = RepositorySetup(store: store, seat: seat, stage: stage, refresh: 0, navigation: .constant(.init()))
        let view = try setup.inspect()
        #expect((try? view.find(text: "Tracker")) != nil)
        #expect((try? view.find(text: "Linear")) != nil)
        #expect((try? view.find(button: "Open in Settings")) != nil)
        #expect((try? view.find(text: "This Mac")) != nil)
        #expect((try? view.find(button: "Use a manual list")) != nil)
    }
}
