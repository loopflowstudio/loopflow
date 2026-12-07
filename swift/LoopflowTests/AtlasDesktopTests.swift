import SwiftUI
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct AtlasDesktopTests {
    @FocusState private var filterFocused: Bool

    @Test(.timeLimit(.minutes(1)))
    func outlinerPagesDoNotOpenWorkAndClosingHandsBackToTheOpenParent() async throws {
        try await withLiveFixture { store, _ in
            let matches = store.projection.entries(.all, search: "record-run")
            #expect(matches.map(\.work.title) == ["My Work", "Studio", "Delivery", "Record one Run"])
            #expect(matches.map(\.depth) == [0, 1, 2, 3])
            let task = try #require(matches.last)
            #expect(store.projection.entries(.all, search: task.id.rawValue).map(\.id) == matches.map(\.id))
            #expect(store.projection.entries(.ready, search: "Delivery").map(\.id) == matches.map(\.id))
            let area = try #require(store.projection.ancestors(of: task.id).first)
            let row = AtlasWorkRow(store: store, entry: task)
            let sidebar = AtlasSidebarView(store: store, search: {})
            let ready = AtlasOutlinerView(store: store, ready: true, filterFocused: $filterFocused)
            let question = "Land the checked head?"
            try row.inspect().find(button: "Page").tap()
            #expect(store.canvas == .page(.work(task.id)))
            #expect(store.projection.watched.isEmpty)

            let taskPage = AtlasWorkDetailView(store: store, selection: .work(task.id))
            _ = try taskPage.inspect().find(text: "Land the checked head?")
            _ = try taskPage.inspect().find(text: "Stacked on delivery")
            try taskPage.inspect().find(button: "Delivery").tap()
            #expect(store.canvas == .page(.work(area.id)))
            let areaPage = AtlasWorkDetailView(store: store, selection: .work(area.id))
            _ = try areaPage.inspect().find(text: "Children")
            try areaPage.inspect().find(button: "Open").tap()
            try await awaitAtlasChange { store.projection.watched == [area.id] }
            _ = try areaPage.inspect().find(text: "Reporting here")
            _ = try sidebar.inspect().find(text: "Delivery")
            #expect(throws: (any Error).self) { try sidebar.inspect().find(text: "Studio") }

            try row.inspect().find(button: "Open").tap()
            try await awaitAtlasChange { store.projection.watched == [area.id, task.id] }
            #expect(store.projection.openEntries().map(\.depth) == [0, 1])
            #expect(store.readyCount == 1)
            _ = try ready.inspect().find(text: question)
            try taskPage.inspect().find(button: "Hand back").tap()
            try await awaitAtlasChange { store.projection.watched == [area.id] && store.canvas == .page(.work(area.id)) }
            #expect(throws: (any Error).self) { try sidebar.inspect().find(text: "Record one Run") }
            #expect(store.readyCount == 1)
            _ = try sidebar.inspect().find(text: "1")
            _ = try areaPage.inspect().find(text: question)
            try sidebar.inspect().find(button: "Ready").tap()
            #expect(store.canvas == .ready)
            _ = try ready.inspect().find(text: task.work.title)
            _ = try ready.inspect().find(text: question)
            try sidebar.inspect().find(button: "All Work").tap()
            #expect(store.canvas == .allWork)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func readyCanvasKeepsWireSentencesAndReportsProviderWaitsByMachine() async throws {
        try await withFixture { store, fixture in
            let sidebar = AtlasSidebarView(store: store, search: {})
            _ = try sidebar.inspect().find(text: "1")
            try sidebar.inspect().find(button: "Ready").tap()
            #expect(store.canvas == .ready)
            let ready = AtlasOutlinerView(store: store, ready: true, filterFocused: $filterFocused)
            let content = try ready.inspect()
            _ = try content.find(text: "Waiting for review.")
            _ = try content.find(text: "Land the checked head?")
            let labels = content.findAll(ViewType.Text.self).compactMap { try? $0.string() }
            #expect(labels.filter { $0 == "claude: Rate limit. Retrying at 12:25." }.count == 2)
            #expect(labels.contains { $0.hasPrefix("Studio Mac · as of ") })
            #expect(labels.contains { $0.hasPrefix("Laptop · as of ") })
            #expect(!labels.contains { $0.contains("Explore the fixture") || $0.contains("Needs you") })
            #expect(try AtlasFreshnessStrip(store: store).inspect().findAll(ViewType.Text.self)
                .compactMap { try? $0.string() }.contains { $0.hasPrefix("Laptop · as of ") })

            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                let studio = try #require(store.machines.values.first { $0.label == "Studio Mac" }?.id)
                let laptop = try #require(store.machines.values.first { $0.label == "Laptop" }?.id)
                #expect(store.projection.entries(.active).isEmpty)
                try await awaitAtlasChange {
                    store.isLive(studio) && store.isLive(laptop)
                }
                let active = store.projection.entries(.active).map(\.work.title)
                #expect(active.contains("Fixture Work 4"))
                await fixture.disconnect(studio)
                try await awaitAtlasChange {
                    if case .unreachable = store.machineStates[studio]?.reading { return true }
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
            let cached = try #require(store.projection.unboundWorkspaces.first)
            let cachedWorkspace = AtlasSelection.workspace(machineId: try #require(cached.machine.id), id: cached.value.id)
            let cachedPage = AtlasWorkDetailView(store: store, selection: cachedWorkspace)
            #expect(try cachedPage.inspect().find(button: "Sync").isDisabled())
            await #expect(throws: (any Error).self) { try await store.perform(.sync, on: cachedWorkspace) }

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
                    store.projection.workspace(resource)?.value.workId == task
                }
                #expect(!store.projection.unboundWorkspaces.contains { $0.value.id == workspace.value.id })
                #expect(store.projection.ready[task]?.contains { $0.machine.id == workspaceMachine } == true)
                _ = try taskPage.inspect().find(text: workspace.value.path)
                let head = try #require(workspace.value.pullRequest?.headSha)
                _ = try await store.perform(.land(expectedHead: head), on: resource)
                try await awaitAtlasChange {
                    store.projection.workspace(resource)?.value.landing?.state == .watching
                }
                #expect(store.projection.ready[task]?.map(\.machine.id) == [machine])

                let state = try #require(store.projection.states[task]?.first { $0.machine.id == machine })
                let runId = try #require(state.value.primaryRun?.id)
                let run = try await store.run(runId, on: machine)
                #expect(run.steps.map(\.name) == ["verify", "review"])
                let detail = try await store.detail(for: task)
                let planning = try AtlasPlanningFacets(detail: detail).inspect()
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
            try await awaitAtlasChange { store.projection.checkpoint(for: work) == nil && store.readyCount == 0 }
            _ = try line.inspect().find(button: "Steer")

            await losingDraft.submit(to: store)
            let lost = try #require(losingDraft.receipt)
            _ = try AtlasInputReceiptView(receipt: lost, canRetract: true, retract: {})
                .inspect().find(text: "Already answered · hold by you from \(machine)")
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
    func peerSteerReceiptsStayOnTheAcceptingMachine() async throws {
        try await withLiveFixture { store, fixture in
            let studio = try #require(store.machines.values.first { $0.label == "Studio Mac" }?.id)
            let laptop = try #require(store.machines.values.first { $0.label == "Laptop" }?.id)
            let target = SteerTarget.session(sessionId: "session_atlas_companion")
            #expect(!store.canSteer(target, on: laptop))
            let receipt = try await store.sendSteer("Please inspect the checked head.", to: target, on: studio)
            #expect(receipt.machine == studio)
            var observed = await store.observeSteer(receipt).makeAsyncIterator()
            #expect(await observed.next() == receipt.steer)
            var wrongMachine = await fixture.observeSteer(receipt.steer.id, on: laptop).makeAsyncIterator()
            #expect(await wrongMachine.next() == nil)
            let retracted = try await store.retractSteer(receipt)
            #expect(retracted.machine == studio)
            #expect(retracted.steer.retractedAt != nil)
            #expect(await observed.next() == retracted.steer)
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

    @Test func routingUsesPositionalProvenanceAndRendersProducerSpend() async throws {
        try await withFixture { store, _ in
            let task = try #require(store.projection.ready.keys.first)
            let ancestors = store.projection.ancestors(of: task)
            let repository = ancestors.first(where: \.isRepository)
            let repo = try #require(repository)
            let root = try #require(ancestors.last)
            let key = "agents.implement"

            func route(_ scope: WorkId) async throws -> ConfigExplain {
                let routes = try await store.routing(for: scope)
                return try #require(routes.first { $0.key == key })
            }

            let inherited = try await route(task)
            #expect(inherited.value == .string("codex:sol"))
            #expect(inherited.layers[1].source == .workSetting(workId: task))
            #expect(inherited.layers[1].value == .cleared)
            let layers = try AtlasRoutingLayers(store: store, route: inherited).inspect()
            _ = try layers.find(text: "Cleared · inherits")
            _ = try layers.find(text: "Studio personal")
            _ = try layers.find(text: ".lf/config.yaml")
            _ = try layers.find(text: "Read-only")

            _ = try await store.setAgent("codex:personal", for: key, in: root.id)
            let leaf = try await store.setAgent("claude:leaf", for: key, in: task)
            #expect(leaf.value == .string("claude:leaf"))
            #expect(try await route(repo.id).value == .string("codex:sol"))
            let cleared = try await store.setAgent(nil, for: key, in: task)
            #expect(cleared.value == .string("codex:sol"))
            #expect(cleared.layers[1].value == .cleared)
            _ = try await store.setAgent(nil, for: key, in: repo.id)
            let teamDefault = try await route(task)
            #expect(teamDefault.value == .string("claude:fable"))
            #expect(teamDefault.layers.last?.source == .builtin)

            let router = AtlasRoutingMatrixView(store: store, work: task)
            _ = try router.inspect().find(button: "Scope · Record one Run")
            let missingUsage = try await store.usage(for: task)
            #expect(missingUsage == nil)
            let teamTable = AtlasRoutingTable(store: store, routes: [teamDefault], usage: missingUsage, edit: { _ in })
            let unpriced = try teamTable.inspect()
            _ = try unpriced.find(text: "Set by .lf/config.yaml")
            _ = try unpriced.find(text: "Total spend · —")

            let usage = try await store.usage(for: root.id)
            let routes = try await store.routing(for: root.id)
            var edited: String?
            let table = AtlasRoutingTable(store: store, routes: routes, usage: usage, edit: { edited = $0 })
            let content = try table.inspect()
            _ = try content.find(text: "Set by My Work")
            _ = try content.find(text: "Top 10 Tasks by spend")
            _ = try content.find(text: "Average per Task · \(6.0.formatted(.currency(code: "USD"))) · 2 of 3 priced")
            _ = try content.find(text: 12_400.formatted())
            _ = try content.find(text: 0.75.formatted(.percent))
            _ = try content.find(viewWithAccessibilityLabel: "2 fallbacks")
            _ = try content.find(viewWithAccessibilityLabel: "— fallbacks")
            _ = try content.find(viewWithAccessibilityLabel: "Spend: —")
            _ = try content.find(viewWithAccessibilityLabel: "Share of spend: —")
            try content.find(button: "Edit…").tap()
            #expect(edited == key)
            try content.find(button: "Fixture Work 4").tap()
            let secondTask = try #require(usage?.topTasks.last?.workId)
            #expect(store.canvas == .page(.work(secondTask)))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func workspaceActionsFollowTheReportedCheckoutAndKeepLandingHeadPinned() async throws {
        try await withLiveFixture { store, fixture in
            let unbound = try #require(store.projection.unboundWorkspaces.first { $0.value.pullRequest == nil })
            let machine = try #require(unbound.machine.id)
            let checkout = AtlasSelection.workspace(machineId: machine, id: unbound.value.id)
            let page = AtlasWorkDetailView(store: store, selection: checkout)
            #expect(try !page.inspect().find(button: "Sync").isDisabled())
            #expect(try page.inspect().find(button: "Land…").isDisabled())
            let synced = try await store.perform(.sync, on: checkout)
            #expect(synced.baseCommit != unbound.value.baseCommit)
            let published = try await store.perform(.publish, on: checkout)
            #expect(published.pullRequest?.phase == .open)
            let head = try #require(published.pullRequest?.headSha)
            try await awaitAtlasChange { store.projection.workspace(checkout)?.value == published }
            #expect(try !page.inspect().find(button: "Land…").isDisabled())
            await #expect(throws: (any Error).self) {
                try await store.perform(.land(expectedHead: synced.baseCommit), on: checkout)
            }
            #expect(store.projection.workspace(checkout)?.value.landing == nil)
            let watching = try await store.perform(.land(expectedHead: head), on: checkout)
            #expect(watching.landing?.requestedHeadSha == head)
            #expect(watching.landing?.state == .watching)

            let blocked = try #require(store.projection.unboundWorkspaces.first { $0.value.landing?.state == .blocked })
            let source = try #require(blocked.machine.id)
            let from = AtlasSelection.workspace(machineId: source, id: blocked.value.id)
            let to = AtlasSelection.workspace(machineId: machine, id: blocked.value.id)
            store.show(.page(from))
            #expect(store.workspaceDestinations(from: from) == [machine])
            let moved = try await store.perform(.move(to: machine), on: from)
            #expect(moved.path != blocked.value.path)
            try await awaitAtlasChange {
                store.projection.workspace(from) == nil && store.projection.workspace(to)?.value == moved
            }
            #expect(store.canvas == .page(to))
            #expect(store.readyCount == 1)
            let arrived = AtlasWorkDetailView(store: store, selection: to)
            _ = try arrived.inspect().find(text: moved.path)
            let movedHead = try #require(moved.pullRequest?.headSha)
            _ = try await store.perform(.land(expectedHead: movedHead), on: to)
            try await awaitAtlasChange {
                store.projection.workspace(to)?.value.landing?.state == .watching
            }
            _ = try arrived.inspect().find(text: "Watching required checks.")

            await fixture.disconnect(source)
            try await awaitAtlasChange { !store.isLive(source) }
            #expect(try arrived.inspect().find(button: "Move…").isDisabled())
            await #expect(throws: (any Error).self) {
                try await store.perform(.move(to: source), on: to)
            }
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
                    store.machines.count == 2 && store.machines.keys.allSatisfy(store.isLive)
                }
                try await test(store, fixture)
            }
        }
    }

    private func withFixture(
        _ test: (AtlasStore, AtlasFixtureTransport) async throws -> Void
    ) async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedAtlasCache(await fixture.snapshot(), in: directory)
        let store = AtlasStore(transport: fixture, directory: directory)
        #expect(await fixture.callCount == 0)
        try await test(store, fixture)
    }
}
