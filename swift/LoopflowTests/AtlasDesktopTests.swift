import SwiftUI
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct AtlasDesktopTests {
    @FocusState private var filterFocused: Bool

    @Test func outlinerPagesDoNotOpenWorkAndClosingHandsBackToTheOpenParent() async throws {
        try await withFixture { store, _ in
            let task = try #require(store.projection.entries(.all, open: [], search: "record-run")
                .first { $0.work.title == "Record one Run" })
            let area = try #require(store.projection.ancestors(of: task.id).first)
            let row = AtlasWorkRow(store: store, entry: task)
            let sidebar = AtlasSidebarView(store: store, search: {})
            try row.inspect().find(button: "Page").tap()
            #expect(store.canvas == .page(.work(task.id)))
            #expect(store.preferences.openWork.isEmpty)

            let taskPage = AtlasWorkDetailView(store: store, selection: .work(task.id))
            _ = try taskPage.inspect().find(text: "Land the checked head?")
            _ = try taskPage.inspect().find(text: "Stacked on delivery")
            try taskPage.inspect().find(button: "Delivery").tap()
            #expect(store.canvas == .page(.work(area.id)))
            let areaPage = AtlasWorkDetailView(store: store, selection: .work(area.id))
            _ = try areaPage.inspect().find(text: "Children")
            try areaPage.inspect().find(button: "Open").tap()
            _ = try areaPage.inspect().find(text: "Reporting here")
            _ = try sidebar.inspect().find(text: "Delivery")
            #expect(throws: (any Error).self) { try sidebar.inspect().find(text: "Studio") }

            try row.inspect().find(button: "Open").tap()
            #expect(store.projection.openEntries(store.preferences.openWork).map(\.depth) == [0, 1])
            #expect(store.readyCount == 3)
            try taskPage.inspect().find(button: "Hand back").tap()
            #expect(store.canvas == .page(.work(area.id)))
            #expect(store.preferences.openWork == [area.id])
            #expect(throws: (any Error).self) { try sidebar.inspect().find(text: "Record one Run") }
            try sidebar.inspect().find(button: "All Work").tap()
            #expect(store.canvas == .allWork)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func readyCanvasKeepsWireSentencesAndFoldsQuotaAcrossMachines() async throws {
        try await withFixture { store, fixture in
            let sidebar = AtlasSidebarView(store: store, search: {})
            _ = try sidebar.inspect().find(text: "4")
            try sidebar.inspect().find(button: "Ready").tap()
            #expect(store.canvas == .ready)
            let ready = AtlasOutlinerView(store: store, ready: true, filterFocused: $filterFocused)
            let content = try ready.inspect()
            _ = try content.find(text: "Waiting for review.")
            _ = try content.find(text: "Review is waiting for your answer.")
            let labels = content.findAll(ViewType.Text.self).compactMap { try? $0.string() }
            #expect(labels.filter { $0 == "Codex has no available fallback." }.count == 1)
            #expect(labels.contains { $0.contains("Studio Mac") && $0.contains("Laptop") })
            #expect(!labels.contains { $0.contains("Explore the fixture") || $0.contains("Needs you") })
            #expect(try AtlasFreshnessStrip(store: store).inspect().findAll(ViewType.Text.self)
                .compactMap { try? $0.string() }.contains { $0.hasPrefix("Laptop · as of ") })

            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                let studio = try #require(store.machines.values.first { $0.label == "Studio Mac" }?.id)
                let laptop = try #require(store.machines.values.first { $0.label == "Laptop" }?.id)
                #expect(store.projection.rows(.active).isEmpty)
                try await awaitAtlasChange {
                    if case .live = store.readyLists[studio], case .live = store.readyLists[laptop] { return true }
                    return false
                }
                let active = store.projection.entries(.active, open: []).map(\.work.title)
                #expect(active.contains("Fixture Work 4"))
                await fixture.disconnect(studio)
                try await awaitAtlasChange {
                    if case .unreachable = store.machineStates[studio] { return true }
                    return false
                }
                let freshness = try AtlasFreshnessStrip(store: store).inspect().findAll(ViewType.Text.self)
                    .compactMap { try? $0.string() }
                #expect(freshness.contains { $0.hasPrefix("Studio Mac · unreachable · as of ") })
                #expect(freshness.contains("Laptop · live"))
                #expect(!freshness.contains { $0.contains("stopped") })
                await fixture.disconnect(laptop)
                try await awaitAtlasChange { store.readyCount == 0 }
                _ = try ready.inspect().find(text: "No Ready items in the reports available.")
                #expect(throws: (any Error).self) { try sidebar.inspect().find(text: "0") }
            }
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func onlyLiveUnboundResourcesCanBindAndTheFeedMovesThemUnderWork() async throws {
        try await withFixture { store, _ in
            let report = try #require(store.projection.unboundSessions.first)
            let machine = try #require(report.machine.id)
            let session = AtlasSelection.session(machineId: machine, id: report.value.id)
            let task = try #require(store.projection.ready.keys.first)
            let page = AtlasWorkDetailView(store: store, selection: session)
            let unboundButton = try page.inspect().find(button: "Bind to Work…")
            #expect(unboundButton.isDisabled())
            _ = try page.inspect().find(text: "Explore the fixture")
            #expect(throws: (any Error).self) { try page.inspect().find(text: "Children") }
            await #expect(throws: (any Error).self) { try await store.bind(session, to: task) }
            store.show(.page(session))

            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                try await awaitAtlasChange { store.canBind(session) }
                #expect(try !page.inspect().find(button: "Bind to Work…").isDisabled())
                try await store.bind(session, to: task)
                try await awaitAtlasChange { store.projection.session(session) == nil }
                #expect(store.canvas == .page(.work(task)))
                let taskPage = AtlasWorkDetailView(store: store, selection: .work(task))
                _ = try taskPage.inspect().find(text: "Explore the fixture")

                let workspace = try #require(store.projection.unboundWorkspaces.first { $0.value.landing?.state == .blocked })
                let workspaceMachine = try #require(workspace.machine.id)
                let resource = AtlasSelection.workspace(machineId: workspaceMachine, id: workspace.value.id)
                let workspacePage = AtlasWorkDetailView(store: store, selection: resource)
                _ = try workspacePage.inspect().find(text: workspace.value.path)
                try await awaitAtlasChange { store.canBind(resource) }
                try await store.bind(resource, to: task)
                try await awaitAtlasChange {
                    store.projection.workspace(resource) == nil && store.projection.worklessReady.count == 1
                }
                #expect(store.projection.ready[task]?.contains { $0.machine.id == workspaceMachine } == true)
                _ = try taskPage.inspect().find(text: workspace.value.path)

                let state = try #require(store.projection.states[task]?.first { $0.machine.id == machine })
                let runId = try #require(state.value.primaryRun?.id)
                let run = try await store.run(runId, on: machine)
                #expect(run.steps.map(\.name) == ["verify", "review"])
                let detail = try await store.detail(for: task)
                let planning = try AtlasPlanningFacets(detail: detail).inspect()
                _ = try planning.find(text: "Set by Studio")
                _ = try planning.find(text: "Use the existing checkout.")
                #expect(planning.findAll(ViewType.Text.self).compactMap { try? $0.string() }.contains { $0.hasSuffix(" · —") })
            }
        }
    }

    private func withFixture(
        _ test: (AtlasStore, AtlasFixtureTransport) async throws -> Void
    ) async throws {
        let fixture = try AtlasFixtureTransport(fixturesAt: AtlasFixtureTransport.fixturesDirectory)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        let cache = AtlasSnapshotCache(directory: directory)
        if let work = snapshot.work { try await cache.saveWork(work) }
        for (id, entry) in snapshot.machines {
            if let state = entry.state { try await cache.saveState(state, machine: id) }
            if let ready = entry.ready { try await cache.saveReady(ready, machine: id) }
        }
        let store = AtlasStore(transport: fixture, directory: directory)
        #expect(await fixture.callCount == 0)
        try await test(store, fixture)
    }
}
