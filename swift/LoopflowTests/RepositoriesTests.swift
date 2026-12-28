import AppKit
import Foundation
import Loopflow
import LoopflowDesign
import SwiftUI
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

    @MainActor @Test func sidebarAndCardShareASingleLinePlaceTitle() throws {
        let name = "web3 (north/web3)"
        let row = RepositoryRow(name, facts: [], bars: [])
        let card = RepositoryCard(title: name, status: [], total: "42K tokens", bars: []) {}

        for view in try [row.inspect(), card.inspect()] {
            let titles = view.findAll(PlaceTitle.self)
            try #require(titles.count == 1)
            let title = try titles[0].find(ViewType.Text.self)
            #expect(try title.string() == name)
            #expect(try title.lineLimit() == 1)
        }
    }

    @MainActor @Test func repositoryRowOnlyPlotsHoursWithMeasuredTokens() throws {
        func charts(_ bars: [UsageButterfly.Bar?]) throws -> Int {
            try RepositoryRow("studio", facts: [], bars: bars).inspect().findAll(UsageButterfly.self).count
        }
        #expect(try charts([]) == 0)
        #expect(try charts([nil]) == 0)
        #expect(try charts([nil, .init(above: 0, below: 0)]) == 0)
        #expect(try charts([nil, .init(above: 0, below: 1)]) == 1)
        #expect(try charts([.init(above: 1, below: 0), nil]) == 1)
    }

    @MainActor @Test(.timeLimit(.minutes(1)))
    func sidebarAndRepositoriesShareOneReadButOnlyTheWindowKeepsStaleUsage() async throws {
        let transport = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let work = WorkStore(transport: transport, directory: directory, snapshot: try PortfolioFixture(largeCatalog: false).snapshot)
        let store = RepositoriesStore(work: work)
        let series = try PortfolioFixture.usage()
        let (starts, started) = AsyncStream<Void>.makeStream()
        let (replies, reply) = AsyncStream<Void>.makeStream()
        await transport.handleUsageReads {
            started.yield(())
            for await _ in replies {}
            return series
        }
        #expect(work.usageByRepository.isEmpty)
        let sidebar = Task { await work.observeRepositoryUsage() }
        var iterator = starts.makeAsyncIterator()
        await iterator.next()
        sidebar.cancel()
        Task { @MainActor in reply.finish() }
        await store.refresh()
        await sidebar.value
        #expect(await transport.usageReadCount == 1)
        #expect(work.repositoryUsage.current == series)
        let hours = try #require(work.usageByRepository[WorkId("repo_one")]?.series.hours24)
        #expect(hours.bars.count == 24)
        #expect(hours.bars.compactMap { $0 } == [.init(above: 150, below: 3)])
        #expect(work.usageByRepository[WorkId("missing")] == nil)
        #expect(store.order.first == WorkId("repo_one"))

        await transport.handleUsageReads { throw URLError(.notConnectedToInternet) }
        await store.refresh()
        #expect(work.repositoryUsage.failure != nil)
        #expect(work.repositoryUsage.value == series)
        #expect(work.usageByRepository.isEmpty)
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

    @Test func portfolioRepositoriesAndMonthTurnsReconcileEvenWhenTheBusiestIsSetAside() throws {
        let tree = try PortfolioFixture(largeCatalog: false).tree
        let series = try PortfolioFixture.usage()
        let stage = RepositoryStage(usage: series, repositories: nil, projection: tree, attended: [], localMachine: "desk")
        let repositories = tree.portfolioRows(.init()).filter(\.work.isRepository)
        #expect(Set(stage.seats.map(\.id)) == Set(repositories.map(\.id)))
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
        let repositories = try JSONDecoder().decode(Repositories.self, from: Data("""
        {"configured":true,"mode":"folder","root":"/src","error":null,"repos":[
          {"path":"/src/api","explicitly_added":true,"error":null},
          {"path":"/src/app","explicitly_added":false,"error":null},
          {"path":"/src/new","explicitly_added":false,"error":null},
          {"path":"/src/offline","explicitly_added":true,"error":"Missing checkout"},
          {"path":"/src/broken","explicitly_added":false,"error":"Missing checkout"}]}
        """.utf8))
        let tree = try PortfolioFixture(largeCatalog: false).tree
        let series = try PortfolioFixture.usage()
        func stage(_ machine: String?) -> RepositoryStage {
            RepositoryStage(usage: series, repositories: repositories, projection: tree, attended: [], localMachine: machine)
        }
        #expect(stage(nil).untracked.isEmpty)
        let local = stage("desk")
        #expect(local.untracked == ["/src/new"])
        #expect(local.checkoutErrors.map(\.path) == ["/src/broken"])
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
        let window = work.window()
        window.switcher.open(.search, in: window)
        window.switcher.text = "Open Repositories"
        window.switcher.commit(in: window)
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
        #expect(await transport.repositoryChanges.map(\.change) == [.folder(path: nil)])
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
        let repositories = try JSONDecoder().decode(Repositories.self, from: Data("""
        {"configured":true,"mode":"manual","root":"/src","error":null,"repos":[
          {"path":"/src/api","explicitly_added":true,"error":null}]}
        """.utf8))
        let stage = RepositoryStage(usage: try PortfolioFixture.usage(), repositories: repositories,
                                    projection: work.projection, attended: [], localMachine: "desk")
        let api = try #require(stage.seats.first { $0.id == WorkId("repo_101") })
        #expect(api.explicitlyAdded && api.checkout == "/src/api")
        let excluded = try #require(stage.seats.first { $0.title == "studio" })
        #expect(excluded.registrations.first?.value.sentence == "Excluded.")
        let remote = try #require(stage.seats.first { $0.id == WorkId("repo_test") })
        #expect(remote.registrations.map(\.machine) == ["desk", "away"])
        #expect(remote.registrations.map(\.value.standing) == [.temporary, .current])
        #expect(remote.checkout == nil)
        let unlisted = try #require(stage.seats.first { $0.id == WorkId("repo_one") })
        #expect(!unlisted.explicitlyAdded)
        let checkout = try #require(api.registrations.first)
        #expect(!work.projection.setAsideIDs(attended: [api.id], removing: checkout).contains(api.id))
        #expect(store.removalSentence(for: checkout) ==
                "This card will be set aside. Files and Work history stay.")
        #expect(store.removalSentence(for: try #require(excluded.registrations.first)) ==
                "This card stays in Repositories. Files and Work history stay.")
        await store.useManualList(stage)
        #expect(await transport.repositoryChanges.map(\.change) == [.add(paths: ["/first/local", "/second/local", "/src/api"]), .manual])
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
        let all = work.window()
        let window = work.window(for: WorkWindowID())
        window.setScope(repository)
        let rows = RepositoryWaiting(store: store, repository: repository)
        try rows.inspect().find(button: "Reply").tap()
        let dock = try rows.inspect().find(WorkCheckpointDock.self)
        let stop = try dock.actualView().stop
        #expect(store.expandedReply == stop.id)
        var opened = false
        work.openRepositoriesWindow = { opened = true }
        let refusal = missingCheckout(on: machine)
        #expect(work.refusals.take(refusal, for: stop.work))
        let inline = try rows.inspect().find(MissingCheckoutCallout.self)
        _ = try inline.find(text: refusal.message)
        #expect((try? inline.find(button: "Open Repositories")) == nil)
        let inWork = WorkCheckpointDock(store: work, notices: window.notices, stop: stop, focusRequest: nil, steer: {})
        try inWork.inspect().find(button: "Open Repositories").tap()
        #expect(opened)
        try inline.find(button: "Dismiss").tap()
        #expect(try rows.inspect().findAll(MissingCheckoutCallout.self).isEmpty)
        let choice = try #require(dock.findAll(KeycapButton.self).first { (try? $0.find(text: "Keep open")) != nil })
        try choice.button().tap()
        try await awaitWorkChange {
            if case .submitted = work.checkpointReply(for: stop)?.state { return true }
            return false
        }
        #expect(await transport.checkpointWrites == [stop.answerRequest("hold")])
        try dock.actualView().steer()
        #expect(all.canvas == .portfolio && window.canvas.selection == .work(stop.work))
        #expect(window.checkpointTarget(for: stop.work)?.id == stop.id)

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

    @MainActor @Test func resumeKeepsCheckoutRefusalWithTheTaskUntilRetry() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false, stoppedRun: .failed)
        let transport = try WorkFixtureTransport()
        let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let work = WorkStore(transport: transport, directory: directory, snapshot: fixture.snapshot, localMachineId: "other")
        let store = RepositoriesStore(work: work)
        let id = WorkId("failed")
        let report = try #require(work.projection.stoppedExecution(for: id))
        let error = missingCheckout(on: report.machine)
        await transport.failNextContinue(error)
        await store.resume(report)
        #expect(store.notices.current == nil && store.continuing.isEmpty)
        let rows = RepositoryWaiting(store: store, repository: fixture.list.works[1].id)
        _ = try rows.inspect().find(text: error.message)
        #expect((try? rows.inspect().find(button: "Reconnect")) == nil)
        #expect(await transport.continuedRuns.count == 1)
        await store.resume(report)
        #expect(try rows.inspect().findAll(MissingCheckoutCallout.self).isEmpty)
    }

    @MainActor @Test(arguments: ["desk", "away"])
    func inlineReconnectPinsTheRefusingMachineAndLeavesRetryToAnotherClick(_ machine: String) async throws {
        let snapshot = try PortfolioFixture.checkouts(local: .checkoutMissing, peer: .checkoutMissing,
                                                      foundAt: ["/copy", "/moved"])
        let repo = try #require(snapshot.machines["away"]?.state?.repositories.first?.repositoryId)
        let transport = try WorkFixtureTransport()
        let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: "desk")
        let notices = NoticeCenter()
        let id = WorkId("refused")
        #expect(store.refusals.take(missingCheckout(on: machine, repository: repo), for: id))
        let callout = try #require(store.checkoutCallout(for: id, notices: notices))
        let view = try callout.inspect()
        let title = machine == "desk" ? "Checkout missing on this Mac" : "Checkout missing on Away"
        _ = try view.find(text: title)
        let buttons = view.findAll(ViewType.Button.self).filter { (try? $0.labelView().text().string()) == "Reconnect" }
        try #require(buttons.count == 2)
        try buttons[1].tap()
        try await eventually { notices.current != nil }
        #expect(notices.current?.text == "Reconnected \(store.projection.title(for: .work(repo)))")
        #expect(store.checkoutCallout(for: id, notices: notices) == nil)
        let writes = await transport.repositoryChanges
        #expect(writes.map(\.machine) == [machine])
        #expect(writes.map(\.change) == [.relocate(repository: repo, path: "/moved")])
        #expect(await transport.continuedRuns.isEmpty)
    }

    @MainActor @Test func repositoryOverridesClearToTheInheritedValueAndJumpToTheCheckout() async throws {
        let transport = try WorkFixtureTransport()
        let snapshot = await transport.snapshot()
        let machine = await transport.localMachine()
        let tree = WorkTreeProjection(works: try #require(snapshot.work).works, machines: snapshot.machines)
        let stage = RepositoryStage(usage: try PortfolioFixture.usage(), repositories: nil, projection: tree,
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

    @MainActor @Test func setupSeparatesTrackerAndCheckoutRows() async throws {
        let transport = try WorkFixtureTransport()
        let folder = try JSONDecoder().decode(Repositories.self, from: Data("""
        {"configured":true,"mode":"folder","root":"/src","error":null,"repos":[]}
        """.utf8))
        await transport.reportUsage(try PortfolioFixture.usage(), repositories: folder)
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

extension PortfolioFixture {
    struct Checkout: Sendable {
        let standing: RegistrationStanding
        let launchable: Bool
        let sentence: @Sendable (String) -> String

        static let current = Self(standing: .current, launchable: true) { "Checkout at \($0)." }
        static let unreadable = Self(standing: .current, launchable: false) { "Checkout unreadable at \($0)." }
        static let temporary = Self(standing: .temporary, launchable: true) { "Temporary checkout at \($0)." }
        static let checkoutMissing = Self(standing: .checkoutMissing, launchable: false) { "Checkout missing at \($0)." }
        static let unlisted = Self(standing: .notSelected, launchable: true) { "Not in the manual list (\($0))." }
        static let removed = Self(standing: .notSelected, launchable: false) { "Removed from Repositories (\($0))." }
    }

    // No execution holds these cards. Only the reported checkouts decide visibility.
    static func checkouts(local: Checkout, peer: Checkout?,
                          desk: String = "desk", foundAt: [String] = []) throws -> DesktopSnapshotCache.Snapshot {
        typealias Fields = [String: Any]
        let sample = try PortfolioFixture(largeCatalog: false)
        let studio = sample.list.works[1].id.rawValue
        let archives = ["repo_101", "repo_102", "repo_one", "repo_two", "repo_offline"]
        let ids = Set(archives + [studio, "repo_test", "repo_temp1"])
        let works = sample.list.works.filter { $0.parentId == nil || ids.contains($0.id.rawValue) }
        let list = WorkList(works: works, revisions: sample.list.revisions)
        func record(_ id: String, _ path: String, _ checkout: Checkout) -> Fields {
            let paths = id == studio && checkout.standing == .checkoutMissing ? foundAt : []
            var sentence = checkout.sentence(path)
            if !paths.isEmpty { sentence += " Found at \(paths.joined(separator: " and "))." }
            return ["repository_id": id, "path": path, "found_at": paths, "standing": checkout.standing.rawValue,
                    "launchable": checkout.launchable, "sentence": sentence]
        }
        func machine(_ name: String, _ records: [Fields]) throws -> MachineReport {
            var fields = try loadFixture("contract_machine_state.json")
            fields["repositories"] = records
            fields["works"] = []
            let body = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: fields))
            var report = MachineReport(label: name, state: body)
            report.stateReach = .live
            return report
        }
        var records = archives.map { record($0, "/src/\($0.dropFirst(5))", .checkoutMissing) }
        records.append(record(studio, "/src/app", local))
        records.append(record("repo_test", "/tmp/test", .temporary))
        records.append(record("repo_temp1", "/src/removed", .removed))
        var machines = [desk: try machine("Desk", records)]
        if let peer { machines["away"] = try machine("Away", [record(studio, "/work/app", peer)]) }
        var hidden = archives.map { WorkId($0) } + [WorkId("repo_test"), WorkId("repo_temp1")]
        if local.standing != .current, peer?.standing != .current { hidden.append(WorkId(studio)) }
        return .init(work: list, machines: machines, setAside: .known(repositories: hidden))
    }
}

extension RepositoriesTests {
    @MainActor @Test func sharedCardKeepsBothCheckoutsAndMissingNoticesFollowTheirMachines() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let usage = try PortfolioFixture.usage()
        func repositories(_ local: PortfolioFixture.Checkout, _ peer: PortfolioFixture.Checkout) throws -> RepositoriesStore {
            let snapshot = try PortfolioFixture.checkouts(local: local, peer: peer)
            let work = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: "desk")
            return RepositoriesStore(work: work)
        }
        let store = try repositories(.current, .current)
        let stage = store.stage(usage)
        let seat = try #require(stage.seats.first)
        #expect(seat.registrations.map(\.machine) == ["desk", "away"])
        #expect(seat.checkout == "/src/app")
        let local = try #require(seat.registrations.first)
        #expect(store.removalSentence(for: local) == "This card stays in Repositories. Files and Work history stay.")
        #expect(stage.setAside == 7)
        #expect(stage.missingSetAside.map(\.value.count) == [5])
        let last = try repositories(.current, .checkoutMissing)
        let lastSeat = try #require(last.stage(usage).seats.first)
        let lastCheckout = try #require(lastSeat.registrations.first)
        #expect(last.removalSentence(for: lastCheckout) == "This card will be set aside. Files and Work history stay.")
        let missing = try repositories(.checkoutMissing, .checkoutMissing)
        let hidden = missing.stage(usage)
        #expect(hidden.seats.isEmpty)
        #expect(hidden.missingSetAside.map(\.machine) == ["desk", "away"])
        #expect(hidden.missingSetAside.map(\.value.count) == [6, 1])
        let away = try #require(hidden.missingSetAside.last)
        let notice = MissingCheckouts(store: missing, group: away)
        #expect((try? notice.inspect().find(text: "1 checkout is missing on Away.")) != nil)
        #expect((try? notice.inspect().find(button: "Fix or remove")) != nil)
        let record = try #require(away.value.first)
        #expect(missing.removalSentence(for: away.withValue(record)) ==
                "This repository stays set aside. Files and Work history stay.")
    }

    @MainActor private func mountCheckout(_ store: RepositoriesStore, _ report: CheckoutReport,
                                          manuallyListed: Bool = false) -> (NSWindow, NSView) {
        NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
        let row = RepositoryCheckout(store: store, title: report.label, report: report, manuallyListed: manuallyListed)
        let host = NSHostingView(rootView: row)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 480, height: 280),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = host
        return (window, host)
    }

    @MainActor @Test func finderRequiresALiveLaunchableLocalCheckout() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let usage = try PortfolioFixture.usage()
        func check(_ checkout: PortfolioFixture.Checkout, cached: Bool = false,
                   manuallyListed: Bool = false, finder: Bool) async throws {
            var snapshot = try PortfolioFixture.checkouts(local: checkout, peer: .current)
            if cached { snapshot.machines["desk"]?.stateReach = .cached(at: nil) }
            let work = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: "desk")
            let store = RepositoriesStore(work: work)
            let seat = try #require(store.stage(usage).seats.first)
            let report = try #require(seat.registrations.first)
            let (window, host) = mountCheckout(store, report, manuallyListed: manuallyListed)
            defer { window.contentView = nil }
            try await host.waitForAX(report.value.sentence)
            if cached {
                let at = try #require(report.cachedAt)
                try await host.waitForAX(MachineReport.asOf(at))
            }
            #expect((host.axElement("Show in Finder") != nil) == finder)
            #expect((host.axElement("Remove from this Mac") != nil) == manuallyListed)
        }
        try await check(.unreadable, manuallyListed: true, finder: false)
        try await check(.unlisted, finder: true)
        try await check(.removed, finder: false)
        try await check(.temporary, finder: true)
        try await check(.temporary, cached: true, finder: false)
    }

    @MainActor @Test func peerRecoveryKeepsLocalMembershipAndRefusalsStayWithTheRow() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let snapshot = try PortfolioFixture.checkouts(local: .current, peer: .checkoutMissing)
        let work = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: "desk")
        let store = RepositoriesStore(work: work)
        await store.refresh()
        let local = try #require(store.repositories.current)
        let peer = try JSONDecoder().decode(Repositories.self, from: Data("""
        {"configured":false,"mode":"folder","root":"/work","repos":[],"error":null}
        """.utf8))
        await transport.onRepositoryWrite { peer }
        let stage = store.stage(try PortfolioFixture.usage())
        let seat = try #require(stage.seats.first)
        let away = try #require(seat.registrations.last)
        let relocate = RepositoryChange.relocate(repository: seat.id, path: "/work/moved")
        try await store.change(relocate, on: away)
        #expect(store.repositories.current == local)
        await transport.onRepositoryWrite { throw RegistryQueryError("Checkout still exists") }
        let (window, host) = mountCheckout(store, away)
        defer { window.contentView = nil }
        try await host.pressAX("Remove")
        try await host.waitForAX("This card stays in Repositories. Files and Work history stay.")
        #expect(await transport.repositoryChanges.count == 1)
        try await host.pressAX("Remove")
        try await host.waitForAX("Checkout still exists")
        #expect(store.curationError == nil)
        let writes = await transport.repositoryChanges
        #expect(writes.map(\.machine) == ["away", "away"])
        #expect(writes.map(\.change) == [relocate, .remove(path: "/work/app")])
    }

    @MainActor @Test(arguments: [
        ("desk", ["/src/moved"], "/src/moved"),
        ("away", ["/work/moved"], "/work/moved"),
        ("away", ["/work/copy", "/work/moved"], "/work/copy"),
        ("away", ["/work/copy", "/work/moved"], "/work/moved"),
    ])
    func reconnectUsesTheChosenPathOnTheReportingMachine(machine: String, paths: [String], chosen: String) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let local = machine == "desk"
        let snapshot = try PortfolioFixture.checkouts(local: local ? .checkoutMissing : .current,
                                                     peer: local ? .current : .checkoutMissing, foundAt: paths)
        let work = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: "desk")
        let store = RepositoriesStore(work: work)
        let seat = try #require(store.stage(try PortfolioFixture.usage()).seats.first)
        let report = try #require(seat.registrations.first { $0.machine == machine })
        await transport.onRepositoryWrite { throw RegistryQueryError("Checkout still exists") }
        let (window, host) = mountCheckout(store, report)
        defer { window.contentView = nil }
        try await host.pressAX(paths.count == 1 ? "Reconnect" : "Reconnect \(chosen)")
        try await host.waitForAX("Checkout still exists")
        #expect(store.curationError == nil)
        let writes = await transport.repositoryChanges
        #expect(writes.map(\.machine) == [local ? nil : machine])
        #expect(writes.map(\.change) == [.relocate(repository: seat.id, path: chosen)])
    }

    @Test func discoveryLeavesLocalMovesOnTheirRecoveryRowAndIgnoresPeerMatches() throws {
        let snapshot = try PortfolioFixture.checkouts(local: .checkoutMissing, peer: .current,
                                                     foundAt: ["/src/copy", "/src/moved"])
        let projection = WorkTreeProjection(works: try #require(snapshot.work).works, machines: snapshot.machines)
        let repositories = try JSONDecoder().decode(Repositories.self, from: Data("""
        {"configured":true,"mode":"folder","root":"/src","error":null,"repos":[
          {"path":"/src/copy","explicitly_added":false,"error":null},
          {"path":"/src/moved","explicitly_added":false,"error":null},
          {"path":"/src/new","explicitly_added":false,"error":null}]}
        """.utf8))
        let usage = try PortfolioFixture.usage()
        func untracked(on machine: String) -> [String] {
            RepositoryStage(usage: usage, repositories: repositories, projection: projection,
                            attended: [], localMachine: machine).untracked
        }
        #expect(untracked(on: "desk") == ["/src/new"])
        #expect(untracked(on: "away") == ["/src/copy", "/src/moved", "/src/new"])
    }

    @MainActor @Test func cachedMissingCheckoutShowsItsSentenceAndRejectsAStaleAction() async throws {
        var snapshot = try PortfolioFixture.checkouts(local: .current, peer: .checkoutMissing, foundAt: ["/work/moved"])
        let repository = try #require(snapshot.machines["away"]?.state?.repositories.first?.repositoryId)
        let live = WorkTreeProjection(works: try #require(snapshot.work).works, machines: snapshot.machines)
        snapshot.machines["away"]?.stateReach = .unreachable(lastSeenAt: nil, reason: "Offline")
        snapshot.setAside = .unknown(sentence: "No reading from Away (unreachable: Offline)")
        let transport = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let work = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: "desk")
        let store = RepositoriesStore(work: work)
        let stage = store.stage(try PortfolioFixture.usage())
        let seat = try #require(stage.seats.first { $0.id == repository })
        let setup = RepositorySetup(store: store, seat: seat, stage: stage, refresh: 0, navigation: .constant(.init()))
        let view = try setup.inspect()
        #expect((try? view.find(text: "Checkout missing at /work/app. Found at /work/moved.")) != nil)
        #expect(try view.find(button: "Reconnect").isDisabled())
        #expect(try view.find(button: "Locate…").isDisabled())
        #expect(try view.find(button: "Remove").isDisabled())
        let stale = try #require(live.registrations[repository]?.first { $0.machine == "away" })
        try await store.change(.remove(path: stale.value.path), on: stale)
        #expect(await transport.repositoryChanges.isEmpty)
    }
}
