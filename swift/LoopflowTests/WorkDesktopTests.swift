@testable import LoopflowDesign
import SwiftUI
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkDesktopTests {

    @Test(arguments: [("HTTPS://github.com/team/repo/pull/43", true), ("https://user@example.com", false)])
    func workspaceFacetLinksOnlyValidWebAddresses(address: String, valid: Bool) async throws {
        try await withFixture(WorkFixtureTransport(studioPullRequestURL: address)) { window, _ in
            let workspaces = window.store.projection.unboundWorkspaces
            let studio = try #require(workspaces.first { $0.value.pullRequest != nil })
            let place = ViewAddress.Place.workspace(machineId: studio.machine, id: studio.value.id)
            let label = try WorkDetailView(window: window, selection: place).inspect().find(text: "PR #43 · open")
            let link = try? label.find(ViewType.Link.self, relation: .parent)
            #expect(try link?.url().absoluteString == (valid ? address : nil))
        }
    }

    @Test func commandWClosesTheWindowWithoutChangingAttendance() async throws {
        final class CloseObserver: NSObject, NSWindowDelegate {
            var closed = false
            func windowWillClose(_ notification: Notification) { closed = true }
        }

        try await withLiveFixture { workWindow, _ in
            let work = try #require(workWindow.store.projection.waiting.first?.work)
            try #require(await workWindow.store.setAttended(true, for: work, notices: workWindow.notices)?.value.count == 1)
            workWindow.navigate(to: .init(place: .work(work)))
            let monitor = WorkKeyMonitor.Coordinator(workWindow: workWindow)
            let window = NSWindow(contentRect: .zero, styleMask: [.titled, .closable], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            let observer = CloseObserver()
            window.delegate = observer
            let close = try terminalKeyEvent("w", 13, .command, windowNumber: window.windowNumber)
            #expect(monitor.handle(close, in: window))
            #expect(observer.closed)
            #expect(workWindow.store.isAttended(work))
        }
    }

    @Test func browsingAndChangingAttendanceAreIndependent() async throws {
        try await withLiveFixture { workWindow, _ in
            let matches = workWindow.store.projection.catalog(matching: "record-run")
            #expect(matches.map(\.work.title) == ["My Work", "Studio", "Delivery", "Record one Run"])
            #expect(matches.map(\.depth) == [0, 1, 2, 3])
            let task = try #require(matches.last)
            #expect(workWindow.store.projection.catalog(matching: task.id.rawValue).map(\.id) == matches.map(\.id))
            #expect(workWindow.store.projection.portfolioRows(.init(filter: .waiting, search: "Delivery")).map(\.id) == matches.dropFirst().map(\.id))
            let area = try #require(workWindow.store.projection.ancestors(of: task.id).first)
            let row = WorkChildrenView(window: workWindow, work: area.id, children: [task.work])
            let sidebar = WorkSidebarView(window: workWindow)
            let (outlinerWindow, outlinerHost) = mountOutliner(workWindow)
            defer { outlinerWindow.contentView = nil }
            try row.inspect().find(button: task.work.displayName).tap()
            #expect(workWindow.canvas == .work(task.id))
            #expect(workWindow.store.attendedWork.isEmpty)
            #expect(workWindow.sidebarAncestor == area.id)

            let taskPage = WorkDetailView(window: workWindow, selection: .work(task.id))
            _ = try taskPage.inspect().find(text: "Land the checked head?")
            _ = try taskPage.inspect().find(text: "Stacked on delivery")
            #expect(throws: (any Error).self) { try taskPage.inspect().find(button: "Delivery") }
            guard case .runningHead(let crumbs, let title) = WorkTopBarView(window: workWindow).location else {
                Issue.record("A Work Page should have a running head")
                return
            }
            #expect(title == "Record one Run")
            #expect(crumbs.map(\.title) == ["All repositories", "studio", "delivery"])
            let parent = try #require(crumbs.last)
            workWindow.navigate(to: .init(place: parent.destination))
            #expect(workWindow.canvas == .work(area.id))
            let areaPage = WorkDetailView(window: workWindow, selection: .work(area.id))
            _ = try areaPage.inspect().find(text: "Children")
            try areaPage.inspect().find(RexIconButton.self).button().tap()
            _ = try areaPage.inspect().find(text: "Reporting here")
            _ = try sidebar.inspect().find(text: "delivery")
            _ = try sidebar.inspect().find(text: "studio")

            try #require(await workWindow.store.setAttended(true, for: task.id, notices: workWindow.notices)?.value.count == 1)
            #expect(workWindow.store.isAttended(area.id))
            workWindow.navigate(to: .init(place: .work(task.id)))
            #expect(workWindow.store.isAttended(task.id))
            #expect(workWindow.sidebarEntries.map(\.depth) == [0, 1])
            workWindow.setScope(area.id)
            #expect(workWindow.store.projection.waiting.count == 1)
            let attention = try #require(workWindow.sidebarEntries.first { $0.id == task.id }?.execution)
            #expect(attention.value.status == .waiting)
            #expect(throws: (any Error).self) { try sidebar.inspect().find(text: "Checkpoint") }
            try await outlinerHost.waitForAX("Waiting")
            try await awaitWorkChange { workWindow.store.canSetAttended(task.id) && workWindow.store.projection.states[task.id]?.contains { $0.value.attended } == true }
            try taskPage.inspect().find(button: "Attended").tap()
            #expect(workWindow.canvas == .work(task.id))
            #expect(workWindow.store.attendedWork == [area.id])
            _ = try sidebar.inspect().find(text: "record-run")
            #expect(workWindow.store.projection.waiting.count == 1)
            _ = try sidebar.inspect().find(text: "1")
            _ = try areaPage.inspect().find(text: "record-run")
            workWindow.setScope(nil)
            try sidebar.inspect().find(button: "Open “All repositories”").tap()
            #expect(workWindow.canvas == .portfolio)
            try await outlinerHost.waitForAX(task.work.displayName)
            try await outlinerHost.waitForAX("Waiting")
            WorkAction.portfolio.perform(workWindow)
            #expect(workWindow.canvas == .portfolio)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func workPageShowsProofAndRefreshesOnExecutionChange() async throws {
        try await withLiveFixture { workWindow, fixture in
            let work = try #require(workWindow.store.projection.waiting.first?.work)
            let ancestors = workWindow.store.projection.ancestors(of: work)
            let area = try #require(ancestors.first)
            try #require(await workWindow.store.setAttended(true, for: area.id, notices: workWindow.notices)?.value.count == 1)
            try await awaitWorkChange { workWindow.store.projection.states[area.id]?.contains(where: \.value.attended) == true }
            for node in ancestors {
                let page = WorkDetailView(window: workWindow, selection: .work(node.id))
                #expect(throws: (any Error).self) {
                    try page.inspect().find(viewWithAccessibilityIdentifier: "proof-of-work")
                }
            }

            NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
            let frame = NSRect(x: 0, y: 0, width: 700, height: 800)
            let page = WorkDetailView(window: workWindow, selection: .work(work))
            let host = NSHostingView(rootView: page)
            let window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
            window.contentView = host
            defer { window.contentView = nil }

            try await host.waitForAX("Proof-of-work receipts · 1 command")
            await fixture.setWorkProof(nil, for: work)
            let unbound = try #require(workWindow.store.projection.unboundSessions.first)
            let session = ViewAddress.Place.session(machineId: unbound.machine, id: unbound.value.id)
            try await workWindow.bind(session, to: work)
            try await awaitWorkChange { workWindow.store.projection.workID(for: session) == work }
            try await host.waitForAX("No verification commands recorded")
        }
    }

    @Test func machineHealthDistinguishesCachedFromUnreachable() {
        var report = MachineReport(name: "Mini", state: nil)
        #expect(WorkTreeProjection(list: nil, machines: ["mini": report]).health.tone == nil)

        report.stateReach = .unreachable(lastSeenAt: nil, reason: "offline")
        #expect(WorkTreeProjection(list: nil, machines: ["mini": report]).health.tone == .warning)
    }

    @Test func machineHealthOpensOnlyActionableLiveCheckoutsOutsideOpenWork() async throws {
        try await withLiveFixture(WorkFixtureTransport(lowDisk: false)) { window, fixture in
            let store = window.store
            let machine = await fixture.localMachine()
            let original = try #require(store.machines[machine]?.state)
            let task = try #require(store.projection.catalog.first { $0.work.shortName == "fixture-5" }?.work)
            let queued = try await fixture.reportRetirement(for: task.id, on: machine, needsPerson: false)
            let queuedPlace = ViewAddress.Place.workspace(machineId: machine, id: queued.id)
            try await awaitWorkChange { store.projection.workspace(queuedPlace) != nil }
            #expect(store.projection.health.machineCount == 0)

            let checkout = try await fixture.reportRetirement(for: task.id, on: machine, needsPerson: true)
            let place = ViewAddress.Place.workspace(machineId: machine, id: checkout.id)
            try await awaitWorkChange { store.projection.workspace(place) != nil }
            #expect(store.projection.health.rows.map(\.title) == [task.title])
            try await fixture.setWorkEnded(task.id, reason: .completed)
            try await awaitWorkChange { store.projection.work(task.id) == nil }

            let health = store.projection.health
            #expect(health.machineCount == 1)
            #expect(health.tone == .warning)
            let row = try #require(health.rows.first)
            #expect(row.title == checkout.branch)
            #expect(row.sentence == checkout.retirement?.sentence)
            #expect(row.evidence == store.machineName(machine))
            #expect(row.destination == place)
            var closed = false
            let popover = MachineHealthContent(window: window) { closed = true }
            #expect(throws: (any Error).self) { try popover.inspect().find(button: "Retry") }
            try popover.inspect().find(text: row.sentence).find(ViewType.Button.self, relation: .parent).tap()
            #expect(closed)
            #expect(window.canvas == place)
            #expect(window.companion(for: place).target == .brief)

            let state = try #require(store.machines[machine]?.state)
            await fixture.publishState(.cached(at: state.observedAt, value: state), to: machine)
            try await awaitWorkChange { store.machines[machine]?.stateReach == .cached }
            #expect(store.projection.health.rows.map(\.id.kind) == [.cached])
            #expect(store.projection.health.tone == nil)
            _ = try popover.inspect().find(button: "Retry")
            await fixture.disconnect(machine)
            try await awaitWorkChange { store.projection.health.rows.map(\.id.kind) == [.unreachable] }
            await fixture.publishState(.live(value: original), to: machine)
            try await awaitWorkChange { store.isLive(machine) && store.projection.workspace(place) == nil }
            #expect(store.projection.health.machineCount == 0)
            #expect(store.projection.health.tone == nil)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func portfolioAndMachineHealthFollowLiveReports() async throws {
        try await withFixture { workWindow, fixture in
            #expect(workWindow.store.projection.waiting.isEmpty)
            workWindow.navigate(to: .init(place: .portfolio))
            #expect(workWindow.canvas == .portfolio)
            workWindow.state.expandedWork = Set(workWindow.store.projection.rollups.keys)
            let outliner = WorkOutlinerView(window: workWindow)
            let (outlinerWindow, outlinerHost) = mountOutliner(workWindow)
            defer { outlinerWindow.contentView = nil }
            try await outlinerHost.waitForAX("record-run")
            let swiftUILabels = try outliner.inspect().findAll(ViewType.Text.self).compactMap { try? $0.string() }
            let tableLabels = visibleOutlinerLabels(in: outlinerHost)
            #expect(swiftUILabels.filter { $0 == "claude: Rate limit. Retrying at 12:25." }.count == 1)
            #expect(swiftUILabels.contains { $0.contains("Laptop · as of") && $0.contains("Studio Mac · as of") })
            #expect(!swiftUILabels.contains("—"))
            #expect(!tableLabels.contains("—"))
            let health = workWindow.store.projection.health
            let disks = health.rows.filter { $0.id.kind == .diskLow }
            #expect(health.machineCount == 2)
            #expect(health.rows.filter { $0.id.kind == .cached }.count == 2)
            #expect(health.tone == .warning)
            #expect(Set(disks.map(\.title)) == ["Studio Mac", "Laptop"])
            #expect(disks.map(\.sentence) == ["Disk is low: 1.7 GB free.", "Disk is low: 1.7 GB free."])
            #expect(disks.allSatisfy { $0.evidence?.hasPrefix("as of ") == true })
            _ = try WorkTopBarView(window: workWindow).inspect().find(text: "2")

            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await workWindow.store.observe() }
                defer { group.cancelAll() }
                let studio = try #require(workWindow.store.machines.first { $0.value.name == "Studio Mac" }?.key)
                let laptop = try #require(workWindow.store.machines.first { $0.value.name == "Laptop" }?.key)
                #expect(workWindow.store.projection.portfolioRows(.init(filter: .working)).isEmpty)
                try await awaitWorkChange {
                        workWindow.store.machines.values.allSatisfy { $0.stateReach.isLive }
                }
                let active = workWindow.store.projection.portfolioRows(.init(filter: .working)).map(\.work.title)
                #expect(active.contains("Fixture Work 4"))
                try await eventually("live state replaces cached evidence") {
                    outlinerWindow.layoutIfNeeded()
                    return visibleOutlinerLabels(in: outlinerHost).contains("Waiting")
                }
                await fixture.disconnect(studio)
                try await awaitWorkChange {
                    if case .unreachable = workWindow.store.machines[studio]?.stateReach { return true }
                    return false
                }
                let studioHealth = workWindow.store.projection.health
                let offline = try #require(studioHealth.rows.first { $0.id.kind == .unreachable })
                #expect(offline.title == "Studio Mac")
                #expect(offline.sentence == workWindow.store.machineFreshness(studio))
                #expect(studioHealth.machineCount == 2)
                let laptopState = try #require(workWindow.store.machines[laptop]?.state)
                await fixture.publishState(.cached(at: laptopState.observedAt, value: laptopState), to: laptop)
                try await awaitWorkChange {
                    if case .cached = workWindow.store.machines[laptop]?.stateReach { return true }
                    return false
                }
                let combined = workWindow.store.projection.health
                #expect(combined.machineCount == 2)
                #expect(Set(combined.rows.map(\.id.kind)) == [.diskLow, .cached, .unreachable])
                await fixture.disconnect(laptop)
                try await awaitWorkChange { !workWindow.store.isLive(laptop) }
                #expect(workWindow.store.projection.waiting.isEmpty)
                let work = try #require(laptopState.works.first?.workId)
                #expect(workWindow.checkpointTarget(for: work)?.machine == laptop)
            }
        }
    }

    @Test func windowAlertKeepsSignalsAndRetries() throws {
        let message = try #require(WorkTopBarView.alert(workList: "Work RPC ended", fleet: "Machine RPC ended"))
        #expect(message == "Work list unavailable · Work RPC ended · Machine reports unavailable · Machine RPC ended")
        var retried = false
        let header = WindowHeader(location: .alert(message),
            navigation: .init(sidebarCollapsed: true, canGoBack: true, canGoForward: true),
            perform: { if case .retry = $0 { retried = true } }, openCrumb: { (_: String) in }) {
                Text("Waiting and Machine health")
            }
        let content = try header.inspect()
        for label in [message, "Waiting and Machine health"] {
            _ = try content.find(text: label)
        }
        try content.find(button: "Retry").tap()
        #expect(retried)
    }

    @Test(.timeLimit(.minutes(1)))
    func onlyLiveUnboundLocalSessionsCanBind() async throws {
        try await withFixture { workWindow, _ in
            let report = try #require(workWindow.store.projection.unboundSessions.first)
            let machine = report.machine
            let session = ViewAddress.Place.session(machineId: machine, id: report.value.id)
            let task = try #require(workWindow.store.projection.catalog(matching: "record-run").last?.id)
            let page = WorkDetailView(window: workWindow, selection: session)
            #expect(throws: (any Error).self) { try page.inspect().find(button: "Bind to Work…") }
            _ = try page.inspect().find(text: "Explore the fixture")
            #expect(throws: (any Error).self) { try page.inspect().find(text: "Children") }
            await #expect(throws: (any Error).self) { try await workWindow.bind(session, to: task) }
            workWindow.navigate(to: .init(place: session))
            let cached = try #require(workWindow.store.projection.unboundWorkspaces.first)
            let cachedWorkspace = ViewAddress.Place.workspace(machineId: cached.machine, id: cached.value.id)
            let cachedPage = WorkDetailView(window: workWindow, selection: cachedWorkspace)
            #expect(throws: (any Error).self) { try cachedPage.inspect().find(button: "Sync") }
            await #expect(throws: (any Error).self) { try await workWindow.perform(.sync, on: cachedWorkspace) }

            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await workWindow.store.observe() }
                defer { group.cancelAll() }
                try await awaitWorkChange { workWindow.store.canBind(session) }
                #expect(try !page.inspect().find(button: "Bind to Work…").isDisabled())
                try await workWindow.bind(session, to: task)
                try await awaitWorkChange { workWindow.store.projection.workID(for: session) == task }
                #expect(workWindow.canvas == .work(task))
                #expect(!workWindow.store.canBind(session))
                workWindow.step(.back)
                #expect(workWindow.canvas == session)
                #expect(throws: (any Error).self) { try page.inspect().find(button: "Bind to Work…") }
                workWindow.step(.forward)
                let taskPage = WorkDetailView(window: workWindow, selection: .work(task))
                _ = try taskPage.inspect().find(text: "Explore the fixture")

                let workspace = try #require(workWindow.store.projection.unboundWorkspaces.first { $0.value.landing?.state == .blocked })
                let workspaceMachine = workspace.machine
                let resource = ViewAddress.Place.workspace(machineId: workspaceMachine, id: workspace.value.id)
                let workspacePage = WorkDetailView(window: workWindow, selection: resource)
                _ = try workspacePage.inspect().find(text: workspace.value.branch)
                #expect(throws: (any Error).self) { try workspacePage.inspect().find(text: workspace.value.path) }
                #expect(!workWindow.store.canBind(resource))
                #expect(throws: (any Error).self) { try workspacePage.inspect().find(button: "Bind to Work…") }

                let state = try #require(workWindow.store.projection.states[task]?.first { $0.machine == machine })
                let position = WorkTreeProjection.RunPosition(machine: machine, status: try #require(state.value.primaryRun))
                await workWindow.store.readRun(at: position)
                let run = try #require(workWindow.store.runReading(at: position)?.value)
                #expect(run.steps.map(\.name) == ["verify", "review", "review"])
                #expect(run.steps.last?.id == run.status.currentStepId)
                #expect(run.steps[1].id != run.status.currentStepId)
                let detail = try await workWindow.store.detail(for: task)
                let planning = try WorkPlanningFacets(window: workWindow, detail: detail).inspect()
                _ = try planning.find(text: "Use the existing checkout.")
                #expect(planning.findAll(ViewType.Text.self).compactMap { try? $0.string() }.contains { $0.hasSuffix(" · —") })
            }
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func remountingRunRowReusesItsReadUntilTheRunAdvances() async throws {
        try await withLiveFixture { workWindow, fixture in
            let work = try #require(workWindow.store.projection.waiting.first?.work)
            let checkpoint = try #require(workWindow.checkpointTarget(for: work))
            let machine = checkpoint.machine
            @MainActor func report() throws -> WorkTreeProjection.Report<WorkExecution> {
                try #require(workWindow.store.projection.states[work]?.first { $0.machine == machine })
            }
            @MainActor @ViewBuilder
            func row(_ report: WorkTreeProjection.Report<WorkExecution>?) -> some View {
                if let report {
                    WorkRunRead(store: workWindow.store, report: report) { run in
                        Text(run?.steps.last?.state.rawValue ?? "Not read")
                    }
                }
            }
            let before = try report()
            let waiting = WorkTreeProjection.RunPosition(machine: machine, status: try #require(before.value.primaryRun))
            #expect(try row(before).inspect().find(text: "Not read").string() == "Not read")
            let host = NSHostingView(rootView: row(before))
            host.frame.size = CGSize(width: 240, height: 48)
            host.layoutSubtreeIfNeeded()
            try await awaitWorkChange { workWindow.store.runReading(at: waiting)?.value != nil }
            #expect(await fixture.runReadCount == 1)

            host.rootView = row(nil)
            host.layoutSubtreeIfNeeded()
            host.rootView = row(before)
            host.layoutSubtreeIfNeeded()
            #expect(try host.rootView.inspect().find(text: "waiting").string() == "waiting")
            // Check the request path even if SwiftUI has yet to schedule the new row's task.
            await workWindow.store.readRun(at: waiting)
            #expect(await fixture.runReadCount == 1)

            let state = try #require(workWindow.store.machines[machine]?.state)
            await fixture.disconnect(machine)
            try await awaitWorkChange { !workWindow.store.isLive(machine) }
            #expect(workWindow.store.runReading(at: waiting)?.value?.status == waiting.status)
            await fixture.publishState(.live(value: state), to: machine)
            try await awaitWorkChange { workWindow.store.isLive(machine) }
            await workWindow.store.readRun(at: waiting)
            #expect(await fixture.runReadCount == 1)

            await workWindow.store.answerCheckpoint("hold", at: checkpoint, notices: workWindow.notices)
            try await awaitWorkChange {
                workWindow.store.projection.states[work]?.first { $0.machine == machine }?.value.primaryRun?.state == .ended
            }
            let after = try report()
            let ended = WorkTreeProjection.RunPosition(machine: machine, status: try #require(after.value.primaryRun))
            #expect(ended.status.id == waiting.status.id)
            #expect(workWindow.store.runReading(at: waiting) == nil)
            #expect(try row(after).inspect().find(text: "Not read").string() == "Not read")
            host.rootView = row(after)
            host.layoutSubtreeIfNeeded()
            try await awaitWorkChange { workWindow.store.runReading(at: ended)?.value != nil }
            #expect(try host.rootView.inspect().find(text: "succeeded").string() == "succeeded")
            #expect(await fixture.runReadCount == 2)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func checkpointReceiptSurvivesNavigationAndReadsTheExactGeneration() async throws {
        try await withLiveFixture { workWindow, fixture in
            let item = try #require(workWindow.store.projection.waiting.first)
            guard case .stop(let stop) = item else {
                Issue.record("Expected a waiting checkpoint")
                return
            }
            try await fixture.removeSessions(from: stop.work)
            let selection = ViewAddress.Place.work(stop.work)
            try await awaitWorkChange { workWindow.store.projection.chatSessions(for: selection).isEmpty }
            workWindow.openWaiting(.stop(stop))
            let page = WorkPage(window: workWindow, selection: selection)
            let dock = try page.inspect().find(WorkCheckpointDock.self)
            let composer = workWindow.composer(for: selection)
            composer.edit("Keep this draft", to: WorkSteerTarget(.work(workId: stop.work), title: "Review", machine: nil))
            await fixture.loseNextCheckpointResponse()
            let options = dock.findAll(KeycapButton.self)
            let label = try #require(stop.checkpoint.options.first { $0.value == "hold" }?.label)
            let hold = try #require(options.first { (try? $0.find(text: label).string()) == label })
            try hold.button().tap()
            try await awaitWorkChange { workWindow.store.checkpointReply(for: stop)?.needsReadback == true }
            let reply = try #require(workWindow.store.checkpointReply(for: stop))
            try await awaitWorkChange { workWindow.store.projection.answeringCheckpoint(for: stop.work) == nil }
            workWindow.navigate(to: .init(place: .portfolio))
            workWindow.step(.back)
            #expect(workWindow.checkpointTarget(for: stop.work)?.id == stop.id)
            try page.inspect().find(button: "Check status").tap()
            try await awaitWorkChange { !reply.needsReadback }
            guard case .recorded(let answer) = reply.state else {
                Issue.record("Expected the recorded answer after readback")
                return
            }
            #expect(answer.runStepId == stop.id.runStepId && answer.generation == stop.id.generation)
            #expect(await fixture.checkpointReads == [stop.id])
            #expect(await fixture.checkpointWrites == [.init(runStepId: stop.id.runStepId, generation: stop.id.generation, value: "hold", reason: nil)])
            #expect(composer.draft == "Keep this draft")
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: ["unavailable", "outcome_unknown", "unknown_code"])
    func failedSteerKeepsTheNextDropAndRestoresNotesOnlyOnRefusal(failure: String) async throws {
        try await withLiveFixture { workWindow, fixture in
            let projection = workWindow.store.projection
            let work = try #require(projection.catalog.first { $0.work.shortName == "delivery" }?.id)
            #expect(projection.chatSessions(for: .work(work)).isEmpty)
            let composer = workWindow.composer(for: .work(work))
            try await workWindow.stageDrop(.text("Check the second case"), onto: work)
            let target = try #require(composer.draftTarget)
            let comments = workWindow.deck.transcripts.reviewQueues[work]
            let range = ReviewSelection(path: "main.swift", side: .new, revision: "head", first: 2, last: 2)
            comments.items = [ReviewComment(selection: range, text: "Check the retry", anchor: ["retry()"])]
            let body = composer.draft + "\n\n" + ReviewComment.message(comments.items)
            await fixture.beforeSteerReply {
                #expect(composer.busy)
                try await workWindow.stageDrop(.text("Next, check the third case"), onto: work)
                throw ServerError(code: failure, failure: .sentence("Unknown outcome"), data: .null)
            }
            await composer.submit(to: workWindow, target: target, delivery: .afterTurn)
            #expect(!composer.busy && composer.draftTarget == target)
            #expect(comments.items.isEmpty && comments.deliveries.isEmpty)
            if failure == "unavailable" {
                #expect(composer.receipt == nil)
                #expect(composer.draft == body + "\n\nNext, check the third case")
            } else {
                guard case .unconfirmed(let text) = composer.receipt else {
                    Issue.record("Expected the saved steer to remain unconfirmed")
                    return
                }
                #expect(text == body)
                #expect(composer.draft == "Next, check the third case")
            }
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: ["Check again", "Check again\n\nwith the new input"])
    func steerReplyLeavesAReplacementDraftIntact(replacement: String) async throws {
        try await withLiveFixture { workWindow, fixture in
            let work = try #require(workWindow.store.projection.waiting.first?.work)
            let composer = workWindow.composer(for: .work(work))
            let target = WorkSteerTarget(.work(workId: work), title: "Review", machine: nil)
            composer.edit("Check again", to: target)
            await fixture.beforeSteerReply {
                composer.edit(replacement, to: target)
                throw ServerError(code: "outcome_unknown", failure: .sentence("Lost reply"), data: .null)
            }
            await composer.submit(to: workWindow, target: target)
            #expect(composer.draft == replacement && composer.draftTarget == target)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func refusedSteerKeepsItsDraftAndTarget() async throws {
        try await withLiveFixture { workWindow, _ in
            let target = WorkSteerTarget(.session(sessionId: "gone"), title: "Gone", machine: "offline")
            let composer = workWindow.composer(for: .session(machineId: "offline", id: "gone"))
            composer.edit("Keep this draft", to: target)
            await composer.submit(to: workWindow, target: target)
            #expect(composer.draft == "Keep this draft" && composer.draftTarget == target)
            #expect(!composer.busy && composer.receipt == nil)
            #expect(workWindow.notices.current?.text == "Steer couldn’t be sent: No live Sessions match this Steer target.")
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func subtreeSteerPreviewsBothMachinesAndRetractsBeforeClaim() async throws {
        try await withLiveFixture { workWindow, fixture in
            let work = try #require(workWindow.store.projection.waiting.first?.work)
            let area = try #require(workWindow.store.projection.ancestors(of: work).first)
            let line = WorkSessionComposerView(window: workWindow, selection: .work(area.id))
            _ = try line.inspect().find(text: "Steer Delivery")
            _ = try line.inspect().find(text: "Laptop (1) · Studio Mac (2)")
            let composer = workWindow.composer(for: .work(area.id))
            let target = WorkSteerTarget(.work(workId: area.id), title: area.title, machine: nil)
            composer.edit("Summarize the checked head.", to: target)
            await composer.submit(to: workWindow, target: target)
            let id = try #require(composer.steerID)
            let observer = Task { await composer.trackSteer(id, from: workWindow) }
            defer { observer.cancel() }
            try await awaitWorkChange { composer.steer != nil }
            let sent = try #require(composer.steer)
            #expect(sent.deliveries.count == 3)
            #expect(sent.deliveries.allSatisfy { $0.sentence == "Saved for its next turn." })
            let receipt = try #require(composer.receipt)
            let controls = WorkSteerReceiptView(receipt: receipt, canRetract: true, retract: {})
            #expect(try !controls.inspect().find(button: "Take it back").isDisabled())
            await composer.retract(through: workWindow)
            try await awaitWorkChange { composer.steer?.retractedAt != nil }
            let retracted = try #require(composer.steer)
            #expect(retracted.retractedAt != nil)
            #expect(retracted.deliveries.allSatisfy { $0.sentence == "Taken back before its next turn." })
            let now = WorkSteerReceiptView(receipt: try #require(composer.receipt), canRetract: true, retract: {})
            #expect(throws: (any Error).self) { try now.inspect().find(button: "Take it back") }

            let studio = try #require(workWindow.store.machines.first { $0.value.name == "Studio Mac" }?.key)
            await fixture.disconnect(studio)
            try await awaitWorkChange { !workWindow.store.isLive(studio) }
            _ = try line.inspect().find(text: "Laptop (1)")
            #expect(try line.inspect().findAll(ViewType.Text.self).map { try $0.string() }
                .contains { $0.hasPrefix("Cannot confirm Studio Mac (as of") && $0.contains("unreachable:") })
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func terminalReadsHolderViewersAndUsesSeparateAttachment() async throws {
        try await withLiveFixture { workWindow, fixture in
            let work = try #require(workWindow.store.projection.waiting.first?.work)
            let live = workWindow.store.projection.liveSessions(for: .work(work))
            #expect(live.count == 2)
            let address = try #require(live.first { workWindow.store.machineName($0.machine) == "Laptop" })
            var stream = await workWindow.store.observeSession(address).makeAsyncIterator()
            let first = try #require(try await stream.next())
            let workspace = try #require(first.status.workspaceId)
            let workspaceSelection = ViewAddress.Place.workspace(machineId: address.machine, id: workspace)
            #expect(workWindow.store.projection.liveSessions(for: workspaceSelection) == [address])
            let strip = WorkSessionHeader(presence: first.status, viewers: first.viewers,
                machine: nil, open: { _ in })
            let options = try strip.inspect().find(ViewType.Menu.self)
            _ = try options.find(text: "Sized by desktop-view-8 · 1 view")
            #expect(throws: (any Error).self) { try strip.inspect().find(text: "Available") }
            let transient = ServerError(code: "unavailable", failure: .sentence("Attachment is temporarily unavailable"), data: .null)
            await fixture.failAttachments([transient])
            let attachment = try #require(try await workWindow.store.attachment(for: address))
            #expect(attachment.argv.first == "/bin/sh")
            #expect(workWindow.notices.current == nil)
            await fixture.failAttachments([transient, transient])
            await #expect(throws: transient) { _ = try await workWindow.store.attachment(for: address) }

            try await workWindow.store.openViewer(.ghostty, for: address)
            try await workWindow.store.openViewer(.rex, for: address)
            let launches = await fixture.viewerLaunches
            #expect(launches.map(\.viewer) == [.ghostty, .rex])
            #expect(launches.allSatisfy { $0.session == address.id && $0.machine == address.machine })
            let updated = try #require(try await stream.next())
            let updatedStrip = WorkSessionHeader(presence: updated.status, viewers: updated.viewers,
                machine: nil, open: { _ in })
            _ = try updatedStrip.inspect().find(ViewType.Menu.self).find(text: "Sized by desktop-view-8 · 3 views")
            await fixture.disconnect(address.machine)
            try await awaitWorkChange { !workWindow.store.isLive(address.machine) }
            #expect(workWindow.store.projection.liveSessions(for: .work(work)).count == 1)
            #expect(workWindow.store.projection.liveSessions(for: workspaceSelection).isEmpty)
            await #expect(throws: (any Error).self) { try await workWindow.store.openViewer(.herdr, for: address) }
        }
    }

    @Test func onlyClosedAndLiveSessionsAreWakeableButUnknownIsNot() throws {
        func status(_ state: String) throws -> SessionStatus {
            try JSONDecoder().decode(SessionStatus.self, from: Data(
                #"{"id":"s","title":"t","state":"\#(state)","availability":null,"workspace_id":null}"#.utf8))
        }
        #expect(try WorkTreeProjection.isWakeable(status("closed")))
        #expect(try WorkTreeProjection.isWakeable(status("detached")))
        #expect(try !WorkTreeProjection.isWakeable(status("unknown")))
    }

    @Test(.timeLimit(.minutes(1)))
    func openingTheTerminalOfAParkedSessionReachesTheMachine() async throws {
        try await withLiveFixture { workWindow, fixture in
            let snapshot = await fixture.snapshot()
            let laptop = try #require(snapshot.machines.first { $0.value.name == "Laptop" }?.key)
            let state = try #require(snapshot.machines[laptop]?.state)
            let id = try #require(state.works.first?.sessions.first?.id)
            let address = WorkTreeProjection.SessionAddress(machine: laptop, id: id)
            var fields = try #require(
                try JSONSerialization.jsonObject(with: JSONEncoder().encode(state)) as? [String: Any])
            var works = try #require(fields["works"] as? [[String: Any]])
            var sessions = try #require(works[0]["sessions"] as? [[String: Any]])
            sessions[0]["state"] = "closed"
            works[0]["sessions"] = sessions
            fields["works"] = works
            let parked = try JSONDecoder().decode(
                MachineState.self, from: JSONSerialization.data(withJSONObject: fields))
            await fixture.publishState(.live(value: parked), to: laptop)
            try await awaitWorkChange { workWindow.store.projection.sessionStatus(at: address)?.value.state == .closed }

            #expect(!workWindow.store.projection.hasLiveSession(address))
            let calls = await fixture.attachmentCalls
            #expect(try await workWindow.store.attachment(for: address) != nil)
            #expect(await fixture.attachmentCalls == calls + 1)
            try await workWindow.store.openViewer(.herdr, for: address)
            #expect(await fixture.viewerLaunches.last?.1 == id)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func chatModeLeavesTheTerminalUnattachedAndRetainsItAcrossToggles() async throws {
        try await withLiveFixture { workWindow, fixture in
            let work = try #require(workWindow.store.projection.waiting.first?.work)
            let address = try #require(workWindow.store.projection.chatSessions(for: .work(work)).first {
                workWindow.store.machineName($0.machine) == "Laptop"
            })
            let deck = workWindow.deck
            _ = deck.panes(for: .work(work), sessions: [address])
            let key = try #require(deck.presentation(for: address, reading: nil, in: workWindow.store.projection)).key
            let transcript = await deck.transcripts.open(key, query: deck.query)
            var readings = await workWindow.store.observeSession(address).makeAsyncIterator()
            let reading = try #require(try await readings.next())
            let initial = try #require(deck.presentation(for: address, reading: reading, in: workWindow.store.projection))

            #expect(initial.canOpenTerminal)
            #expect(initial.ownsChatComposer)
            #expect(!initial.showsTerminal)
            let calls = await fixture.attachmentCalls
            #expect(try await deck.attachment(for: address, from: workWindow.store) == nil)
            #expect(await fixture.attachmentCalls == calls)

            deck.setMode(.tui, for: address, model: transcript.model)
            let terminal = try #require(deck.presentation(for: address, reading: reading, in: workWindow.store.projection))
            #expect(terminal.showsTerminal)
            #expect(!terminal.ownsChatComposer)
            let attachment = try #require(try await deck.attachment(for: address, from: workWindow.store))
            #expect(await fixture.attachmentCalls == calls + 1)

            deck.setMode(.chat, for: address, model: transcript.model)
            #expect(deck.presentation(for: address, reading: reading, in: workWindow.store.projection)?.transcript === transcript)
            #expect(try await deck.attachment(for: address, from: workWindow.store) == nil)
            deck.setMode(.tui, for: address, model: transcript.model)
            #expect(try await deck.attachment(for: address, from: workWindow.store)?.argv == attachment.argv)
            #expect(await fixture.attachmentCalls == calls + 1)

            let item = try #require(workWindow.store.projection.waiting.first)
            guard case .stop(let stop) = item else {
                Issue.record("Expected a waiting checkpoint")
                return
            }
            workWindow.navigate(to: .init(place: .work(work)))
            let host = NSHostingView(rootView: WorkWindowView(window: workWindow))
            let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 1100, height: 720),
                                  styleMask: .titled, backing: .buffered, defer: false)
            window.contentView = host
            defer { window.resignKey(); window.contentView = nil }
            window.makeKey()
            NSApp.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
            window.layoutIfNeeded()
            workWindow.focusCheckpoint(stop)
            try await awaitWorkChange { deck.mode(for: address) == .chat }
            #expect(workWindow.selectedWaitingItem == .stop(stop.id))
            #expect(workWindow.restoringVisit.focus == .checkpoint)
            #expect(deck.existingPanes(for: .work(work))?.open.count == 1)
            let first = try #require(stop.checkpoint.options.first)
            try await eventually("the checkpoint dock takes keyboard focus", timeout: .seconds(5), showing: {
                "key=\(window.isKeyWindow), responder=\(String(describing: window.firstResponder)), question=\(host.axElement(stop.checkpoint.question) != nil)"
            }) {
                window.layoutIfNeeded()
                host.displayIfNeeded()
                return window.firstResponder !== window && !(window.firstResponder is NSTextView)
                    && host.axElement(stop.checkpoint.question) != nil
            }
            window.sendEvent(try terminalKeyEvent("1", 18, windowNumber: window.windowNumber))
            try await awaitWorkChange { workWindow.store.checkpointReply(for: stop)?.sentence != nil }
            #expect(await fixture.checkpointWrites == [
                .init(runStepId: stop.id.runStepId, generation: stop.id.generation, value: first.value, reason: nil),
            ])
        }
    }

    @Test(arguments: [false, true])
    func workPageNamesTheInterruptedSessionAndSeparatesTheFailure(failed: Bool) async throws {
        try await withLiveFixture(query: RegistryQuery()) { workWindow, fixture in
            let studio = try #require(workWindow.store.machines.first { $0.value.name == "Studio Mac" }?.key)
            let address = WorkTreeProjection.SessionAddress(machine: studio, id: "session_work_fixture")
            let selection = ViewAddress.Place.session(machineId: studio, id: address.id)
            workWindow.navigate(to: .init(place: selection))
            let (window, host) = CompanionFixture.mount(WorkPage(window: workWindow, selection: selection), width: 1100)
            defer { window.contentView = nil }
            try await eventually("session feed opens") {
                window.layoutIfNeeded()
                return await fixture.hasSessionFeed(address.id, on: studio)
            }
            let error = failed ? RegistryQueryError(machine: "transport: stream reset") : nil
            await fixture.finishSessionFeed(address.id, on: studio, throwing: error)
            let sentence = failed ? "Session “Fixture Work 4” unavailable" : "Session “Fixture Work 4” feed closed"
            try await host.waitForAX(sentence)
            if failed { try await host.waitForAX("transport: stream reset") }
        }
    }

    @Test func workPageRetryReopensAFailedSessionFeed() async throws {
        try await withLiveFixture(query: RegistryQuery()) { workWindow, fixture in
            let studio = try #require(workWindow.store.machines.first { $0.value.name == "Studio Mac" }?.key)
            let address = WorkTreeProjection.SessionAddress(machine: studio, id: "session_work_fixture")
            let work = try #require(workWindow.store.projection.work(for: address))
            let local = await fixture.localMachine()
            let session = try #require(await fixture.snapshot().machines[local]?.state?.unboundSessions.first)
            let other = WorkTreeProjection.SessionAddress(machine: local, id: session.id)
            try await fixture.bindSession(other.id, on: local, to: work)
            let selection = ViewAddress.Place.work(work)
            try await awaitWorkChange { workWindow.store.projection.chatSessions(for: selection).contains(other) }
            workWindow.navigate(to: .init(place: selection))
            let panes = try #require(workWindow.deck.panes(for: selection, sessions: [address, other]))
            panes.openBeside(other, from: address)
            let generation = workWindow.store.observationGeneration
            let (window, host) = CompanionFixture.mount(WorkPage(window: workWindow, selection: selection), width: 1440)
            defer { window.contentView = nil }
            try await eventually("both session feeds open") {
                window.layoutIfNeeded()
                return await fixture.sessionFeedOpens == [address: 1, other: 1]
            }
            let sentence = "Session “Fixture Work 4” unavailable"
            await fixture.finishSessionFeed(address.id, on: studio, throwing: RegistryQueryError(machine: "transport: stream reset"))
            try await host.waitForAX(sentence)
            try await host.pressAX("Retry")
            try await eventually("Retry reopens the feed and clears the failure") {
                window.layoutIfNeeded()
                host.displayIfNeeded()
                guard host.axElement(sentence) == nil else { return false }
                return await fixture.hasSessionFeed(address.id, on: studio)
            }
            await fixture.finishSessionFeed(address.id, on: studio, throwing: RegistryQueryError(machine: "transport: disconnected"))
            try await host.waitForAX("transport: disconnected")
            #expect(await fixture.sessionFeedOpens == [address: 2, other: 1])
            #expect(workWindow.store.observationGeneration == generation)
        }
    }

    enum SessionLocation: CaseIterable {
        case sameWorkspace, siblingWorkspace, noWorkspace
    }

    @Test(arguments: SessionLocation.allCases)
    func workspacePageWatchesOnlyMountedSessions(location: SessionLocation) async throws {
        try await withLiveFixture(query: RegistryQuery()) { workWindow, fixture in
            let laptop = await fixture.localMachine()
            let state = try #require(workWindow.store.machines[laptop]?.state)
            let work = try #require(state.works.first)
            let workspace = try #require(work.workspaces.first)
            let sibling = try #require(state.unboundWorkspaces.first)
            let selection = ViewAddress.Place.workspace(machineId: laptop, id: workspace.id)
            let own = try #require(workWindow.store.projection.chatSessions(for: selection).first)
            let session = try #require(state.unboundSessions.first)
            let other = WorkTreeProjection.SessionAddress(machine: laptop, id: session.id)

            switch location {
            case .sameWorkspace:
                try await fixture.setSessionWorkspace(workspace.id, for: other.id, on: laptop)
            case .siblingWorkspace:
                try await fixture.reportWorkspace(sibling, on: laptop, for: work.workId)
                try await fixture.setSessionWorkspace(sibling.id, for: other.id, on: laptop)
            case .noWorkspace:
                break
            }
            try await fixture.bindSession(other.id, on: laptop, to: work.workId)
            try await awaitWorkChange { workWindow.store.projection.work(for: other) == work.workId }
            let expected = location == .sameWorkspace ? [own, other] : [own]
            #expect(workWindow.store.projection.chatSessions(for: selection) == expected)
            #expect(workWindow.store.projection.liveSessions(for: selection) == expected)

            workWindow.navigate(to: .init(place: selection))
            let (window, host) = CompanionFixture.mount(WorkPage(window: workWindow, selection: selection), width: 1440)
            defer { window.contentView = nil }
            try await eventually("only the primary Session mounts") {
                window.layoutIfNeeded()
                guard workWindow.deck.existingPanes(for: selection)?.open == [own] else { return false }
                return await fixture.hasSessionFeed(own.id, on: laptop)
            }
            #expect(await fixture.sessionFeedOpens == [own: 1])

            let sentence = "Session “Record one Run” unavailable"
            await fixture.finishSessionFeed(own.id, on: laptop, throwing: RegistryQueryError("transport: disconnected"))
            try await host.waitForAX(sentence)
            try await host.waitForAX("Retry")
            #expect(host.axElement("Session “\(session.title)” feed closed") == nil)
            #expect(host.axElement("Session “\(session.title)” unavailable") == nil)
            let showsSwitcher = host.axElement("Switch conversation") != nil
            #expect(showsSwitcher == (location == .sameWorkspace))

            try await host.pressAX("Retry")
            try await eventually("retry reopens only the mounted feed") {
                window.layoutIfNeeded()
                host.displayIfNeeded()
                guard host.axElement(sentence) == nil else { return false }
                return await fixture.hasSessionFeed(own.id, on: laptop)
            }
            #expect(await fixture.sessionFeedOpens == [own: 2])

            guard location == .sameWorkspace else { return }
            let panes = try #require(workWindow.deck.existingPanes(for: selection))
            panes.openBeside(other, from: own)
            try await eventually("opening beside starts the second feed") {
                window.layoutIfNeeded()
                return await fixture.hasSessionFeed(other.id, on: laptop)
            }
            #expect(await fixture.sessionFeedOpens == [own: 2, other: 1])
            try await fixture.setSessionWorkspace(sibling.id, for: other.id, on: laptop)
            try await eventually("the moved Session leaves both the pane and switcher") {
                window.layoutIfNeeded()
                host.displayIfNeeded()
                guard panes.open == [own], host.axElement("Switch conversation") == nil else { return false }
                return await !fixture.hasSessionFeed(other.id, on: laptop)
            }
            #expect(host.axElement("Session “\(session.title)” feed closed") == nil)
            #expect(await fixture.hasSessionFeed(own.id, on: laptop))
        }
    }

    @Test func revisitingAWorkspaceKeepsTheSelectedConversationWithoutOpeningThePrimary() async throws {
        try await withLiveFixture(query: RegistryQuery()) { workWindow, fixture in
            let laptop = await fixture.localMachine()
            let state = try #require(workWindow.store.machines[laptop]?.state)
            let workspace = try #require(state.works.first?.workspaces.first)
            let selection = ViewAddress.Place.workspace(machineId: laptop, id: workspace.id)
            let session = try #require(state.unboundSessions.first)
            let selected = WorkTreeProjection.SessionAddress(machine: laptop, id: session.id)
            try await fixture.setSessionWorkspace(workspace.id, for: session.id, on: laptop)
            try await awaitWorkChange { workWindow.store.projection.chatSessions(for: selection).contains(selected) }
            let members = workWindow.store.projection.chatSessions(for: selection)
            let panes = try #require(workWindow.deck.panes(for: selection, sessions: members))
            panes.show(selected)

            workWindow.navigate(to: .init(place: selection))
            let (window, _) = CompanionFixture.mount(WorkPage(window: workWindow, selection: selection), width: 1440)
            defer { window.contentView = nil }
            try await eventually("the retained conversation mounts") {
                window.layoutIfNeeded()
                return await fixture.hasSessionFeed(selected.id, on: laptop)
            }
            #expect(panes.focused == selected)
            #expect(await fixture.sessionFeedOpens == [selected: 1])
        }
    }

    @Test func briefKeepsCleanAndFailedFeedsDistinctEvenWithMatchingTitles() async throws {
        try await withFixture { window, _ in
            var retries = 0
            let notices = [
                SessionNotice(id: .init(machine: "a", id: "raw"), title: " Review ", reason: .closed) { retries += 1 },
                SessionNotice(id: .init(machine: "b", id: "raw"), title: "Review", reason: .failed(.machine("rpc: EOF"))) { retries += 1 },
            ]
            let brief = WorkDetailView(window: window, selection: window.canvas, sessionNotices: notices)
            let callouts = try brief.inspect().findAll(InlineCallout<Button<Text>?>.self).map { try $0.actualView() }
            try #require(callouts.map(\.sentence) == ["Session “Review” feed closed", "Session “Review” unavailable"])
            #expect(callouts.map(\.tone) == [.neutral, .failure])
            #expect(callouts.map(\.machine) == [nil, "rpc: EOF"])
            #expect(callouts.allSatisfy { $0.detail == nil })
            #expect(callouts[0].actions == nil)
            try callouts[1].inspect().find(button: "Retry").tap()
            #expect(retries == 1)
            let blank = SessionNotice(id: notices[0].id, title: " \n", reason: .closed) { retries += 1 }
            #expect(blank.callout.sentence == "Session feed closed")
        }
    }

    @Test func paneNoticesCarryToneAndMachineText() {
        let error = "transport: access denied\n  (exit 1)"
        let viewer = PaneNotice.openViewerFailed(.sentence("Install Ghostty.", machine: error)).callout
        #expect(viewer.sentence == "Could not open viewer" && viewer.tone == .failure)
        #expect(viewer.detail == "Install Ghostty.")
        #expect(viewer.machine == error)

        let notes = PaneNotice.insertNotesFailed(.machine(error)).callout
        #expect(notes.sentence == "Could not insert notes" && notes.tone == .failure)
        #expect(notes.detail == nil && notes.machine == error)

        let waiting = PaneNotice.waitForTerminal.callout
        #expect(waiting.sentence == "Wait for the terminal to open before inserting notes.")
        #expect(waiting.tone == .neutral && waiting.detail == nil && waiting.machine == nil)
    }

    @Test func workPageReservesTheComposerForChatBeforeItsTranscriptOpens() async throws {
        try await withFixture { workWindow, fixture in
            let work = try #require(await fixture.snapshot().machines.values.first { $0.name == "Studio Mac" }?.state?.works.first?.workId)
            let selection = ViewAddress.Place.work(work)
            let sessions = workWindow.store.projection.chatSessions(for: selection)
            let address = try #require(sessions.first)
            let deck = workWindow.deck
            let page = WorkPage(window: workWindow, selection: selection)

            #expect(deck.existingPanes(for: selection) == nil)
            #expect(deck.presentation(for: address, reading: nil, in: workWindow.store.projection)?.transcript == nil)
            #expect(throws: (any Error).self) { try page.inspect().find(WorkSessionComposerView.self) }

            let workspace = try #require(deck.panes(for: selection, sessions: sessions))
            #expect(throws: (any Error).self) { try page.inspect().find(WorkSessionComposerView.self) }
            #expect(workspace.open.count == 1)
            #expect(await fixture.callCount == 0)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func retainedPromptStaysInItsPane() async throws {
        let query = RegistryQuery(serve: { read in
            guard case .sessionTranscript(let id, _, _, _) = read else { throw RegistryQueryError("No fixture for \(read)") }
            return ReadOutput(#"""
                {"session_id":"\#(id)","session":{"interactive":true,"title":"Review","skill":null,
                "ended_at":null,"agent":null,"model_switch":null},"conversation":null}
                """#)
        })
        try await withLiveFixture(query: query) { workWindow, fixture in
            let studio = try #require(workWindow.store.machines.first { $0.value.name == "Studio Mac" }?.key)
            let address = WorkTreeProjection.SessionAddress(machine: studio, id: "session_work_fixture")
            let work = try #require(workWindow.store.projection.work(for: address))
            let reply = try #require(workWindow.store.projection.waiting.first?.work)
            let selection = ViewAddress.Place.work(work)
            let deck = workWindow.deck
            let key = try #require(deck.presentation(for: address, reading: nil, in: workWindow.store.projection)).key
            let transcript = await deck.transcripts.open(key, query: query)
            // The offscreen window is covered. Keep a drawable host so the
            // transcript projects its fresh reading into the shared model.
            let transcriptHost = UUID()
            transcript.activate(transcriptHost, as: .init(window: deck.windowID, showing: .terminal, visible: true), remote: true)
            defer { transcript.deactivate(transcriptHost) }
            try await awaitWorkChange { transcript.model.lastReadSucceeded }
            let status = ProgramStatusSurface()
            defer { status.close() }
            let prompt = ProgramStatusReport(state: .blocked, id: nil, kind: .question, progress: nil,
                                             app: nil, title: nil, msg: "**Approve** this command?")
            _ = deck.panes(for: selection, sessions: [address])
            deck.trackProgramStatus(status, for: address)
            #expect(work != reply)
            status.receive(.report(prompt), incarnation: status.incarnation)

            NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
            let host = NSHostingView(rootView: WorkWindowView(window: workWindow))
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1100, height: 720),
                                  styleMask: .borderless, backing: .buffered, defer: false)
            window.contentView = host
            defer { window.contentView = nil }

            workWindow.navigate(to: .init(place: selection), focus: .terminal(address))
            try await eventually("Chat shows the retained terminal prompt", timeout: .seconds(5), showing: {
                "blocked text: \(deck.waitingInTerminal(for: address) ?? "none"), fresh transcript: \(transcript.model.lastReadSucceeded)"
            }) {
                window.layoutIfNeeded()
                host.displayIfNeeded()
                return host.axElement("Waiting in terminal") != nil && host.axElement("Question · **Approve** this command?") != nil
            }
            #expect(workWindow.store.projection.waitingItems(for: work).isEmpty)
            workWindow.navigate(to: .init(place: .work(reply)))
            try await awaitWorkChange { deck.existingPanes(for: .work(reply)) != nil }
            workWindow.step(.back)
            #expect(workWindow.restoringVisit.focus == .terminal(address))
            try await eventually("history returns to Chat", timeout: .seconds(5)) {
                window.layoutIfNeeded()
                return host.axElement("Waiting in terminal") != nil
            }
            #expect(WorkAction.nextWaiting.perform(workWindow))
            #expect(workWindow.canvas == .work(reply))
            #expect(deck.mode(for: address) == .chat)
            #expect(await fixture.attachmentCalls == 0)
        }
    }

    @Test func routingAndSpendRetryIndependently() async throws {
        try await withFixture { window, transport in
            let view = try await failedRouting(window, transport)
            let (panel, host) = CompanionFixture.mount(view)
            defer { panel.contentView = nil }
            try await host.pressAX("Settings & Routing")
            try await host.waitForAX("Routing unavailable")
            try await host.waitForAX("Check the routing file.")
            try await host.expectMachineError("yaml: line 8: invalid key")
            try await host.waitForAX("Spend unavailable")
            try await host.expectMachineError("sqlite: database is locked (5)")

            await transport.fail(.routing, with: nil)
            await transport.fail(.usage, with: nil)
            try await host.pressAX("Retry")
            try await host.waitForAX("Edit implement routing")
            #expect(host.axElement("Routing unavailable") == nil)
            #expect(host.axElement("Spend unavailable") != nil)
            try await host.pressAX("Retry")
            try await host.waitForAX("Top 10 Work items by spend")
            #expect(host.axElement("Spend unavailable") == nil)
            #expect(host.axElement("Edit implement routing") != nil)
            #expect(await transport.callCount == 4)
        }
    }

    enum TerminalLoss { case relayExit, statusLoss, takeOver, ended(ServerConnectionReading.Close?) }

    @Test(arguments: [TerminalLoss.relayExit, .statusLoss, .takeOver, .ended(nil), .ended(.replaced), .ended(.retired)])
    func sessionTerminalPostConnectReattach(loss: TerminalLoss) async throws {
        _ = NSApplication.shared
        GhosttyManager.shared.initialize()
        try await WorkWindowSnapshotFixture.use(stage: .live) { fixture in
            let page = try #require(fixture.page)
            await fixture.seedTranscripts(in: page)
            let transport = try #require(page.store.transport as? WorkFixtureTransport)
            let deck = page.deck
            let address = try #require(deck.existingPanes(for: page.canvas)?.focused)
            let terminal = TerminalIdentity.session(address.id, machineId: address.machine)
            await transport.setSessionScript(fixture.relayScript("retained"))
            deck.setMode(.tui, for: address, model: nil)
            let view = deck.surfaces.view(for: terminal)
            let (window, _) = CompanionFixture.mount(WorkPage(window: page, selection: page.canvas), width: 1120)
            defer { window.contentView = nil; deck.surfaces.release(terminal) }

            let relay = try await fixture.connectRelay(to: view, showing: "retained", layout: window.layoutIfNeeded)
            defer { withExtendedLifetime(relay) {} }
            let calls = await transport.attachmentCalls
            switch loss {
            case .ended(let reason):
                try relay.publish(generation: 2, state: .ended, message: "Terminal closed", close: reason)
                try await waitForTerminal(view) { view.connectionReading.state == .ended }
                #expect(!view.childExited)
                #expect(!view.retryConnection.isHidden && view.retryConnection.title == "Reattach")
                try fixture.exitRelay()
                try await waitForTerminal(view) { view.childExited }
                #expect(view.connectionReading.close == reason)
                #expect(view.connectionLabel.stringValue == "Terminal closed")
            case .relayExit:
                try fixture.exitRelay()
                try await waitForTerminal(view) { view.childExited }
                #expect(view.connectionLabel.stringValue == "Terminal disconnected.")
                let state = try #require(page.store.machines[address.machine]?.state)
                await transport.disconnect(address.machine)
                try await eventually("A cached Machine keeps its terminal without offering Reattach") {
                    window.layoutIfNeeded()
                    return !page.store.isLive(address.machine) && view.retryConnection.isHidden
                }
                #expect(terminalViewport(view).contains("retained"))
                await transport.publishState(.live(value: state), to: address.machine)
            case .takeOver:
                let refusal = try takeOverReading()
                try relay.publish(generation: 2, state: .unavailable, nativeReady: false,
                                  message: refusal.message, takeOverCost: refusal.takeOverCost)
                try await waitForTerminal(view) { view.connectionReading.state == .unavailable }
                #expect(view.connectionLabel.stringValue == refusal.message)
                #expect(!view.retryConnection.isHidden && view.retryConnection.title == "Take over…")
                #expect(!view.connectionAcceptsInput)
                #expect(try relay.pendingAction() == nil)
                try fixture.exitRelay()
                try await waitForTerminal(view) { view.childExited }
            case .statusLoss:
                try relay.publish(generation: 2, state: .unavailable, nativeReady: false)
                try await waitForTerminal(view) { view.connectionReading.state == .unavailable }
                #expect(!view.retryConnection.isHidden && view.retryConnection.title == "Retry connection")
                view.retryConnection.performClick(nil)
                #expect(try relay.action()["kind"] as? String == "retry")
                try #require(shutdown(relay.fd, SHUT_RDWR) == 0)
                try await waitForTerminal(view) {
                    view.connectionLabel.stringValue == "Connection status unavailable. Input paused."
                }
                #expect(!view.childExited)
            }
            try await eventually("The disconnected Session offers Reattach") {
                window.layoutIfNeeded()
                return !view.retryConnection.isHidden && view.retryConnection.title == "Reattach"
            }
            #expect(!view.connectionBar.isHidden && !view.connectionAcceptsInput)
            #expect(terminalViewport(view).contains("retained"))
            await transport.setSessionScript(fixture.relayScript("fresh"))
            view.retryConnection.performClick(nil)
            let fresh = deck.surfaces.view(for: terminal)
            let replacement = try await fixture.connectRelay(to: fresh, showing: "fresh", layout: window.layoutIfNeeded)
            #expect(view.surface == nil && fresh !== view)
            #expect(await transport.attachmentCalls == calls + 1)

            try replacement.publish(generation: 2, state: .ended, close: .finished)
            try await waitForTerminal(fresh) { fresh.connectionReading.state == .ended }
            #expect(fresh.retryConnection.isHidden)
            try fixture.exitRelay()
            try await waitForTerminal(fresh) { fresh.childExited }
            window.layoutIfNeeded()
            #expect(!fresh.connectionBar.isHidden && fresh.connectionBar.frame.height > 0)
            #expect(fresh.connectionLabel.stringValue == "Session ended.")
            #expect(fresh.retryConnection.isHidden)
            fresh.selectAll(nil)
            #expect(fresh.selectionForFind?.contains("fresh") == true)
        }
    }

    @Test func sessionTerminalFailureOffersReattach() async throws {
        try await withLiveFixture(query: RegistryQuery()) { window, transport in
            let first = "relay: dial tcp: refused"
            let second = "relay: permission denied"
            let page = try await failedSessionTerminal(window, transport, message: first)
            let comments = try #require(window.reviewComments(for: page.selection))
            comments.syncPage(path: "review.html", buildID: "1", state: .null, items: ["Check retry"])
            let (panel, host) = CompanionFixture.mount(page, width: 640, height: 620)
            defer { panel.contentView = nil }

            try await host.waitForAX("Terminal unavailable")
            try await host.expectMachineError(first)
            try await host.waitForAX("Pane options")
            let insert = try await host.waitForAX("Insert")
            #expect(insert.value(forKey: "accessibilityEnabled") as? Bool == false)
            #expect(insert.value(forKey: "accessibilityHelp") as? String == "Reattach the terminal before inserting notes")
            #expect(await transport.attachmentCalls == 1)

            // A native startup failure leaves a cached attachment behind.
            let address = try #require(window.deck.existingPanes(for: page.selection)?.focused)
            _ = try #require(try await window.deck.attachment(for: address, from: window.store))
            await transport.failAttachments([ServerError(code: "internal", failure: .machine(second), data: .null)])
            try await host.pressAX("Reattach")
            try await host.expectMachineError(second)
            #expect(host.axElement(first) == nil)
            #expect(host.axElement("Reattach") != nil)
            #expect(await transport.attachmentCalls == 3)

            try await host.pressAX("Chat")
            try await eventually("Chat replaces the failed terminal") {
                panel.layoutIfNeeded()
                return host.axElement("Terminal unavailable") == nil && host.axElement("TUI") != nil
            }
            #expect(comments.items.count == 1)
        }
    }

    @Test func workflowAndShellSeparateDiagnostics() async throws {
        try await withLiveFixture { window, transport in
            let panes = try await failedWorkflowAndShell(window, transport)
            let (panel, host) = CompanionFixture.mount(panes)
            defer { panel.contentView = nil }
            try await host.waitForAX("Workflow unavailable")
            try await host.waitForAX("Check the connection.")
            try await host.expectMachineError("rpc: stream reset")
            try await host.waitForAX("Retry")
            try await host.waitForAX("Shell unavailable")
            try await host.waitForAX("Check the workspace path.")
            try await host.expectMachineError("chdir /src/fixture: ENOENT")
            try await host.waitForAX("Reattach")
        }
    }

    @Test func routingSheetDistinguishesPinsFromPreferencesAtTheSelectedScope() async throws {
        try await withFixture { window, transport in
            let task = try #require(window.store.projection.catalog(matching: "record-run").last?.id)
            let root = try #require(window.store.projection.ancestors(of: task).last)
            let routes = try await transport.routing(for: task)
            let preferred = try #require(routes["implement"])
            let sheet = WorkRoutingEditSheet(window: window, scope: task, skill: "implement", route: preferred) {}
            _ = try sheet.inspect().find(text: "Runs codex:sol, then pi.")
            _ = try sheet.inspect().find(button: "Save Preference")
            _ = try sheet.inspect().find(button: "Inherit")

            let ladder = try #require(routes["concept-review"])
            let shared = WorkRoutingEditSheet(window: window, scope: task, skill: "concept-review", route: ladder) {}
            _ = try shared.inspect().find(text: "Runs claude, then claude:opus, then claude:sonnet, then claude:haiku. Pinned by .lf/config.yaml.")

            let pin = AgentOrder(order: ["pi"], pinned: true)
            let cases: [(WorkId, ConfigLayerSource?, String, Bool)] = [
                (task, .workSetting(workId: task), "Runs pi. Pinned by Record one Run.", true),
                (root.id, .personalRoot, "Runs pi. Pinned by My Work.", true),
                (task, .personalRoot, "Runs pi. Pinned by My Work.", false),
                (task, .localWorkSetting(workId: task), "Runs pi. Pinned by Record one Run (local).", false),
                (task, nil, "Runs pi. Pinned.", false),
            ]
            for (scope, source, outcome, replaces) in cases {
                let pinned = WorkRoutingEditSheet(window: window, scope: scope, skill: "implement",
                                                  route: .resolved(agentOrder: pin, source: source)) {}
                let content = try pinned.inspect()
                _ = try content.find(text: outcome)
                _ = try content.find(text: replaces ? "Saving replaces the pin here with a preference."
                                                    : "A preference here waits behind that pin.")
            }
        }
    }

    @Test func routingUsesPositionalProvenanceAndRendersProducerSpend() async throws {
        try await withFixture { workWindow, _ in
            let task = try #require(workWindow.store.projection.catalog(matching: "record-run").last?.id)
            let ancestors = workWindow.store.projection.ancestors(of: task)
            let root = try #require(ancestors.last)
            let transport = workWindow.store.transport
            let inherited = try await transport.setting("skill.implement.agent", in: task)
            #expect(inherited.layers[1].source == .workSetting(workId: task))
            #expect(inherited.layers[1].value == .cleared)
            let layers = try WorkRoutingLayers(window: workWindow, route: inherited).inspect()
            _ = try layers.find(text: "Cleared · inherits")
            _ = try layers.find(text: "Studio personal")
            _ = try layers.find(text: ".lf/config.yaml")
            _ = try layers.find(text: "Read-only")

            let initial = try await transport.routing(for: task)
            let router = WorkRoutingMatrixView(window: workWindow, work: task)
            _ = try router.inspect().find(text: "Settings & Routing")
            #expect(throws: (any Error).self) { try router.inspect().find(button: "Scope · Record one Run") }
            let missingUsage = try await transport.usage(for: task)
            #expect(missingUsage == nil)
            let teamTable = WorkRoutingTable(window: workWindow, routes: initial, usage: missingUsage, edit: { _ in })
            let unpriced = try teamTable.inspect()
            _ = try unpriced.find(text: "Then")
            _ = try unpriced.find(text: "Studio personal")
            _ = try unpriced.find(text: "pi")
            _ = try unpriced.find(text: "claude:opus, claude:sonnet, claude:haiku")
            #expect(throws: (any Error).self) { try unpriced.find(text: "Pinned") }
            _ = try unpriced.find(text: ".lf/config.yaml")
            _ = try unpriced.find(text: "Not selected")
            _ = try unpriced.find(text: "Invalid")
            _ = try unpriced.find(text: "invalid agent: unknown")
            _ = try unpriced.find(text: "Total spend · —")

            let usage = try await transport.usage(for: root.id)
            try await transport.preferAgent("codex:personal", for: "review", in: root.id)
            let routes = try await transport.routing(for: root.id)
            var edited: String?
            let table = WorkRoutingTable(window: workWindow, routes: routes, usage: usage, edit: { edited = $0 })
            let content = try table.inspect()
            _ = try content.find(text: "My Work")
            _ = try content.find(text: "research")
            #expect(throws: (any Error).self) { try content.find(viewWithAccessibilityLabel: "Edit research routing") }
            _ = try content.find(text: "Top 10 Work items by spend")
            _ = try content.find(text: "Average per Work · \(6.0.formatted(.currency(code: "USD"))) · 2 of 3 priced")
            _ = try content.find(text: 12_400.formatted())
            _ = try content.find(text: 0.75.formatted(.percent))
            _ = try content.find(viewWithAccessibilityLabel: "2 fallbacks")
            _ = try content.find(viewWithAccessibilityLabel: "— fallbacks")
            _ = try content.find(viewWithAccessibilityLabel: "Spend: —")
            _ = try content.find(viewWithAccessibilityLabel: "Share of spend: —")
            try content.find(viewWithAccessibilityLabel: "Edit implement routing").button().tap()
            #expect(edited == "implement")
            try content.find(button: "Fixture Work 4").tap()
            let secondTask = try #require(usage?.topWorks.last?.workId)
            #expect(workWindow.canvas == .work(secondTask))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func workspaceActionsFollowTheReportedCheckoutAndHideUnsupportedCommands() async throws {
        try await withLiveFixture { workWindow, fixture in
            let unbound = try #require(workWindow.store.projection.unboundWorkspaces.first { $0.value.pullRequest == nil })
            let machine = unbound.machine
            let checkout = ViewAddress.Place.workspace(machineId: machine, id: unbound.value.id)
            let page = WorkDetailView(window: workWindow, selection: checkout)
            #expect(try !page.inspect().find(button: "Sync").isDisabled())
            #expect(throws: (any Error).self) { try page.inspect().find(button: "Move…") }
            let synced = try await workWindow.perform(.sync, on: checkout)
            #expect(synced.baseCommit != unbound.value.baseCommit)
            let published = try await workWindow.perform(.publish, on: checkout)
            #expect(published.pullRequest?.phase == .open)
            try await awaitWorkChange { workWindow.store.projection.workspace(checkout)?.value == published }
            #expect(throws: (any Error).self) { try page.inspect().find(button: "Land…") }
            let remote = try #require(workWindow.store.projection.unboundWorkspaces.first { $0.machine != machine })
            let other = ViewAddress.Place.workspace(machineId: remote.machine, id: remote.value.id)
            let remotePage = WorkDetailView(window: workWindow, selection: other)
            for action in ["Sync", "Publish", "Move…"] {
                #expect(throws: (any Error).self) { try remotePage.inspect().find(button: action) }
            }
            #expect(!workWindow.store.canOperateWorkspace(other))
        }
    }

    private func mountOutliner(_ workWindow: WorkWindow) -> (NSWindow, NSView) {
        NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
        let frame = NSRect(x: 0, y: 0, width: 1000, height: 800)
        let host = NSHostingView(rootView: WorkOutlinerView(window: workWindow))
        let window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = host
        window.layoutIfNeeded()
        return (window, host)
    }

    private func visibleOutlinerLabels(in root: NSView) -> [String] {
        var result: [String] = []
        func walk(_ view: NSView) {
            guard !view.isHidden else { return }
            if let field = view as? NSTextField, !field.isEditable {
                result.append(field.stringValue)
            }
            for child in view.subviews { walk(child) }
        }
        walk(root)
        return result
    }
}

extension WorkStore {
    func fixtureWindow(for id: WorkWindowID? = nil, query: RegistryQuery) -> WorkWindow {
        window(for: id, deck: WorkSessionDeckStore(query: query, transcripts: transcripts))
    }
}

@MainActor
func failedRouting(_ window: WorkWindow, _ transport: WorkFixtureTransport) async throws -> WorkRoutingMatrixView {
    let task = try #require(window.store.projection.catalog(matching: "record-run").last?.id)
    let root = try #require(window.store.projection.ancestors(of: task).last)
    await transport.fail(.routing, with: .init("Check the routing file.", machine: "yaml: line 8: invalid key"))
    await transport.fail(.usage, with: .init(machine: "sqlite: database is locked (5)"))
    return WorkRoutingMatrixView(window: window, work: root.id)
}

@MainActor
func failedSessionTerminal(_ window: WorkWindow, _ transport: WorkFixtureTransport, message: String) async throws -> WorkPage {
    let studio = try #require(window.store.machines.first { $0.value.name == "Studio Mac" }?.key)
    let address = WorkTreeProjection.SessionAddress(machine: studio, id: "session_work_fixture")
    let selection = ViewAddress.Place.session(machineId: studio, id: address.id)
    window.navigate(to: .init(place: selection))
    window.deck.setMode(.tui, for: address, model: nil)
    await transport.failAttachments([ServerError(code: "internal", failure: .machine(message), data: .null)])
    return WorkPage(window: window, selection: selection)
}

@MainActor
func failedWorkflowAndShell(_ window: WorkWindow, _ transport: WorkFixtureTransport) async throws -> some View {
    let work = try #require(window.store.projection.waiting.first?.work)
    let machine = try #require(window.checkpointTarget(for: work)?.machine)
    let checkout = try #require(window.store.projection.checkouts(for: .work(work)).first)
    let dock = WorkShellDockStore(checkout: checkout, store: window.store)
    await transport.fail(.run, with: .init("Check the connection.", machine: "rpc: stream reset"))
    await transport.fail(.shell, with: .init("Check the workspace path.", machine: "chdir /src/fixture: ENOENT"))
    return VStack(spacing: Spacing.sm) {
        WorkWorkflowView(window: window, query: CompanionFixture.query(), work: work, machine: machine)
        WorkShellDockView(window: window, dock: dock, id: dock.selected, focused: true,
                          visible: true, destinationSwitcher: nil)
    }
}

@MainActor
func withLiveFixture(
    _ fixture: WorkFixtureTransport? = nil,
    query: RegistryQuery = RegistryQueryLocal.shared,
    _ test: @MainActor (WorkWindow, WorkFixtureTransport) async throws -> Void
) async throws {
    try await withFixture(fixture, query: query) { workWindow, fixture in
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await workWindow.store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange {
                workWindow.store.localMachineId != nil && workWindow.store.machines.count == 2
                    && workWindow.store.machines.keys.allSatisfy(workWindow.store.isLive)
            }
            try await test(workWindow, fixture)
        }
    }
}

@MainActor
func withFixture(
    _ fixture: WorkFixtureTransport? = nil,
    query: RegistryQuery = RegistryQueryLocal.shared,
    _ test: @MainActor (WorkWindow, WorkFixtureTransport) async throws -> Void
) async throws {
    let fixture = try fixture ?? WorkFixtureTransport()
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    try seedWorkCache(await fixture.snapshot(), in: directory)
    let store = WorkStore(transport: fixture, directory: directory)
    let workWindow = store.fixtureWindow(query: query)
    #expect(await fixture.callCount == 0)
    try await test(workWindow, fixture)
}
