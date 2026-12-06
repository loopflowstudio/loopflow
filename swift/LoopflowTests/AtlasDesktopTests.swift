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
                    store.projection.workspace(resource)?.value.workId == task && store.projection.worklessReady.count == 1
                }
                #expect(!store.projection.unboundWorkspaces.contains { $0.value.id == workspace.value.id })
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

    @Test(.timeLimit(.minutes(1)))
    func checkpointDraftKeepsItsGenerationAndNamesTheWinningAnswer() async throws {
        try await withLiveFixture { store, _ in
            let work = try #require(store.projection.ready.keys.first)
            let report = try #require(store.projection.checkpoint(for: work))
            let machine = try #require(report.machine.id)
            let line = AtlasInputLineView(store: store, selection: .work(work))
            _ = try line.inspect().find(text: "Checkpoint · Land the checked head?")
            _ = try line.inspect().find(button: "Steer instead")

            let winner = AtlasComposer()
            let losingDraft = AtlasComposer()
            let target = AtlasInputTarget.checkpoint(machine: machine, stop: report.value)
            winner.edit("hold", to: target)
            losingDraft.edit("land", to: target)
            await winner.submit(to: store)
            let accepted = try #require(winner.receipt)
            _ = try AtlasInputReceiptView(receipt: accepted, canRetract: true, retract: {})
                .inspect().find(text: "Accepted · hold")
            try await awaitAtlasChange { store.projection.checkpoint(for: work) == nil && store.readyCount == 3 }
            _ = try line.inspect().find(button: "Steer")

            await losingDraft.submit(to: store)
            let lost = try #require(losingDraft.receipt)
            _ = try AtlasInputReceiptView(receipt: lost, canRetract: true, retract: {})
                .inspect().find(text: "Already answered · hold from \(machine)")
            #expect(losingDraft.steer == nil)
            #expect(losingDraft.draft.isEmpty)
            let invalidGeneration = CheckpointReplyRequest(runStepId: report.value.runStepId,
                generation: report.value.generation + 1, value: "land")
            await #expect(throws: (any Error).self) { try await store.reply(invalidGeneration, on: machine) }
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func subtreeSteerPreviewsBothMachinesAndRetractsBeforeClaim() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.ready.keys.first)
            let area = try #require(store.projection.ancestors(of: work).first)
            let line = AtlasInputLineView(store: store, selection: .work(area.id))
            _ = try line.inspect().find(text: "Steer · Delivery and its subtree")
            _ = try line.inspect().find(text: "Laptop (1) · Studio Mac (2)")
            let composer = AtlasComposer()
            composer.edit("Summarize the checked head.", to: .steer(.work(workId: area.id), title: area.title, machine: nil))
            await composer.submit(to: store)
            let sent = try #require(composer.steer)
            #expect(sent.deliveries.count == 3)
            #expect(sent.deliveries.allSatisfy { $0.sentence == "Saved for its next turn." })
            let receipt = try #require(composer.receipt)
            let controls = AtlasInputReceiptView(receipt: receipt, canRetract: true, retract: {})
            #expect(try !controls.inspect().find(button: "Take it back").isDisabled())
            await composer.retract(through: store)
            let retracted = try #require(composer.steer)
            #expect(retracted.retractedAt != nil)
            #expect(retracted.deliveries.allSatisfy { $0.sentence == "Taken back before its next turn." })
            let now = AtlasInputReceiptView(receipt: try #require(composer.receipt), canRetract: true, retract: {})
            #expect(throws: (any Error).self) { try now.inspect().find(button: "Take it back") }

            let studio = try #require(store.machines.values.first { $0.label == "Studio Mac" }?.id)
            await fixture.disconnect(studio)
            try await awaitAtlasChange { !store.isLive(studio) }
            _ = try line.inspect().find(text: "Laptop (1)")
            #expect(try line.inspect().findAll(ViewType.Text.self).map { try $0.string() }
                .contains { $0.hasPrefix("Cannot confirm Studio Mac (unreachable") })
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func terminalReadsHolderViewersAndUsesSeparateAttachment() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.ready.keys.first)
            let live = store.projection.liveSessions(for: .work(work))
            #expect(live.count == 2)
            let address = try #require(live.first { store.machineName($0.machine) == "Laptop" })
            var stream = await store.observeSession(address).makeAsyncIterator()
            let first = try #require(try await stream.next())
            let workspace = try #require(first.workspaceId)
            let workspaceSelection = AtlasSelection.workspace(machineId: address.machine, id: workspace)
            #expect(store.projection.liveSessions(for: workspaceSelection) == [address])
            let strip = AtlasTerminalStrip(session: first, machine: "Laptop", open: { _ in })
            _ = try strip.inspect().find(text: "Sized by desktop-view-8 · 1 view")
            _ = try strip.inspect().find(text: "Available")
            let attachment = try #require(try await store.attachment(for: address))
            #expect(attachment.argv.first == "/bin/sh")

            try await store.openViewer(.ghostty, for: address)
            try await store.openViewer(.rex, for: address)
            let launches = await fixture.viewerLaunches
            #expect(launches.map(\.viewer) == [.ghostty, .rex])
            #expect(launches.allSatisfy { $0.argv == ["lf", "session", "attach", address.id] && $0.machine == address.machine })
            let updated = try #require(try await stream.next())
            _ = try AtlasTerminalStrip(session: updated, machine: "Laptop", open: { _ in })
                .inspect().find(text: "Sized by desktop-view-8 · 3 views")
            await fixture.disconnect(address.machine)
            try await awaitAtlasChange { !store.isLive(address.machine) }
            #expect(store.projection.liveSessions(for: .work(work)).count == 1)
            #expect(store.projection.liveSessions(for: workspaceSelection).isEmpty)
            await #expect(throws: (any Error).self) { try await store.openViewer(.herdr, for: address) }
        }
    }

    @Test func reconcilingLivePanesKeepsTheSurvivingPaneAndItsFocus() {
        let first = PaneState(id: "laptop/session-a", content: .session(id: "session-a"))
        let second = PaneState(id: "studio/session-b", content: .session(id: "session-b"))
        let third = PaneState(id: "studio/session-c", content: .session(id: "session-c"))
        let layout = MultiplexerStore(layout: .leaf(first))
        layout.reconcileSessionPanes([first, second])
        layout.setFocusedPane(second.id)
        layout.updateRatio(between: first.id, and: second.id, ratio: 0.64)
        let split = layout.layout
        layout.reconcileSessionPanes([first, second, third])
        #expect(layout.layout.pane(for: second.id) == second)
        #expect(layout.focusedPaneId == second.id)
        layout.reconcileSessionPanes([first, second])
        #expect(layout.layout == split)
        layout.reconcileSessionPanes([first])
        #expect(layout.focusedPaneId == first.id)
    }

    private func withLiveFixture(
        _ test: (AtlasStore, AtlasFixtureTransport) async throws -> Void
    ) async throws {
        try await withFixture { store, fixture in
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                try await awaitAtlasChange {
                    store.machines.count == 2 && store.machines.keys.allSatisfy { id in
                        if case .live = store.readyLists[id] { return store.isLive(id) }
                        return false
                    }
                }
                try await test(store, fixture)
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
