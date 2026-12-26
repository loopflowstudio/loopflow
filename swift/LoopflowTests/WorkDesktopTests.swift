import LoopflowDesign
import SwiftUI
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkDesktopTests {

    @Test func commandWClosesTheWindowWithoutChangingAttendance() async throws {
        final class CloseObserver: NSObject, NSWindowDelegate {
            var closed = false
            func windowWillClose(_ notification: Notification) { closed = true }
        }

        try await withLiveFixture { store, _ in
            let work = try #require(store.projection.waiting.first?.work)
            try #require(await store.setAttended(true, for: work)?.value == true)
            store.navigate(to: .init(place: .work(work)))
            let monitor = WorkKeyMonitor.Coordinator(store: store)
            let window = NSWindow(contentRect: .zero, styleMask: [.titled, .closable], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            let observer = CloseObserver()
            window.delegate = observer
            let close = try terminalKeyEvent("w", 13, .command, windowNumber: window.windowNumber)
            #expect(monitor.handle(close, in: window))
            #expect(observer.closed)
            #expect(store.isAttended(work))
        }
    }

    @Test func browsingAndChangingAttendanceAreIndependent() async throws {
        try await withLiveFixture { store, _ in
            let matches = store.projection.catalog(matching: "record-run")
            #expect(matches.map(\.work.title) == ["My Work", "Studio", "Delivery", "Record one Run"])
            #expect(matches.map(\.depth) == [0, 1, 2, 3])
            let task = try #require(matches.last)
            #expect(store.projection.catalog(matching: task.id.rawValue).map(\.id) == matches.map(\.id))
            #expect(store.projection.portfolioRows(.init(filter: .waiting, search: "Delivery")).map(\.id) == matches.dropFirst().map(\.id))
            let area = try #require(store.projection.ancestors(of: task.id).first)
            let row = WorkChildrenView(store: store, work: area.id, children: [task.work])
            let sidebar = WorkSidebarView(store: store)
            let (outlinerWindow, outlinerHost) = mountOutliner(store)
            defer { outlinerWindow.contentView = nil }
            try row.inspect().find(button: task.work.displayName).tap()
            #expect(store.canvas == .work(task.id))
            #expect(store.attendedWork.isEmpty)
            _ = try sidebar.inspect().find(text: "record-run")

            let taskPage = WorkDetailView(store: store, selection: .work(task.id))
            _ = try taskPage.inspect().find(text: "Land the checked head?")
            _ = try taskPage.inspect().find(text: "Stacked on delivery")
            #expect(throws: (any Error).self) { try taskPage.inspect().find(button: "Delivery") }
            guard case .runningHead(let crumbs, let title) = WorkTopBarView(store: store).location else {
                Issue.record("A Work Page should have a running head")
                return
            }
            #expect(title == "Record one Run")
            #expect(crumbs.map(\.title) == ["Portfolio", "studio", "delivery"])
            let parent = try #require(crumbs.last)
            store.navigate(to: .init(place: parent.destination))
            #expect(store.canvas == .work(area.id))
            let areaPage = WorkDetailView(store: store, selection: .work(area.id))
            _ = try areaPage.inspect().find(text: "Children")
            try areaPage.inspect().find(RexIconButton.self).button().tap()
            _ = try areaPage.inspect().find(text: "Reporting here")
            _ = try sidebar.inspect().find(text: "delivery")
            _ = try sidebar.inspect().find(text: "studio")

            try #require(await store.setAttended(true, for: task.id)?.value == true)
            #expect(store.isAttended(area.id))
            store.navigate(to: .init(place: .work(task.id)))
            #expect(store.isAttended(task.id))
            #expect(store.sidebarEntries.prefix(3).map(\.depth) == [0, 1, 2])
            #expect(store.projection.waiting.count == 1)
            let attention = try #require(store.sidebarEntries.first { $0.id == task.id }?.execution)
            #expect(attention.value.status == .waiting)
            #expect(throws: (any Error).self) { try sidebar.inspect().find(text: "Checkpoint") }
            try await outlinerHost.waitForAX("Waiting")
            try await awaitWorkChange { store.canSetAttended(task.id) && store.projection.states[task.id]?.contains { $0.value.attended } == true }
            try taskPage.inspect().find(button: "Attended").tap()
            #expect(store.canvas == .work(task.id))
            #expect(store.attendedWork == [area.id])
            _ = try sidebar.inspect().find(text: "record-run")
            #expect(store.projection.waiting.count == 1)
            _ = try sidebar.inspect().find(text: "1")
            _ = try areaPage.inspect().find(text: "record-run")
            try sidebar.inspect().find(button: "Portfolio").tap()
            #expect(store.canvas == .portfolio)
            try await outlinerHost.waitForAX(task.work.displayName)
            try await outlinerHost.waitForAX("Waiting")
            WorkAction.portfolio.perform(store)
            #expect(store.canvas == .portfolio)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func workPageShowsProofAndRefreshesOnExecutionChange() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.waiting.first?.work)
            let ancestors = store.projection.ancestors(of: work)
            let area = try #require(ancestors.first)
            try #require(await store.setAttended(true, for: area.id)?.value == true)
            try await awaitWorkChange { store.projection.states[area.id]?.contains(where: \.value.attended) == true }
            for node in ancestors {
                let page = WorkDetailView(store: store, selection: .work(node.id))
                #expect(throws: (any Error).self) {
                    try page.inspect().find(viewWithAccessibilityIdentifier: "proof-of-work")
                }
            }

            NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
            let frame = NSRect(x: 0, y: 0, width: 700, height: 800)
            let page = WorkDetailView(store: store, selection: .work(work))
            let host = NSHostingView(rootView: page)
            let window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
            window.contentView = host
            defer { window.contentView = nil }

            try await host.waitForAX("Proof-of-work receipts · 1 command")
            await fixture.setWorkProof(nil, for: work)
            let unbound = try #require(store.projection.unboundSessions.first)
            let session = ViewAddress.Place.session(machineId: unbound.machine, id: unbound.value.id)
            try await store.bind(session, to: work)
            try await awaitWorkChange { store.projection.workID(for: session) == work }
            try await host.waitForAX("No verification commands recorded")
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func portfolioAndMachineHealthFollowLiveReports() async throws {
        try await withFixture { store, fixture in
            #expect(store.projection.waiting.isEmpty)
            store.navigate(to: .init(place: .portfolio))
            #expect(store.canvas == .portfolio)
            store.preferences.expandedWork = Set(store.projection.rollups.keys)
            let outliner = WorkOutlinerView(store: store)
            let (outlinerWindow, outlinerHost) = mountOutliner(store)
            defer { outlinerWindow.contentView = nil }
            try await outlinerHost.waitForAX("record-run")
            let swiftUILabels = try outliner.inspect().findAll(ViewType.Text.self).compactMap { try? $0.string() }
            let tableLabels = visibleOutlinerLabels(in: outlinerHost)
            #expect(swiftUILabels.filter { $0 == "claude: Rate limit. Retrying at 12:25." }.count == 1)
            #expect(swiftUILabels.contains { $0.contains("Laptop · as of") && $0.contains("Studio Mac · as of") })
            #expect(!swiftUILabels.contains("—"))
            #expect(!tableLabels.contains("—"))
            let health = WorkHealthSummary(machines: store.machines)
            let disks = health.rows.filter { $0.id.kind == .diskLow }
            #expect(health.machineCount == 2)
            #expect(health.rows.filter { $0.id.kind == .cached }.count == 2)
            #expect(health.tone == .warning)
            #expect(Set(disks.map(\.machineName)) == ["Studio Mac", "Laptop"])
            #expect(disks.map(\.sentence) == ["Disk is low: 1.7 GB free.", "Disk is low: 1.7 GB free."])
            #expect(disks.allSatisfy { $0.evidence?.hasPrefix("as of ") == true })
            _ = try WorkTopBarView(store: store).inspect().find(text: "2")

            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                let studio = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
                let laptop = try #require(store.machines.first { $0.value.label == "Laptop" }?.key)
                #expect(store.projection.portfolioRows(.init(filter: .working)).isEmpty)
                try await awaitWorkChange {
                        store.machines.values.allSatisfy { $0.stateReach.isLive }
                }
                let active = store.projection.portfolioRows(.init(filter: .working)).map(\.work.title)
                #expect(active.contains("Fixture Work 4"))
                try await eventually("live state replaces cached evidence") {
                    outlinerWindow.layoutIfNeeded()
                    return visibleOutlinerLabels(in: outlinerHost).contains("Waiting")
                }
                await fixture.disconnect(studio)
                try await awaitWorkChange {
                    if case .unreachable = store.machines[studio]?.stateReach { return true }
                    return false
                }
                let studioHealth = WorkHealthSummary(machines: store.machines)
                let offline = try #require(studioHealth.rows.first { $0.id.kind == .unreachable })
                #expect(offline.machineName == "Studio Mac")
                #expect(offline.sentence == store.machineFreshness(studio))
                #expect(studioHealth.machineCount == 2)
                let laptopState = try #require(store.machines[laptop]?.state)
                await fixture.publishState(.cached(at: laptopState.observedAt, value: laptopState), to: laptop)
                try await awaitWorkChange {
                    if case .cached = store.machines[laptop]?.stateReach { return true }
                    return false
                }
                let combined = WorkHealthSummary(machines: store.machines)
                #expect(combined.machineCount == 2)
                #expect(Set(combined.rows.map(\.id.kind)) == [.diskLow, .cached, .unreachable])
                await fixture.disconnect(laptop)
                try await awaitWorkChange { !store.isLive(laptop) }
                #expect(store.projection.waiting.isEmpty)
                let work = try #require(laptopState.works.first?.workId)
                #expect(store.checkpointTarget(for: work)?.machine == laptop)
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
        try await withFixture { store, _ in
            let report = try #require(store.projection.unboundSessions.first)
            let machine = report.machine
            let session = ViewAddress.Place.session(machineId: machine, id: report.value.id)
            let task = try #require(store.projection.catalog(matching: "record-run").last?.id)
            let page = WorkDetailView(store: store, selection: session)
            #expect(throws: (any Error).self) { try page.inspect().find(button: "Bind to Work…") }
            _ = try page.inspect().find(text: "Explore the fixture")
            #expect(throws: (any Error).self) { try page.inspect().find(text: "Children") }
            await #expect(throws: (any Error).self) { try await store.bind(session, to: task) }
            store.navigate(to: .init(place: session))
            let cached = try #require(store.projection.unboundWorkspaces.first)
            let cachedWorkspace = ViewAddress.Place.workspace(machineId: cached.machine, id: cached.value.id)
            let cachedPage = WorkDetailView(store: store, selection: cachedWorkspace)
            #expect(throws: (any Error).self) { try cachedPage.inspect().find(button: "Sync") }
            await #expect(throws: (any Error).self) { try await store.perform(.sync, on: cachedWorkspace) }

            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                try await awaitWorkChange { store.canBind(session) }
                #expect(try !page.inspect().find(button: "Bind to Work…").isDisabled())
                try await store.bind(session, to: task)
                try await awaitWorkChange { store.projection.workID(for: session) == task }
                #expect(store.canvas == .work(task))
                #expect(!store.canBind(session))
                store.step(.back)
                #expect(store.canvas == session)
                #expect(throws: (any Error).self) { try page.inspect().find(button: "Bind to Work…") }
                store.step(.forward)
                let taskPage = WorkDetailView(store: store, selection: .work(task))
                _ = try taskPage.inspect().find(text: "Explore the fixture")

                let workspace = try #require(store.projection.unboundWorkspaces.first { $0.value.landing?.state == .blocked })
                let workspaceMachine = workspace.machine
                let resource = ViewAddress.Place.workspace(machineId: workspaceMachine, id: workspace.value.id)
                let workspacePage = WorkDetailView(store: store, selection: resource)
                _ = try workspacePage.inspect().find(text: workspace.value.branch)
                #expect(throws: (any Error).self) { try workspacePage.inspect().find(text: workspace.value.path) }
                #expect(!store.canBind(resource))
                #expect(throws: (any Error).self) { try workspacePage.inspect().find(button: "Bind to Work…") }

                let state = try #require(store.projection.states[task]?.first { $0.machine == machine })
                let position = WorkTreeProjection.RunPosition(machine: machine, status: try #require(state.value.primaryRun))
                await store.readRun(at: position)
                let run = try #require(store.runReading(at: position)?.value)
                #expect(run.steps.map(\.name) == ["verify", "review", "review"])
                #expect(run.steps.last?.id == run.status.currentStepId)
                #expect(run.steps[1].id != run.status.currentStepId)
                let detail = try await store.detail(for: task)
                let planning = try WorkPlanningFacets(store: store, detail: detail).inspect()
                _ = try planning.find(text: "Use the existing checkout.")
                #expect(planning.findAll(ViewType.Text.self).compactMap { try? $0.string() }.contains { $0.hasSuffix(" · —") })
            }
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func remountingRunRowReusesItsReadUntilTheRunAdvances() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.waiting.first?.work)
            let checkpoint = try #require(store.checkpointTarget(for: work))
            let machine = checkpoint.machine
            @MainActor func report() throws -> WorkTreeProjection.Report<WorkExecution> {
                try #require(store.projection.states[work]?.first { $0.machine == machine })
            }
            @MainActor @ViewBuilder
            func row(_ report: WorkTreeProjection.Report<WorkExecution>?) -> some View {
                if let report {
                    WorkRunRead(store: store, report: report) { run in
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
            try await awaitWorkChange { store.runReading(at: waiting)?.value != nil }
            #expect(await fixture.runReadCount == 1)

            host.rootView = row(nil)
            host.layoutSubtreeIfNeeded()
            host.rootView = row(before)
            host.layoutSubtreeIfNeeded()
            #expect(try host.rootView.inspect().find(text: "waiting").string() == "waiting")
            // Check the request path even if SwiftUI has yet to schedule the new row's task.
            await store.readRun(at: waiting)
            #expect(await fixture.runReadCount == 1)

            let state = try #require(store.machines[machine]?.state)
            await fixture.disconnect(machine)
            try await awaitWorkChange { !store.isLive(machine) }
            #expect(store.runReading(at: waiting)?.value?.status == waiting.status)
            await fixture.publishState(.live(value: state), to: machine)
            try await awaitWorkChange { store.isLive(machine) }
            await store.readRun(at: waiting)
            #expect(await fixture.runReadCount == 1)

            await store.answerCheckpoint("hold", at: checkpoint)
            try await awaitWorkChange {
                store.projection.states[work]?.first { $0.machine == machine }?.value.primaryRun?.state == .ended
            }
            let after = try report()
            let ended = WorkTreeProjection.RunPosition(machine: machine, status: try #require(after.value.primaryRun))
            #expect(ended.status.id == waiting.status.id)
            #expect(store.runReading(at: waiting) == nil)
            #expect(try row(after).inspect().find(text: "Not read").string() == "Not read")
            host.rootView = row(after)
            host.layoutSubtreeIfNeeded()
            try await awaitWorkChange { store.runReading(at: ended)?.value != nil }
            #expect(try host.rootView.inspect().find(text: "succeeded").string() == "succeeded")
            #expect(await fixture.runReadCount == 2)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func checkpointReceiptSurvivesNavigationAndReadsTheExactGeneration() async throws {
        try await withLiveFixture { store, fixture in
            let item = try #require(store.projection.waiting.first)
            guard case .stop(let stop) = item else {
                Issue.record("Expected a waiting checkpoint")
                return
            }
            try await fixture.removeSessions(from: stop.work)
            let selection = ViewAddress.Place.work(stop.work)
            try await awaitWorkChange { store.projection.chatSessions(for: selection).isEmpty }
            store.openWaiting(.stop(stop))
            let page = WorkPage(store: store, selection: selection, deck: WorkSessionDeckStore())
            let dock = try page.inspect().find(WorkCheckpointDock.self)
            let composer = store.composer(for: selection)
            composer.edit("Keep this draft", to: WorkSteerTarget(.work(workId: stop.work), title: "Review", machine: nil))
            await fixture.loseNextCheckpointResponse()
            let options = dock.findAll(KeycapButton.self)
            let label = try #require(stop.checkpoint.options.first { $0.value == "hold" }?.label)
            let hold = try #require(options.first { (try? $0.find(text: label).string()) == label })
            try hold.button().tap()
            try await awaitWorkChange { store.checkpointReply(for: stop)?.needsReadback == true }
            let reply = try #require(store.checkpointReply(for: stop))
            try await awaitWorkChange { store.projection.answeringCheckpoint(for: stop.work) == nil }
            store.navigate(to: .init(place: .portfolio))
            store.step(.back)
            #expect(store.checkpointTarget(for: stop.work)?.id == stop.id)
            try page.inspect().find(button: "Check status").tap()
            try await awaitWorkChange { !reply.needsReadback }
            guard case .recorded(let answer) = reply.state else {
                Issue.record("Expected the recorded answer after readback")
                return
            }
            #expect(answer.runStepId == stop.id.runStepId && answer.generation == stop.id.generation)
            #expect(await fixture.checkpointReads == [stop.id])
            #expect(await fixture.checkpointWrites == [.init(runStepId: stop.id.runStepId, generation: stop.id.generation, value: "hold")])
            #expect(composer.draft == "Keep this draft")
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: ["outcome_unknown", "unknown_code"])
    func unconfirmedSteerLeavesTheNextDropInItsDraft(failure: String) async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.waiting.first?.work)
            let composer = store.composer(for: .work(work))
            let target = WorkSteerTarget(.work(workId: work), title: "Review", machine: nil)
            composer.edit("Check the second case", to: target)
            await fixture.beforeSteerReply {
                #expect(composer.busy)
                try await store.stageDrop(.text("Next, check the third case"), onto: work)
                throw ServerError(code: failure, message: "Unknown outcome", data: .null)
            }
            await composer.submit(to: store, delivery: .afterTurn)
            guard case .unconfirmed(let text) = composer.receipt else {
                Issue.record("Expected the saved steer to remain unconfirmed")
                return
            }
            #expect(text == "Check the second case")
            #expect(!composer.busy && composer.draftTarget == target)
            #expect(composer.draft == "Next, check the third case")
            #expect(composer.pendingDrop?.text == composer.draft)
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: ["Check again", "Check again\n\nwith the new input"])
    func steerReplyLeavesAReplacementDraftIntact(replacement: String) async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.waiting.first?.work)
            let composer = store.composer(for: .work(work))
            let target = WorkSteerTarget(.work(workId: work), title: "Review", machine: nil)
            composer.edit("Check again", to: target)
            await fixture.beforeSteerReply {
                composer.edit(replacement, to: target)
                throw ServerError(code: "outcome_unknown", message: "Lost reply", data: .null)
            }
            await composer.submit(to: store)
            #expect(composer.draft == replacement && composer.draftTarget == target)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func refusedSteerKeepsItsDraftAndTarget() async throws {
        try await withLiveFixture { store, _ in
            let target = WorkSteerTarget(.session(sessionId: "gone"), title: "Gone", machine: "offline")
            let composer = WorkComposer()
            composer.edit("Keep this draft", to: target)
            await composer.submit(to: store)
            #expect(composer.draft == "Keep this draft" && composer.draftTarget == target)
            #expect(!composer.busy && composer.receipt == nil)
            #expect(store.notices.current?.text == "No live Sessions match this Steer target.")
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func subtreeSteerPreviewsBothMachinesAndRetractsBeforeClaim() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.waiting.first?.work)
            let area = try #require(store.projection.ancestors(of: work).first)
            let line = WorkSessionComposerView(store: store, selection: .work(area.id))
            _ = try line.inspect().find(text: "Steer Delivery")
            _ = try line.inspect().find(text: "Laptop (1) · Studio Mac (2)")
            let composer = WorkComposer()
            composer.edit("Summarize the checked head.", to: WorkSteerTarget(.work(workId: area.id), title: area.title, machine: nil))
            await composer.submit(to: store)
            let id = try #require(composer.steerID)
            let observer = Task { await composer.trackSteer(id, from: store) }
            defer { observer.cancel() }
            try await awaitWorkChange { composer.steer != nil }
            let sent = try #require(composer.steer)
            #expect(sent.deliveries.count == 3)
            #expect(sent.deliveries.allSatisfy { $0.sentence == "Saved for its next turn." })
            let receipt = try #require(composer.receipt)
            let controls = WorkSteerReceiptView(receipt: receipt, canRetract: true, retract: {})
            #expect(try !controls.inspect().find(button: "Take it back").isDisabled())
            await composer.retract(through: store)
            try await awaitWorkChange { composer.steer?.retractedAt != nil }
            let retracted = try #require(composer.steer)
            #expect(retracted.retractedAt != nil)
            #expect(retracted.deliveries.allSatisfy { $0.sentence == "Taken back before its next turn." })
            let now = WorkSteerReceiptView(receipt: try #require(composer.receipt), canRetract: true, retract: {})
            #expect(throws: (any Error).self) { try now.inspect().find(button: "Take it back") }

            let studio = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
            await fixture.disconnect(studio)
            try await awaitWorkChange { !store.isLive(studio) }
            _ = try line.inspect().find(text: "Laptop (1)")
            #expect(try line.inspect().findAll(ViewType.Text.self).map { try $0.string() }
                .contains { $0.hasPrefix("Cannot confirm Studio Mac (as of") && $0.contains("unreachable:") })
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func terminalReadsHolderViewersAndUsesSeparateAttachment() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.waiting.first?.work)
            let live = store.projection.liveSessions(for: .work(work))
            #expect(live.count == 2)
            let address = try #require(live.first { store.machineName($0.machine) == "Laptop" })
            var stream = await store.observeSession(address).makeAsyncIterator()
            let first = try #require(try await stream.next())
            let workspace = try #require(first.workspaceId)
            let workspaceSelection = ViewAddress.Place.workspace(machineId: address.machine, id: workspace)
            #expect(store.projection.liveSessions(for: workspaceSelection) == [address])
            let strip = WorkSessionHeader(presence: first.status, viewers: first.viewers,
                machine: nil, open: { _ in })
            let options = try strip.inspect().find(ViewType.Menu.self)
            _ = try options.find(text: "Sized by desktop-view-8 · 1 view")
            #expect(throws: (any Error).self) { try strip.inspect().find(text: "Available") }
            let transient = ServerError(code: "unavailable", message: "Attachment is temporarily unavailable", data: .null)
            await fixture.failAttachments([transient])
            let attachment = try #require(try await store.attachment(for: address))
            #expect(attachment.argv.first == "/bin/sh")
            #expect(store.notices.current == nil)
            await fixture.failAttachments([transient, transient])
            await #expect(throws: transient) { _ = try await store.attachment(for: address) }

            try await store.openViewer(.ghostty, for: address)
            try await store.openViewer(.rex, for: address)
            let launches = await fixture.viewerLaunches
            #expect(launches.map(\.viewer) == [.ghostty, .rex])
            #expect(launches.allSatisfy { $0.session == address.id && $0.machine == address.machine })
            let updated = try #require(try await stream.next())
            let updatedStrip = WorkSessionHeader(presence: updated.status, viewers: updated.viewers,
                machine: nil, open: { _ in })
            _ = try updatedStrip.inspect().find(ViewType.Menu.self).find(text: "Sized by desktop-view-8 · 3 views")
            await fixture.disconnect(address.machine)
            try await awaitWorkChange { !store.isLive(address.machine) }
            #expect(store.projection.liveSessions(for: .work(work)).count == 1)
            #expect(store.projection.liveSessions(for: workspaceSelection).isEmpty)
            await #expect(throws: (any Error).self) { try await store.openViewer(.herdr, for: address) }
        }
    }

    @Test func onlyClosedAndLiveSessionsAreWakeableButUnknownIsNot() throws {
        func status(_ state: String) throws -> SessionStatus {
            try JSONDecoder().decode(SessionStatus.self, from: Data(
                #"{"id":"s","title":"t","state":"\#(state)","availability":null}"#.utf8))
        }
        #expect(try WorkTreeProjection.isWakeable(status("closed")))
        #expect(try WorkTreeProjection.isWakeable(status("detached")))
        #expect(try !WorkTreeProjection.isWakeable(status("unknown")))
    }

    @Test(.timeLimit(.minutes(1)))
    func openingTheTerminalOfAParkedSessionReachesTheMachine() async throws {
        try await withLiveFixture { store, fixture in
            let snapshot = await fixture.snapshot()
            let laptop = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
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
            try await awaitWorkChange { store.projection.sessionStatus(at: address)?.value.state == .closed }

            #expect(!store.projection.hasLiveSession(address))
            let calls = await fixture.attachmentCalls
            #expect(try await store.attachment(for: address) != nil)
            #expect(await fixture.attachmentCalls == calls + 1)
            try await store.openViewer(.herdr, for: address)
            #expect(await fixture.viewerLaunches.last?.1 == id)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func chatModeLeavesTheTerminalUnattachedAndRetainsItAcrossToggles() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.waiting.first?.work)
            let address = try #require(store.projection.chatSessions(for: .work(work)).first {
                store.machineName($0.machine) == "Laptop"
            })
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let transcripts = SessionTranscriptRegistry(directory: directory)
            let deck = WorkSessionDeckStore(transcripts: transcripts)
            _ = deck.panes(for: .work(work), sessions: [address])
            let key = try #require(deck.presentation(for: address, reading: nil, in: store.projection)).key
            let transcript = await transcripts.open(key, query: deck.query)
            var readings = await store.observeSession(address).makeAsyncIterator()
            let reading = try #require(try await readings.next())
            let initial = try #require(deck.presentation(for: address, reading: reading, in: store.projection))

            #expect(initial.canOpenTerminal)
            #expect(initial.ownsChatComposer)
            #expect(!initial.showsTerminal)
            let calls = await fixture.attachmentCalls
            #expect(try await deck.attachment(for: address, from: store) == nil)
            #expect(await fixture.attachmentCalls == calls)

            deck.setMode(.tui, for: address, model: transcript.model)
            let terminal = try #require(deck.presentation(for: address, reading: reading, in: store.projection))
            #expect(terminal.showsTerminal)
            #expect(!terminal.ownsChatComposer)
            let attachment = try #require(try await deck.attachment(for: address, from: store))
            #expect(await fixture.attachmentCalls == calls + 1)

            deck.setMode(.chat, for: address, model: transcript.model)
            #expect(deck.presentation(for: address, reading: reading, in: store.projection)?.transcript === transcript)
            #expect(try await deck.attachment(for: address, from: store) == nil)
            deck.setMode(.tui, for: address, model: transcript.model)
            #expect(try await deck.attachment(for: address, from: store)?.argv == attachment.argv)
            #expect(await fixture.attachmentCalls == calls + 1)

            let item = try #require(store.projection.waiting.first)
            guard case .stop(let stop) = item else {
                Issue.record("Expected a waiting checkpoint")
                return
            }
            store.navigate(to: .init(place: .work(work)))
            let host = NSHostingView(rootView: WorkWindowView(store: store, deck: deck))
            let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 1100, height: 720),
                                  styleMask: .titled, backing: .buffered, defer: false)
            window.contentView = host
            defer { window.resignKey(); window.contentView = nil }
            window.makeKey()
            NSApp.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
            window.layoutIfNeeded()
            store.focusCheckpoint(stop)
            try await awaitWorkChange { deck.mode(for: address) == .chat }
            #expect(store.selectedWaitingItem == .stop(stop.id))
            #expect(store.restoringVisit.focus == .checkpoint)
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
            try await awaitWorkChange { store.checkpointReply(for: stop)?.sentence != nil }
            #expect(await fixture.checkpointWrites == [
                .init(runStepId: stop.id.runStepId, generation: stop.id.generation, value: first.value),
            ])
        }
    }

    @Test func workPageReservesTheComposerForChatBeforeItsTranscriptOpens() async throws {
        try await withFixture { store, fixture in
            let work = try #require(await fixture.snapshot().machines.values.first { $0.label == "Studio Mac" }?.state?.works.first?.workId)
            let selection = ViewAddress.Place.work(work)
            let sessions = store.projection.chatSessions(for: selection)
            let address = try #require(sessions.first)
            let deck = WorkSessionDeckStore()
            let page = WorkPage(store: store, selection: selection, deck: deck)

            #expect(deck.existingPanes(for: selection) == nil)
            #expect(deck.presentation(for: address, reading: nil, in: store.projection)?.transcript == nil)
            #expect(throws: (any Error).self) { try page.inspect().find(WorkSessionComposerView.self) }

            let workspace = try #require(deck.panes(for: selection, sessions: sessions))
            #expect(throws: (any Error).self) { try page.inspect().find(WorkSessionComposerView.self) }
            #expect(workspace.open.count == 1)
            #expect(await fixture.callCount == 0)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func retainedPromptStaysInItsPane() async throws {
        try await withLiveFixture { store, fixture in
            let studio = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
            let address = WorkTreeProjection.SessionAddress(machine: studio, id: "session_work_fixture")
            let work = try #require(store.projection.work(for: address))
            let reply = try #require(store.projection.waiting.first?.work)
            let selection = ViewAddress.Place.work(work)
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let transcripts = SessionTranscriptRegistry(directory: directory)
            let query = RegistryQuery(serve: { read in
                guard case .sessionTranscript(let id, _, _, _) = read else { throw RegistryQueryError("No fixture for \(read)") }
                return ReadOutput(#"""
                    {"session_id":"\#(id)","session":{"interactive":true,"title":"Review","skill":null,
                    "ended_at":null,"harness":null,"model":null,"model_switch":null},"conversation":null}
                    """#)
            })
            let deck = WorkSessionDeckStore(query: query, transcripts: transcripts)
            let key = try #require(deck.presentation(for: address, reading: nil, in: store.projection)).key
            let transcript = await transcripts.open(key, query: query)
            // The offscreen window is covered. Keep a drawable host so the
            // transcript projects its fresh reading into the shared model.
            let transcriptHost = UUID()
            transcript.activate(transcriptHost, as: .terminal, remote: true)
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
            let host = NSHostingView(rootView: WorkWindowView(store: store, deck: deck))
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1100, height: 720),
                                  styleMask: .borderless, backing: .buffered, defer: false)
            window.contentView = host
            defer { window.contentView = nil }

            store.navigate(to: .init(place: selection), focus: .terminal(address))
            try await eventually("Chat shows the retained terminal prompt", timeout: .seconds(5), showing: {
                "blocked text: \(deck.waitingInTerminal(for: address) ?? "none"), fresh transcript: \(transcript.model.lastReadSucceeded)"
            }) {
                window.layoutIfNeeded()
                host.displayIfNeeded()
                return host.axElement("Waiting in terminal") != nil && host.axElement("Question · **Approve** this command?") != nil
            }
            #expect(store.projection.waitingItems(for: work).isEmpty)
            store.navigate(to: .init(place: .work(reply)))
            try await awaitWorkChange { deck.existingPanes(for: .work(reply)) != nil }
            store.step(.back)
            #expect(store.restoringVisit.focus == .terminal(address))
            try await eventually("history returns to Chat", timeout: .seconds(5)) {
                window.layoutIfNeeded()
                return host.axElement("Waiting in terminal") != nil
            }
            #expect(WorkAction.nextWaiting.perform(store))
            #expect(store.canvas == .work(reply))
            #expect(deck.mode(for: address) == .chat)
            #expect(await fixture.attachmentCalls == 0)
        }
    }

    @Test func routingUsesPositionalProvenanceAndRendersProducerSpend() async throws {
        try await withFixture { store, _ in
            let task = try #require(store.projection.catalog(matching: "record-run").last?.id)
            let ancestors = store.projection.ancestors(of: task)
            let repo = try #require(ancestors.first { $0.isRepository })
            let root = try #require(ancestors.last)
            let key = "agents.implement"

            func route(_ scope: WorkId) async throws -> ConfigExplain {
                let routes = try await store.transport.routing(for: scope)
                return try #require(routes.first { $0.key == key })
            }

            let inherited = try await route(task)
            #expect(inherited.value == .string("codex:sol"))
            #expect(inherited.layers[1].source == .workSetting(workId: task))
            #expect(inherited.layers[1].value == .cleared)
            let layers = try WorkRoutingLayers(store: store, route: inherited).inspect()
            _ = try layers.find(text: "Cleared · inherits")
            _ = try layers.find(text: "Studio personal")
            _ = try layers.find(text: ".lf/config.yaml")
            _ = try layers.find(text: "Read-only")

            _ = try await store.transport.setSetting("codex:personal", for: key, in: root.id)
            let leaf = try await store.transport.setSetting("claude:leaf", for: key, in: task)
            #expect(leaf.value == .string("claude:leaf"))
            #expect(try await route(repo.id).value == .string("codex:sol"))
            let cleared = try await store.transport.setSetting(nil, for: key, in: task)
            #expect(cleared.value == .string("codex:sol"))
            #expect(cleared.layers[1].value == .cleared)
            _ = try await store.transport.setSetting(nil, for: key, in: repo.id)
            let teamDefault = try await route(task)
            #expect(teamDefault.value == .string("claude:fable"))
            #expect(teamDefault.layers.last?.source == .builtin)

            let router = WorkRoutingMatrixView(store: store, work: task)
            _ = try router.inspect().find(text: "Settings & Routing")
            #expect(throws: (any Error).self) { try router.inspect().find(button: "Scope · Record one Run") }
            let missingUsage = try await store.transport.usage(for: task)
            #expect(missingUsage == nil)
            let teamTable = WorkRoutingTable(store: store, routes: [teamDefault], usage: missingUsage, edit: { _ in })
            let unpriced = try teamTable.inspect()
            _ = try unpriced.find(text: "Set by .lf/config.yaml")
            _ = try unpriced.find(text: "Total spend · —")

            let usage = try await store.transport.usage(for: root.id)
            let routes = try await store.transport.routing(for: root.id)
            var edited: String?
            let table = WorkRoutingTable(store: store, routes: routes, usage: usage, edit: { edited = $0 })
            let content = try table.inspect()
            _ = try content.find(text: "Set by My Work")
            _ = try content.find(text: "Top 10 Work items by spend")
            _ = try content.find(text: "Average per Work · \(6.0.formatted(.currency(code: "USD"))) · 2 of 3 priced")
            _ = try content.find(text: 12_400.formatted())
            _ = try content.find(text: 0.75.formatted(.percent))
            _ = try content.find(viewWithAccessibilityLabel: "2 fallbacks")
            _ = try content.find(viewWithAccessibilityLabel: "— fallbacks")
            _ = try content.find(viewWithAccessibilityLabel: "Spend: —")
            _ = try content.find(viewWithAccessibilityLabel: "Share of spend: —")
            try content.find(button: "Edit…").tap()
            #expect(edited == key)
            try content.find(button: "Fixture Work 4").tap()
            let secondTask = try #require(usage?.topWorks.last?.workId)
            #expect(store.canvas == .work(secondTask))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func workspaceActionsFollowTheReportedCheckoutAndHideUnsupportedCommands() async throws {
        try await withLiveFixture { store, fixture in
            let unbound = try #require(store.projection.unboundWorkspaces.first { $0.value.pullRequest == nil })
            let machine = unbound.machine
            let checkout = ViewAddress.Place.workspace(machineId: machine, id: unbound.value.id)
            let page = WorkDetailView(store: store, selection: checkout)
            #expect(try !page.inspect().find(button: "Sync").isDisabled())
            #expect(throws: (any Error).self) { try page.inspect().find(button: "Move…") }
            let synced = try await store.perform(.sync, on: checkout)
            #expect(synced.baseCommit != unbound.value.baseCommit)
            let published = try await store.perform(.publish, on: checkout)
            #expect(published.pullRequest?.phase == .open)
            try await awaitWorkChange { store.projection.workspace(checkout)?.value == published }
            #expect(throws: (any Error).self) { try page.inspect().find(button: "Land…") }
            let remote = try #require(store.projection.unboundWorkspaces.first { $0.machine != machine })
            let other = ViewAddress.Place.workspace(machineId: remote.machine, id: remote.value.id)
            let remotePage = WorkDetailView(store: store, selection: other)
            for action in ["Sync", "Publish", "Move…"] {
                #expect(throws: (any Error).self) { try remotePage.inspect().find(button: action) }
            }
            #expect(!store.canOperateWorkspace(other))
        }
    }

    private func mountOutliner(_ store: WorkStore) -> (NSWindow, NSView) {
        NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
        let frame = NSRect(x: 0, y: 0, width: 1000, height: 800)
        let host = NSHostingView(rootView: WorkOutlinerView(store: store))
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

@MainActor
func withLiveFixture(
    _ test: @MainActor (WorkStore, WorkFixtureTransport) async throws -> Void
) async throws {
    try await withFixture { store, fixture in
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange {
                store.machines.count == 2 && store.machines.keys.allSatisfy { id in
                    store.isLive(id)
                }
            }
            try await test(store, fixture)
        }
    }
}

@MainActor
private func withFixture(
    _ test: @MainActor (WorkStore, WorkFixtureTransport) async throws -> Void
) async throws {
    let fixture = try WorkFixtureTransport()
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    try seedWorkCache(await fixture.snapshot(), in: directory)
    let store = WorkStore(transport: fixture, directory: directory)
    #expect(await fixture.callCount == 0)
    try await test(store, fixture)
}
