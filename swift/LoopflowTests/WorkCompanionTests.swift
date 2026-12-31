#if os(macOS)
import AppKit
import SwiftUI
import Foundation
import Testing
import LoopflowDesign
import ViewInspector
import WebKit
@testable import Loopflow
@testable import LoopflowMac

@MainActor
func sessionChat(_ window: WorkWindow, for address: WorkTreeProjection.SessionAddress,
                 on place: ViewAddress.Place? = nil) async throws -> SessionChatView {
    let place = place ?? address.place
    window.navigate(to: .init(place: place))
    let projection = window.store.projection
    let panes = try #require(window.deck.panes(for: place, sessions: projection.chatSessions(for: place)))
    panes.show(address)
    let key = window.deck.transcriptKey(for: address, in: projection)
    await window.deck.transcripts.open(key, query: window.deck.query)
    return try WorkPage(window: window, selection: place).inspect().find(SessionChatView.self).actualView()
}

@MainActor
struct WorkCompanionTests {
    typealias Fixture = CompanionFixture
    let files = WorkspaceAddress(workspace: Fixture.workspace, machine: Fixture.machine)

    private func companionWindow(_ fixture: WorkWindowSnapshotFixture, query: RegistryQuery) throws -> WorkWindow {
        let source = try #require(fixture.page)
        let window = source.store.fixtureWindow(for: WorkWindowID(), query: query)
        window.navigate(to: .init(place: source.canvas))
        return window
    }

    @Test func restoredChangesStaySelectedWhileTheWorkspaceBindingArrives() async throws {
        let transport = try WorkFixtureTransport()
        let snapshot = await transport.snapshot()
        let (machine, report) = try #require(snapshot.machines.first { entry in
            entry.value.state?.works.contains { !$0.workspaces.isEmpty } == true
        })
        let workspace = try #require(report.state?.works.flatMap(\.workspaces).first)
        let place = ViewAddress.Place.workspace(machineId: machine, id: workspace.id)
        let changes = ViewAddress.Target.changes(checkout: .init(workspace: workspace.id, machine: machine))
        var state = WorkWindowState()
        state.visits.record(WorkVisit(canvas: place, target: changes))
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: transport, directory: directory, snapshot: nil)
        let window = WorkWindow(store: store, state: state, deck: WorkSessionDeckStore(transcripts: store.transcripts))
        let companion = window.companion(for: place)
        #expect(companion.shownTarget(for: window.companionWork) == changes)
        #expect(CompanionMode.items(for: window.companionWork).map(\.id) == [.brief, .changes, .files])
        #expect(WorkAction.modes[1].perform(window))
        #expect(window.restoringVisit.target == changes)

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { window.companionWork != nil }
            #expect(companion.shownTarget(for: window.companionWork) == changes)
            #expect(CompanionMode.items(for: window.companionWork).map(\.id) == CompanionMode.allCases)
        }
    }

    @Test func changesAndFilesShareThePickedWorkspaceAndSwitchingDropsTheTurn() {
        let sibling = WorkspaceAddress(workspace: WorkspaceId(rawValue: "ws_other"), machine: files.machine)
        let remote = WorkspaceAddress(workspace: files.workspace, machine: "remote")
        let choices = [files, sibling, remote]
        let companion = WorkCompanionStore()
        companion.select(.changes())
        #expect(companion.resolve(choices) == nil)
        companion.select(companion.choose(sibling))
        #expect(companion.resolve(choices) == sibling)
        companion.diff = .init(path: Fixture.path, row: 2, whole: true)
        companion.select(.turn(.init(machine: files.machine, session: "chat", before: "a", after: "b")))
        #expect(companion.diff.path == nil && !companion.diff.whole)
        companion.select(companion.choose(remote))
        #expect(companion.target == .changes(checkout: remote))
        companion.select(companion.destination(.files))
        #expect(companion.resolve(choices) == remote)
        companion.select(companion.choose(sibling))
        companion.select(companion.destination(.changes))
        #expect(companion.resolve(choices) == sibling)
    }

    @Test func changesUsesTheSessionCheckoutAndAsksOnItsWork() async throws {
        let log = CheckoutReadLog()
        try await withLiveFixture(query: Fixture.query { await log.append($0) }) { window, transport in
            let machine = await transport.localMachine()
            let work = try #require(window.store.machines[machine]?.state?.works.first)
            let session = try #require(work.sessions.first)
            let sibling = try #require(window.store.machines[machine]?.state?.unboundWorkspaces.first)
            let workspace = try #require(work.workspaces.first)
            try await transport.setSessionWorkspace(workspace.id, for: session.id, on: machine)
            let place = ViewAddress.Place.work(work.workId)
            try await transport.reportWorkspace(sibling, on: machine, for: work.workId)
            try await awaitWorkChange { window.store.projection.checkouts(for: place).count == 2 }

            window.navigate(to: .init(place: place, target: .changes()))
            let (mounted, host) = Fixture.mount(WorkDetailView(window: window, selection: place))
            defer { mounted.contentView = nil }
            try await host.waitForAX("Select an active Workspace")
            #expect(await log.reads.isEmpty)

            let address = ViewAddress.Place.session(machineId: machine, id: session.id)
            window.navigate(to: .init(place: address, target: .changes()))
            host.rootView = WorkDetailView(window: window, selection: address)
            try await host.waitForAX(Fixture.signature)
            #expect(await log.reads.first == .workspaceChanges(workspace.id, machine: machine, base: "parent", head: nil))
        }
    }

    @Test func sessionBriefLinksOnlyItsReportedWorkspace() async throws {
        try await withLiveFixture { window, transport in
            let machine = await transport.localMachine()
            let state = try #require(window.store.machines[machine]?.state)
            let session = try #require(state.unboundSessions.first)
            let workspace = try #require(state.unboundWorkspaces.first)
            let place = ViewAddress.Place.session(machineId: machine, id: session.id)
            window.navigate(to: .init(place: place, target: .brief))
            let (mounted, host) = Fixture.mount(WorkDetailView(window: window, selection: place))
            defer { mounted.contentView = nil }
            try await host.waitForAX("Bind to Work…")
            #expect(host.axElement("Workspace") == nil)

            let missing = WorkspaceId(rawValue: "ws_pruned")
            try await transport.setSessionWorkspace(missing, for: session.id, on: machine)
            try await awaitWorkChange { window.store.projection.session(place)?.value.workspaceId == missing }
            mounted.layoutIfNeeded()
            #expect(host.axElement("Workspace") == nil)

            try await transport.setSessionWorkspace(workspace.id, for: session.id, on: machine)
            try await host.waitForAX("Workspace")
            try await host.pressAX(workspace.branch)
            #expect(window.canvas == .workspace(machineId: machine, id: workspace.id))
        }
    }

    @Test(.timeLimit(.minutes(1))) func remoteFileLinkOpensAndKeepsItsWatchThroughBinding() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let log = CheckoutReadLog()
            let query = Fixture.query { await log.append($0) }
            let workWindow = try companionWindow(fixture, query: query)
            let transport = try #require(workWindow.store.transport as? WorkFixtureTransport)
            let work = try #require(workWindow.store.projection.workID(for: workWindow.canvas))
            let remote = try #require(workWindow.store.projection.unboundWorkspaces.first { $0.machine != workWindow.store.localMachineId })
            let place = ViewAddress.Place.workspace(machineId: remote.machine, id: remote.value.id)
            workWindow.navigate(to: try workWindow.store.fileAddress(in: place, machine: remote.machine, checkout: remote.value,
                                                     path: Fixture.path, line: 3))
            let view = WorkPage(window: workWindow, selection: place)
            let (window, host) = Fixture.mount(view, width: 644, height: 670)
            defer { window.contentView = nil }
            try await host.waitForAX(Fixture.signature)
            #expect(await transport.fileWatches == [remote.value.id])
            try await transport.reportWorkspace(remote.value, on: remote.machine, for: work)
            try await awaitWorkChange { workWindow.store.projection.workID(for: place) == work }
            try await host.waitForAX(Fixture.signature)
            #expect(await log.reads == [
                .workspaceFileRead(remote.value.id, machine: remote.machine, path: Fixture.path, at: nil, maxBytes: 1_048_576)
            ])
            #expect(await transport.fileWatches == [remote.value.id])
        }
    }

    @Test(arguments: [false, true], [false, true])
    func sessionFilesAndPaletteUseTheReportedWorkspace(sessionBound: Bool, workspaceBound: Bool) async throws {
        try await withLiveFixture(query: Fixture.query()) { window, transport in
            let machine = await transport.localMachine()
            let state = try #require(window.store.machines[machine]?.state)
            let work = try #require(state.works.first)
            let session = try #require(state.unboundSessions.first)
            let workspace = try #require(workspaceBound ? work.workspaces.first : state.unboundWorkspaces.first)
            let address = WorkTreeProjection.SessionAddress(machine: machine, id: session.id)
            try await transport.setSessionWorkspace(workspace.id, for: session.id, on: machine)
            if sessionBound { try await transport.bindSession(session.id, on: machine, to: work.workId) }
            try await awaitWorkChange {
                window.store.projection.sessionStatus(at: address)?.value.workspaceId == workspace.id &&
                    (window.store.projection.work(for: address) != nil) == sessionBound
            }
            window.navigate(to: .init(place: address.place, target: .files))
            let (mounted, host) = Fixture.mount(WorkDetailView(window: window, selection: address.place))
            defer { mounted.contentView = nil }
            try await host.waitForAX("README.md")
            WorkAction.search.perform(window)
            window.switcher.text = "Transport.swift"
            await window.switcher.findFiles(using: RegistryQuery(serve: { read in
                #expect(read == .workspaceFilesFind(workspace.id, machine: machine, query: "Transport.swift", limit: 20))
                return ReadOutput(#"{"paths":["Sources/Transport.swift"],"truncated":false}"#)
            }))
            window.switcher.commit(in: window)
            try await host.waitForAX(Fixture.signature)
            #expect(await transport.fileWatches == [workspace.id])
            let chat = try await sessionChat(window, for: address).actions
            #expect((chat.pages != nil) == (sessionBound || workspaceBound))
            #expect((chat.pages?.destination != nil) == (workspaceBound && !sessionBound))
            if !sessionBound { #expect(chat.forkTurn == nil) }
        }
    }

    @Test func unboundSessionUsesItsWorkspaceForShellAndFileCompletion() async throws {
        try await withLiveFixture { window, transport in
            let machine = await transport.localMachine()
            let state = try #require(window.store.machines[machine]?.state)
            let session = try #require(state.unboundSessions.first)
            let workspace = try #require(state.unboundWorkspaces.first)
            let address = WorkTreeProjection.SessionAddress(machine: machine, id: session.id)
            try await transport.setSessionWorkspace(workspace.id, for: session.id, on: machine)
            try await awaitWorkChange { window.store.projection.sessionStatus(at: address)?.value.workspaceId == workspace.id }
            let query = RegistryQuery(serve: { read in
                #expect(read == .workspaceFilesFind(workspace.id, machine: machine, query: nil, limit: nil))
                return ReadOutput(#"{"paths":["README.md"],"truncated":false}"#)
            })
            let page = window.store.fixtureWindow(for: WorkWindowID(), query: query)
            let chat = try await sessionChat(page, for: address).actions
            let trigger = try #require(ChatCompletionTrigger(in: "@READ", caret: 5))
            let matches = await chat.completions?(trigger)
            #expect(matches?.candidates.first?.token == "@README.md")
            page.toggleShell()
            #expect(page.shellDock?.checkout == WorkspaceAddress(workspace: workspace.id, machine: machine))
        }
    }

    @Test func treePaginatesAndOnlyRefreshesOpenDirectoriesOnReconnect() async throws {
        let log = CheckoutReadLog()
        let tree = WorkFilesTreeStore(files: files, query: Fixture.query { await log.append($0) })
        await tree.load("")
        await tree.load("", cursor: tree.listings[""]?.value?.nextCursor)
        #expect(tree.listings[""]?.value?.entries.map(\.path) == ["Sources", "README.md", "Package.swift"])
        await tree.toggle("Sources")
        let frame = try JSONDecoder().decode(WorkspaceFilesRevision.self, from: Data("""
            {"machine_id":"home_studio",
             "checkout":"path","revision":"1","scratch_files":[]}
            """.utf8))
        await tree.receive(.available(frame))
        await tree.receive(.available(frame))
        #expect(await log.reads.count == 3)
        await tree.toggle("Sources")
        await tree.receive(.unavailable(lastGood: frame, reason: .machine("Offline")))
        #expect(tree.failure == .machine("Offline"))
        await tree.receive(.available(frame))
        #expect(tree.failure == nil && tree.listings["Sources"] == nil)
        let reads = await log.reads
        #expect(reads.count == 4)
        #expect(reads.last == .workspaceFilesLs(files.workspace, machine: files.machine, path: ".", cursor: nil, showIgnored: false))
    }

    @Test func latePageCannotOverwriteANewerTree() async throws {
        let (started, signal) = AsyncStream.makeStream(of: Void.self)
        let (released, release) = AsyncStream.makeStream(of: Void.self)
        let tree = WorkFilesTreeStore(files: files, query: Fixture.query { read in
            if case .workspaceFilesLs(_, _, _, "next", _) = read {
                signal.yield(())
                for await _ in released { break }
            }
        })
        await tree.load("")
        let late = Task { await tree.load("", cursor: "next") }
        defer { signal.finish(); release.finish(); late.cancel() }
        for await _ in started { break }
        await tree.refresh()
        release.yield(())
        await late.value
        #expect(tree.listings[""]?.value?.nextCursor == "next")
        #expect(tree.listings[""]?.value?.entries.count == 2)
    }

    @Test func modeShortcutsAndPinnedTurnsStayInOneVisit() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let place = workWindow.canvas
            let visit = workWindow.restoringVisit.id
            let companion = workWindow.companion(for: place)
            let target = ViewAddress.Target.turn(.init(machine: files.machine, session: "chat", before: "a", after: "b"))
            workWindow.navigate(to: .init(place: place, target: target))
            companion.diff = DiffPosition(path: Fixture.path, row: 4)
            #expect(WorkAction.openFile.perform(workWindow))
            #expect(companion.target == .files && workWindow.visitFocus == .companion)
            #expect(WorkAction.modes[1].perform(workWindow))
            #expect(workWindow.restoringVisit.id == visit && companion.target == target)
            #expect(companion.diff.row == 4)
            workWindow.navigate(to: .init(place: .portfolio))
            workWindow.navigate(to: .init(place: place))
            #expect(workWindow.restoringVisit.target == target)
            workWindow.navigate(to: .init(place: place, target: .turn(.init(machine: files.machine, session: "other",
                                                                          before: "a", after: "b"))))
            #expect(companion.diff.row == nil)
        }
    }

    @Test func pinnedTurnSurvivesZeroOneAndMultipleCheckouts() async throws {
        let log = CheckoutReadLog()
        let query = Fixture.query { read in
            switch read {
            case .sessionTurnFile, .workspaceFileRead: await log.append(read)
            default: break
            }
        }
        try await withLiveFixture(query: query) { window, transport in
            let machine = await transport.localMachine()
            let state = try #require(window.store.machines[machine]?.state)
            let work = try #require(state.works.first)
            let session = try #require(state.unboundSessions.first)
            let sibling = try #require(state.unboundWorkspaces.first)
            let address = WorkTreeProjection.SessionAddress(machine: machine, id: session.id)
            let unbound = try await sessionChat(window, for: address).actions
            let open = try #require(unbound.openChanges)
            open("base", "head")
            let (pane, host) = Fixture.mount(WorkDetailView(window: window, selection: address.place))
            defer { pane.contentView = nil }
            try await host.waitForAX(Fixture.signature)
            try await host.pressAX("Whole file")
            try await host.waitForAX("Back to diff")
            try await host.waitForAX(Fixture.outsideHunk)
            #expect(await log.reads.last == .sessionTurnFile(session: session.id, task: nil, machine: machine,
                before: "base", after: "head", side: .new, path: Fixture.path, maxBytes: 1_048_576))
            try await host.pressAX("Back to diff")
            #expect(host.axElement("Workspace changes") == nil)
            #expect(host.axElement("No Workspace yet") == nil)

            try await transport.bindSession(session.id, on: machine, to: work.workId)
            try await awaitWorkChange { window.store.projection.work(for: address) == work.workId }
            try await host.waitForAX("Whole file")
            let key = window.deck.transcriptKey(for: address, in: window.store.projection)
            let patch = try await query.sessionTurnPatch(session: session.id, task: key.task, machine: key.machineId,
                                                         before: "base", after: "head", path: Fixture.path)
            let removed = try #require(CompanionPatch(patch).rows.firstIndex { $0.old != nil && $0.new == nil })
            window.companion(for: address.place).diff.row = removed
            try await host.pressAX("Whole file")
            try await host.waitForAX("Back to diff")
            try await host.waitForAX("    try await machine.connect()")
            #expect(await log.reads.last == .sessionTurnFile(session: session.id, task: work.workId, machine: key.machineId,
                before: "base", after: "head", side: .old, path: Fixture.path, maxBytes: 1_048_576))

            try await transport.reportWorkspace(sibling, on: machine, for: work.workId)
            try await awaitWorkChange { window.store.projection.checkouts(for: address.place).count == 2 }
            pane.layoutIfNeeded()
            try await host.waitForAX("Back to diff")
            try await host.waitForAX("    try await machine.connect()")
            #expect(host.axElement("    return try await connection.handshake()") == nil)
            #expect(host.axElement("Choose a Workspace") == nil)
            try await host.pressAX("Workspace changes")
            try await host.waitForAX("Choose a Workspace")
            let ambiguous = try await sessionChat(window, for: address).actions
            #expect(ambiguous.openChanges != nil)
        }
    }

    @Test(arguments: [false, true])
    func turnInAnUnboundWorkspaceOpensItsOwnChanges(sessionBound: Bool) async throws {
        let log = CheckoutReadLog()
        let query = Fixture.query { read in
            switch read {
            case .sessionTurnChanges, .sessionTurnPatch, .workspaceDiff, .workspaceChanges: await log.append(read)
            default: break
            }
        }
        try await withLiveFixture(query: query) { window, transport in
            let machine = await transport.localMachine()
            let state = try #require(window.store.machines[machine]?.state)
            let work = try #require(state.works.first)
            let session = try #require(state.unboundSessions.first)
            let workspace = try #require(state.unboundWorkspaces.first)
            let files = WorkspaceAddress(workspace: workspace.id, machine: machine)
            let address = WorkTreeProjection.SessionAddress(machine: machine, id: session.id)
            let place = sessionBound ? .work(work.workId) : address.place
            try await transport.setSessionWorkspace(workspace.id, for: session.id, on: machine)
            if sessionBound { try await transport.bindSession(session.id, on: machine, to: work.workId) }
            try await awaitWorkChange {
                window.store.projection.session(address.place)?.value.workspaceId == workspace.id &&
                    (window.store.projection.work(for: address) != nil) == sessionBound
            }
            let chat = try await sessionChat(window, for: address, on: place)
            let interval = try turnDiffInterval(at: 10)
            let card = ChatTurnDiffCard(interval: interval, model: chat.model, openChanges: chat.actions.openChanges,
                                        read: chat.actions.readPatch, fork: nil, canNote: false, willToggleDisclosure: { _ in })
            let (mounted, host) = Fixture.mount(card)
            defer { mounted.contentView = nil }
            try await host.pressAX(ChatTurnDiffCard.summary(interval))
            try await host.waitForAX(Fixture.path)
            try await host.pressAX("Open in Changes")
            #expect(window.restoringVisit.target == .turn(.init(machine: machine, session: session.id, before: "base", after: "head")))
            let detail = WorkDetailView(window: window, selection: place)
            let changes = try detail.inspect().find(WorkChangesView.self).actualView()
            #expect((changes.comments != nil) == sessionBound)
            let (pane, companion) = Fixture.mount(detail)
            defer { pane.contentView = nil }
            try await companion.waitForAX(Fixture.signature)
            let key = window.deck.transcriptKey(for: address, in: window.store.projection)
            #expect(await log.reads == [
                .sessionTurnPatch(session: session.id, task: sessionBound ? work.workId : nil,
                                  machine: key.machineId, before: "base", after: "head", path: nil),
                .sessionTurnChanges(session: session.id, task: key.task, machine: key.machineId, before: "base", after: "head"),
                .sessionTurnPatch(session: session.id, task: key.task, machine: key.machineId,
                                  before: "base", after: "head", path: Fixture.path)
            ])
            try await companion.pressAX("Workspace changes")
            #expect(window.restoringVisit.target == .changes(checkout: files))
            try await companion.waitForAX(Fixture.signature)
            #expect(await log.reads.last == .workspaceDiff(workspace.id, machine: machine, path: Fixture.path,
                                                         base: "parent", head: nil, draft: nil))
        }
    }

    @Test func folderRetriesTheFailedPageAndRetainsVisibleRows() async throws {
        let outage = CheckoutOutage()
        let query = Fixture.query { try await outage.read($0) }
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let checkout = try #require(workWindow.store.projection.checkouts(for: workWindow.canvas).first)
            let view = WorkFilesView(window: workWindow, companion: WorkCompanionStore(), files: checkout, query: query)
            let (window, host) = Fixture.mount(view)
            defer { window.contentView = nil }
            try await host.waitForAX("README.md")
            await outage.fail(.folder)
            try await host.pressAX("Show more")
            try await host.waitForAX("Folder unavailable")
            #expect(host.axElement("README.md") != nil)
            await outage.fail(nil)
            try await host.pressAX("Retry")
            try await host.waitForAX("Package.swift")
        }
        let tree = WorkFilesTreeStore(files: files, query: query)
        await tree.load("")
        await outage.fail(.folder)
        await tree.refresh()
        #expect(tree.listings[""]?.failure != nil)
        await outage.fail(nil)
        await tree.retry("")
        #expect(tree.listings[""]?.current?.nextCursor == "next")
    }

    @Test(arguments: [(false, false), (true, false), (true, true)])
    func changesOnlyFlagsTruncatedText(_ truncated: Bool, _ binary: Bool) async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let query = Fixture.query(binary: binary, truncated: truncated)
            let workWindow = try companionWindow(fixture, query: query)
            let place = workWindow.canvas
            let checkout = try #require(workWindow.store.projection.checkouts(for: place).first)
            let view = WorkChangesView(window: workWindow, companion: WorkCompanionStore(),
                                       source: .workspace(checkout), focused: false)
            let (window, host) = Fixture.mount(view)
            defer { window.contentView = nil }
            try await host.waitForAX(binary ? "Binary file" : "import Foundation")
            #expect((host.axElement("The rest of this diff is too long to show.") != nil) == (truncated && !binary))
        }
    }

    @Test func cachedChangesKeepOneNoticeAndRefreshOnRecovery() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let outage = CheckoutOutage()
            let query = Fixture.query { try await outage.read($0) }
            let workWindow = try companionWindow(fixture, query: query)
            let transport = try #require(workWindow.store.transport as? WorkFixtureTransport)
            let place = workWindow.canvas
            let checkout = try #require(workWindow.store.projection.checkouts(for: place).first)
            let machine = checkout.machine
            let state = try #require(workWindow.store.machines[machine]?.state)
            workWindow.navigate(to: .init(place: place, target: .changes(checkout: checkout)))
            let (window, host) = Fixture.mount(WorkDetailView(window: workWindow, selection: place))
            defer { window.contentView = nil }
            let line = Fixture.signature
            try await host.waitForAX(line)
            await outage.fail(.patch)
            try await host.pressAX("Refresh changes")
            try await host.waitForAX("Diff unavailable")
            await transport.disconnect(machine)
            try await host.waitForAX("Changes unavailable")
            #expect(host.axElement("Diff unavailable") == nil)
            #expect(host.axElement(line) != nil)
            await outage.fail(nil)
            await transport.publishState(.live(value: state), to: machine)
            try await eventually("Changes and its patch recovered together") {
                window.layoutIfNeeded()
                return host.axElement("Changes unavailable") == nil && host.axElement("Diff unavailable") == nil
                    && host.axElement(line) != nil
            }
        }
    }

    @Test func failedReloadKeepsTheSelectedDiffAndWholeFile() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let outage = CheckoutOutage()
            let query = Fixture.query { try await outage.read($0) }
            let workWindow = try companionWindow(fixture, query: query)
            let place = workWindow.canvas
            let checkout = try #require(workWindow.store.projection.checkouts(for: place).first)
            workWindow.navigate(to: .init(place: place, target: .changes(checkout: checkout)))
            let view = WorkDetailView(window: workWindow, selection: place)
            let (window, host) = Fixture.mount(view)
            defer { window.contentView = nil }
            let line = Fixture.signature
            try await host.waitForAX(line)
            await outage.fail(.patch)
            try await host.pressAX("Refresh changes")
            try await host.waitForAX("Diff unavailable")
            #expect(host.axElement(line) != nil)
            await outage.fail(.changes)
            try await host.pressAX("Retry")
            try await host.waitForAX("Changes unavailable")
            #expect(host.axElement(line) != nil)
            try await host.pressAX("Whole file")
            try await host.waitForAX("Back to diff")
            try await host.waitForAX(line)
            await outage.fail(.file)
            try await host.pressAX("Refresh changes")
            try await host.waitForAX("File unavailable")
            #expect(host.axElement(line) != nil)
            await outage.fail(nil)
            try await host.pressAX("Retry")
            try await eventually("source recovers") {
                window.layoutIfNeeded()
                return host.axElement("File unavailable") == nil && host.axElement(line) != nil
            }
        }
    }

    @Test func pageRefreshKeepsRenderedHTML() async throws {
        let outage = CheckoutOutage()
        let query = Fixture.query { try await outage.read($0) }
        struct Reader: View {
            let query: RegistryQuery
            let files: WorkspaceAddress
            @State var attempt = 0

            var body: some View {
                VStack {
                    Button("Reload") { attempt += 1 }
                    PageReader(query: query, address: files, path: ".lf/scratch/review.html", attempt: $attempt) { _, html in
                        Text(html.contains("<h1>Reconnect review</h1>") ? "Rendered review" : "Unexpected page")
                    }
                }
            }
        }
        let (window, host) = Fixture.mount(Reader(query: query, files: files))
        defer { window.contentView = nil }
        try await host.waitForAX("Rendered review")
        await outage.fail(.file)
        try await host.pressAX("Reload")
        try await host.waitForAX("Page unavailable")
        #expect(host.axElement("Rendered review") != nil)
        await outage.fail(nil)
        try await host.pressAX("Retry")
        try await eventually("page recovers") {
            window.layoutIfNeeded()
            return host.axElement("Page unavailable") == nil && host.axElement("Rendered review") != nil
        }
    }

    @Test(arguments: [false, true])
    func pageRecoversWithoutARetry(startsAway: Bool) async throws {
        func reader(_ page: String?) -> PageReader<Text> {
            PageReader(path: "review.html", attempt: .constant(0), away: page == nil ? .machine("Mini") : nil, load: {
                guard let page else { throw RegistryQueryError("Offline") }
                return page
            }) { _, html in Text(html) }
        }
        let (window, host) = Fixture.mount(reader(startsAway ? nil : "First read"))
        defer { window.contentView = nil }
        let notice = "Mini is away; showing what was last read"
        if startsAway {
            try await host.waitForAX("Mini is away. This page opens when it reconnects.")
            #expect(host.axElement("Page unavailable") != nil)
        } else {
            try await host.waitForAX("First read")
            host.rootView = reader(nil)
            try await host.waitForAX(notice)
            #expect(host.axElement("First read") != nil)
            #expect(host.axElement("Page unavailable") == nil)
        }
        #expect(host.axElement("Retry") != nil)
        #expect(host.axElement("Offline") == nil)
        host.rootView = reader("New read")
        try await host.waitForAX("New read")
        #expect(host.axElement(notice) == nil)
        #expect(host.axElement("Page unavailable") == nil)
    }

    @Test func wideReviewKeepsTheAutomaticallyShownPageWhenItsMachineGoesAway() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let peer = try await PeerReview(fixture)
            peer.window.navigate(to: .init(place: peer.window.canvas, target: .review))
            let view = WorkDetailView(window: peer.window, selection: peer.window.canvas, zoomed: true)
            let (window, host) = Fixture.mount(view, width: 960)
            defer { window.contentView = nil }
            let web = try await host.waitForReviewPage()
            try await peer.disconnect()
            try await host.waitForAX("Review unavailable on \(peer.name)")
            try await host.waitForAX(peer.notice)
            #expect(host.axElement("Review everywhere") != nil)
            #expect(try await host.waitForReviewPage() === web)
        }
    }

    @Test func reviewKeepsThePageWhenItsMachineGoesAway() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let peer = try await PeerReview(fixture)
            let view = WorkDetailView(window: peer.window, selection: peer.window.canvas)
            let (window, host) = Fixture.mount(view)
            defer { window.contentView = nil }
            let web = try await host.waitForReviewPage(title: "Reconnect review")
            _ = try await web.evaluateJavaScript("document.body.style.minHeight = 'calc(100vh + 800px)'")
            // SwiftUI can lay out the native view before WebKit receives its viewport.
            try await eventually("Review has a laid-out, scrollable viewport", timeout: .seconds(5)) {
                window.layoutIfNeeded()
                let viewport = try await web.evaluateJavaScript("""
                    [innerHeight, document.scrollingElement.scrollHeight - document.scrollingElement.clientHeight]
                    """)
                guard let dimensions = viewport as? [Int], dimensions.count == 2 else { return false }
                return dimensions[0] == Int(web.bounds.height) && dimensions[1] >= 400
            }
            let initial = try await web.evaluateJavaScript("scrollTo({top: 400, behavior: 'instant'}); scrollY")
            try #require(initial as? Int == 400)
            try await peer.disconnect()
            try await host.waitForAX(peer.notice)
            #expect(host.axElement("Page unavailable") == nil)
            #expect(host.axElement("Review unavailable on \(peer.name)") == nil)
            #expect(try await host.waitForReviewPage() === web)
            let offset = try await web.evaluateJavaScript("scrollY")
            #expect(offset as? Int == 400)
            try await peer.reconnect()
            try await eventually("Review recovers without Retry") {
                window.layoutIfNeeded()
                return host.axElement(peer.notice) == nil && host.axElement("Page unavailable") == nil
            }
            #expect(try await host.waitForReviewPage() === web)
            let restored = try await web.evaluateJavaScript("scrollY")
            #expect(restored as? Int == 400)
        }
    }

    @Test func workflowHistoryKeepsThePageWhenReturningFromAnEarlierRun() async throws {
        let primary = RunId(rawValue: "run_00000000000000000000000000000001")
        let earlier = RunId(rawValue: "run_00000000000000000000000000000002")
        let outage = CheckoutOutage()
        let query = RegistryQuery(serve: { read in
            try await outage.read(read)
            switch read {
            case .runLs(work: Fixture.work, machine: Fixture.machine, after: nil, limit: 20):
                return ReadOutput("""
                {"entries":[{"run_id":"\(primary.rawValue)","state":"waiting","sentence":"Duplicate primary"},
                            {"run_id":"run_00000000000000000000000000000003","state":"ended","sentence":"Previous run"}],
                 "next":"\(primary.rawValue)"}
                """)
            case .runLs(work: Fixture.work, machine: Fixture.machine, after: primary, limit: 20):
                return Fixture.earlierRuns
            case .runShow(earlier, work: Fixture.work, machine: Fixture.machine):
                let runs = try #require(try loadFixture("contract_run.json")["runs"] as? [[String: Any]])
                return ReadOutput(String(decoding: try JSONSerialization.data(withJSONObject: runs[1]), as: UTF8.self))
            default: throw RegistryQueryError("Unexpected history read \(read)")
            }
        })
        let (window, host) = Fixture.mount(WorkflowHistory(query: query, work: Fixture.work,
            machine: Fixture.machine, primary: primary) { Text("Current") } steps: { Text(verbatim: "Details for \($0.status.id.rawValue)") })
        defer { window.contentView = nil }
        try await host.waitForAX("Previous run")
        await outage.fail(.history)
        try await host.pressAX("Show more")
        try await host.waitForAX("History unavailable")
        #expect(host.axElement("Previous run") != nil)
        await outage.fail(nil)
        try await host.pressAX("Retry")
        #expect(host.axElement("Duplicate primary") == nil)
        try await host.pressAX("The one-off Flow finished.")
        try await host.waitForAX("Details for \(earlier.rawValue)")
        try await host.pressAX("Back to Workflow")
        try await host.waitForAX("The one-off Flow finished.")
        #expect(host.axElement("Show more") == nil)
    }

    @Test func sourceNumbersBlankLinesButNotTheFinalTerminator() throws {
        for (source, count) in [("a\nb\n", 2), ("\n", 1), ("a\n\n", 2), ("a\r\nb", 2)] {
            let view = try CodeSurface(source: source, path: "file.txt", line: nil).inspect()
            #expect(view.findAll(ViewType.HStack.self).count == count)
            _ = try view.find(text: String(count))
        }
    }

    @Test func sourceHighlightsTheCitedLineAndScrollsPastAShortFirstLine() async throws {
        let wide = String(repeating: "x", count: 120)
        let palette = LoopflowPalette.dark
        let surface = CodeSurface(source: "// Title\n\(wide)\n", path: "file.swift", line: 2, inset: Spacing.md)
            .environment(\.palette, palette)
        let code = try surface.inspect().find(text: wide)
        #expect(try code.foregroundStyleShapeStyle(Color.self) == palette.text)
        let row = try code.find(ViewType.HStack.self, relation: .parent)
        #expect(try row.background().color().value() == palette.selectionFill)

        try await expectHorizontalOverflow(surface, showing: wide)
    }

    @Test func changesKeepsWholeLinesAndHighlightsWordsPastTheChatLimit() async throws {
        let prefix = String(repeating: "x", count: 1_200)
        let diff = WorkspaceDiffSnapshot(baseCommit: "abc", headCommit: "def", path: "data", patch: """
            diff --git a/data b/data
            --- a/data
            +++ b/data
            @@ -1 +1 @@
            -\(prefix) old
            +\(prefix) new

            """, binary: false, truncated: false)
        let patch = CompanionPatch(diff)
        let palette = LoopflowPalette.dark
        let surface = DiffSurface(rows: patch.rows, maximum: patch.maximum, inset: Spacing.md)
            .environment(\.palette, palette)
        let view = try surface.inspect()
        for (word, fill) in [("old", palette.diffRemoved.word), ("new", palette.diffAdded.word)] {
            let code = try view.find(text: "\(prefix) \(word)")
            try expectHighlights(code, [(word, fill)])
        }

        try await expectHorizontalOverflow(surface, showing: "\(prefix) new")
    }

    private func expectHorizontalOverflow(_ surface: some View, showing line: String) async throws {
        var width: CGFloat = 0
        let measured = surface.onScrollGeometryChange(for: CGFloat.self) { $0.contentSize.width } action: { _, value in
            width = value
        }
        let (window, host) = Fixture.mount(measured, width: 600, height: 108)
        defer { window.contentView = nil }
        try await host.waitForAX(line)
        try await eventually {
            window.layoutIfNeeded()
            return width > host.bounds.width
        }
    }

    @Test func notedRangeSkipsRemovalsAndKeepsChangedWordsWhenPinned() async throws {
        let snapshot = try await Fixture.query().sessionTurnPatch(session: "chat", task: nil, machine: files.machine,
                                                              before: "abc", after: "def", path: Fixture.path)
        let patch = CompanionPatch(snapshot)
        let comments = ReviewComments()
        let removed = try #require(patch.rows.firstIndex { $0.old != nil && $0.new == nil })
        let added = removed + 1
        #expect(patch.anchor(at: 0) == nil)
        comments.select(path: "other.swift", side: .new, revision: "def", line: 4, extend: false)
        #expect(patch.selected(by: comments).isEmpty)
        patch.anchor(at: removed - 1)?.select(in: comments, extend: false)
        patch.anchor(at: added + 1)?.select(in: comments, extend: true)
        let selected = patch.selected(by: comments)
        #expect(selected == [removed - 1, added, added + 1])

        let palette = LoopflowPalette.dark
        for noted in [true, false] {
            let view = DiffSurface(rows: patch.rows, maximum: patch.maximum, cursor: added,
                                   selected: noted ? selected : []) { _ in }
                .environment(\.palette, palette)
            let code = try view.inspect().find(text: "    let connection = try await machine.connect()")
            let row = try code.find(ViewType.HStack.self, relation: .parent)
            let fill = try row.background().color().value()
            #expect(fill == (noted ? palette.keyboardFocus.opacity(0.24) : palette.selectionFill))
            try expectHighlights(code, [("let connection = ", palette.diffAdded.word)])
        }

        let file = try #require(patch.file)
        comments.draft = "Check both awaits."
        comments.pin(in: file)
        #expect(comments.selection == nil)
        #expect(patch.selected(by: comments) == selected)
        patch.anchor(at: removed)?.select(in: comments, extend: false)
        #expect(patch.selected(by: comments) == selected.union([removed]))
        comments.draft = "Keep this call."
        comments.pin(in: file)
        comments.insert(route: .terminal) { _ in true }
        #expect(comments.items.isEmpty)
        #expect(patch.selected(by: comments) == selected.union([removed]))
        let otherBase = try await Fixture.query().sessionTurnPatch(session: "chat", task: nil, machine: files.machine,
                                                              before: "other", after: "def", path: Fixture.path)
        #expect(CompanionPatch(otherBase).selected(by: comments) == selected)
    }

    private func workingPatch(_ lines: [String]) -> CompanionPatch {
        let patch = """
            diff --git a/data b/data
            --- a/data
            +++ b/data
            @@ -0,0 +1,\(lines.count) @@
            \(lines.map { "+" + $0 }.joined(separator: "\n"))

            """
        return CompanionPatch(.init(baseCommit: "abc", headCommit: nil, path: "data",
                                    patch: patch, binary: false, truncated: false))
    }

    @Test func sentNotesFollowTheirLinesInChangesUntilDismissed() async throws {
        let patch = workingPatch(["connect", "handshake", "resume"])
        let shifted = workingPatch(["wake", "connect", "handshake", "resume"])
        let rewritten = workingPatch(["connect", "retry", "resume"])
        let comments = ReviewComments()
        patch.anchor(at: 1)?.select(in: comments, extend: false)
        patch.anchor(at: 3)?.select(in: comments, extend: true)
        comments.draft = "Wait for the handshake."
        comments.pin(in: try #require(patch.file))
        #expect(patch.selected(by: comments) == [1, 2, 3])
        #expect(shifted.selected(by: comments) == [2, 3, 4])
        #expect(rewritten.selected(by: comments).isEmpty)
        comments.reconcile(path: "data", revision: shifted.after, file: shifted.file)
        #expect(ReviewComment.message(comments.items).contains("data:L2-4"))

        let chat = SessionChatModel(review: comments)
        chat.apply(.available(ChatTranscript(source: .read)))
        await chat.submit { _, _, _ in throw URLError(.networkConnectionLost) }
        #expect(comments.items.isEmpty)
        let request = try #require(chat.submissions.last)
        guard case .unconfirmed = request.state else { Issue.record("Expected unconfirmed delivery"); return }
        #expect(patch.selected(by: comments).isEmpty)
        chat.apply(.init(steerID: "stored", sentence: "Saved"), forRequest: request.id)
        #expect(patch.selected(by: comments) == [1, 2, 3])
        #expect(shifted.selected(by: comments) == [2, 3, 4])
        #expect(rewritten.selected(by: comments).isEmpty)
        chat.dismiss(request.id)
        #expect(patch.selected(by: comments).isEmpty)
    }

    @Test func repeatedLineStaysPinnedOnlyWhileItsPositionIsUnambiguous() throws {
        let patch = workingPatch(["}", "}"])
        let moved = workingPatch(["else", "}", "}"])
        let comments = ReviewComments()
        patch.anchor(at: 1)?.select(in: comments, extend: false)
        comments.draft = "Close this block."
        comments.pin(in: try #require(patch.file))
        comments.reconcile(path: "data", revision: patch.after, file: patch.file)
        #expect(!ReviewComment.message(comments.items).contains("lines since changed"))
        #expect(patch.selected(by: comments) == [1])
        comments.reconcile(path: "data", revision: moved.after, file: moved.file)
        #expect(ReviewComment.message(comments.items).contains("`data:L1` (after, working tree) · lines since changed"))
        #expect(moved.selected(by: comments).isEmpty)
    }

    @Test func windowsSharePinnedNotesAndConfirmedTintsAcrossChatAndSteer() async throws {
        try await withLiveFixture { first, _ in
            let store = first.store
            let work = try #require(store.projection.waiting.first?.work)
            let place = ViewAddress.Place.work(work)
            let second = store.window(for: WorkWindowID())
            for window in [first, second] { window.navigate(to: .init(place: place)) }
            let address = try #require(store.projection.chatSessions(for: place).first)
            let key = second.deck.transcriptKey(for: address, in: store.projection)
            let chat = await second.deck.transcripts.open(key, query: second.deck.query).model
            chat.apply(.available(ChatTranscript(source: .read)))
            let a = try #require(first.reviewComments(for: place))
            let b = try #require(second.reviewComments(for: place))
            let patch = workingPatch(["first", "second"])
            patch.anchor(at: 2)?.select(in: a, extend: false)
            a.draft = "Check this"
            #expect(b.draft == "Check this")
            a.pin(in: try #require(patch.file))

            #expect(patch.selected(by: b) == [2])
            #expect(second.composer(for: place).canSubmit(in: second))
            let field = WorkSessionComposerView(window: second, selection: place)
            _ = try field.inspect().find(text: "1 note goes with your next message")
            let message = ReviewComment.message(a.items)
            let actions = SessionChatActions(steer: { body, id, _ in
                #expect(body == message)
                #expect(a.items.isEmpty && b.items.isEmpty)
                #expect(patch.selected(by: a).isEmpty && patch.selected(by: b).isEmpty)
                return .init(steerID: id, sentence: "Saved")
            }, loadEarlier: {}, loadMore: { _ in }, retry: {}, openPullRequest: { _ in }, openLink: { _ in })
            let composer = ChatComposerView(model: chat, session: nil, actions: actions, jumpToQuote: { _ in })
            _ = try composer.inspect().find(text: message)
            await chat.submit(using: actions.steer)
            #expect(!first.composer(for: place).canSubmit(in: first))
            #expect(patch.selected(by: a) == [2] && patch.selected(by: b) == [2])
            store.close(second)
            #expect(a.sent.count == 1)
            chat.dismiss(try #require(chat.submissions.first?.id))
            #expect(patch.selected(by: a).isEmpty)
        }
    }

    @Test func reviewQueuesAreIsolatedByStoreDirectoryAndWork() async throws {
        try await withFixture { window, transport in
            let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let other = WorkStore(transport: transport, directory: directory, snapshot: nil)
            let place = ViewAddress.Place.work(Fixture.work)
            let notes = try #require(window.reviewComments(for: place))
            notes.items = [ReviewComment(pagePath: "plan.html", reference: "Check retry")]
            #expect(other.window().reviewComments(for: place)?.items.isEmpty == true)
            #expect(window.reviewComments(for: .work(WorkId("other")))?.items.isEmpty == true)
            let key = SessionTranscriptKey(machineId: nil, sessionId: "unbound", task: nil)
            let unbound = await window.deck.transcripts.open(key, query: window.deck.query)
            #expect(unbound.model.review == nil)
        }
    }

    @Test func wholeFileFollowsTheSelectedSideAndReviewNotesReanchor() async throws {
        let query = Fixture.query()
        let snapshot = try await query.sessionTurnPatch(session: "chat", task: nil, machine: files.machine,
                                                              before: "abc", after: "def", path: Fixture.path)
        let patch = CompanionPatch(snapshot)
        #expect(patch.hunks == [0])
        #expect(!patch.rows.contains { $0.text.hasPrefix("diff --git") })
        var position = DiffPosition(path: Fixture.path)
        position.moveHunk(1, in: patch)
        #expect(position.row == 0)
        let removed = try #require(patch.rows.firstIndex { $0.old != nil && $0.new == nil })
        #expect(patch.source(at: removed).revision == "abc")
        #expect(patch.source(at: removed).side == .old)
        let added = try #require(patch.rows.firstIndex { $0.old == nil && $0.new != nil })
        position.row = added
        position.whole = true
        let source = patch.source(at: position.row)
        #expect(source.revision == "def" && source.line == patch.rows[added].new)
        #expect(source.side == .new)
        position.whole = false
        #expect(position.row == added)
        let comments = ReviewComments()
        patch.anchor(at: added)?.select(in: comments, extend: false)
        patch.anchor(at: added + 1)?.select(in: comments, extend: true)
        let selection = try #require(comments.selection)
        #expect(selection.last == selection.first + 1)
        comments.draft = "Check both awaits."
        comments.pin(in: try #require(patch.file))
        comments.reconcile(path: Fixture.path, revision: "def", file: nil)
        #expect(ReviewComment.message(comments.items).contains("lines since changed"))
        comments.reconcile(path: Fixture.path, revision: "def", file: patch.file)
        #expect(!ReviewComment.message(comments.items).contains("lines since changed"))
    }

    @Test func compiledPageLinksStayRelative() {
        #expect(ReviewPageItem.isCompiledPath(".lf/scratch/review.html"))
        for invalid in ["plan.md", "raw.page.html", "../outside.html", "/absolute.html"] {
            #expect(!ReviewPageItem.isCompiledPath(invalid))
        }
    }
}

@MainActor
struct PeerReview {
    let window: WorkWindow
    private let transport: WorkFixtureTransport
    private let machine: String
    private let state: MachineState
    let name: String
    private let outage: CheckoutOutage

    init(_ fixture: WorkWindowSnapshotFixture) async throws {
        let store = try #require(fixture.page?.store)
        let transport = try #require(store.transport as? WorkFixtureTransport)
        let local = try #require(store.localMachineId)
        let peer = try #require(store.machines.keys.first { $0 != local })
        let sample = try WorkFixtureTransport.reviewWindow()
        let row = try #require(sample.landed.first)
        let wave = try #require(row.parentId)
        let page = try #require(sample.pages.first)
        let workspace = try #require(store.projection.workspace(.workspace(machineId: local, id: page.workspaceId)))
        try await transport.reportWorkspace(workspace.value, on: peer, for: page.workId)
        try await awaitWorkChange { store.projection.workspace(.workspace(machineId: peer, id: page.workspaceId)) != nil }
        let target = ViewAddress.Target.page(machineId: peer, workspace: page.workspaceId, path: page.path)
        let localReview = try WorkFixtureTransport.reviewWindow { $0["pages"] = [] }
        await transport.onReview { _, _, machine in machine == peer ? sample : localReview }
        let outage = CheckoutOutage()
        let query = CompanionFixture.query { try await outage.read($0) }
        window = store.fixtureWindow(for: WorkWindowID(), query: query)
        window.navigate(to: .init(place: .work(wave), target: target))
        self.transport = transport
        self.outage = outage
        machine = peer
        state = try #require(store.machines[peer]?.state)
        name = store.machineName(peer)
    }

    var notice: String { "\(name) is away; showing what was last read" }

    func disconnect() async throws {
        await outage.fail(.file)
        await transport.disconnect(machine)
        try await awaitWorkChange { !window.store.isLive(machine) }
    }

    func reconnect(fileFails: Bool = false) async throws {
        if !fileFails { await outage.fail(nil) }
        await transport.publishState(.live(value: state), to: machine)
        try await awaitWorkChange { window.store.isLive(machine) }
    }
}

private actor CheckoutOutage {
    enum Request { case changes, patch, file, folder, history }
    private var failed: Request?
    func fail(_ request: Request?) { failed = request }
    func read(_ read: ServedRead) throws {
        switch (failed, read) {
        case (.changes, .workspaceChanges), (.patch, .workspaceDiff), (.file, .workspaceFileRead),
             (.folder, .workspaceFilesLs), (.history, .runLs):
            throw RegistryQueryError("Offline")
        default: break
        }
    }
}

private actor CheckoutReadLog {
    private(set) var reads: [ServedRead] = []
    func append(_ read: ServedRead) { reads.append(read) }
}

enum CompanionFixture {
    static let designPage = ".lf/scratch/design.html"

    static var pageTranscript: ChatTranscript {
        let request = ChatItem(key: .init(sourceGen: "agent", recordLocator: "0", partOrdinal: 0),
                               content: .request(from: .person, body: ChatText("Show me the design.")))
        let command = ChatItem(key: .init(sourceGen: "agent", recordLocator: "1", partOrdinal: 0),
            content: .tool(name: "exec", effect: .runs, status: .completed,
                           subject: .init(kind: .command, text: "lf page show \(designPage)"),
                           input: nil, output: nil, duration: nil))
        let turn = ChatTurn(key: request.key, conversation: .init(harness: "codex", agentSessionID: "agent"),
                            state: .ended, items: [request, command])
        return ChatTranscript(source: .read, turns: [turn])
    }

    @MainActor static func mount<Content: View>(_ view: Content, width: CGFloat = 650,
                                                height: CGFloat = 760) -> (NSWindow, NSHostingView<Content>) {
        NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
        let window = NSWindow(contentRect: .init(x: 0, y: 0, width: width, height: height),
                              styleMask: .borderless, backing: .buffered, defer: false)
        let host = NSHostingView(rootView: view)
        window.contentView = host
        return (window, host)
    }

    static let earlierRuns = ReadOutput("""
        {"entries":[{"run_id":"run_00000000000000000000000000000002","state":"ended","sentence":"The one-off Flow finished."}],"next":null}
        """)
    static let workspace = WorkspaceId(rawValue: "ws_review")
    static let work = WorkId("work_review")
    static let machine = "home_studio"
    static let path = "Sources/Transport.swift"

    static let signature = "func reconnect(to machine: Machine) async throws -> Connection {"
    static let outsideHunk = "enum ConnectionError: Error {"
    static let source = """
        import Foundation

        \(signature)
            let connection = try await machine.connect()
            return try await connection.handshake()
        }
        """

    static func textFile(_ path: String, content: String) throws -> ReadOutput {
        let file = WorkspaceFileSnapshot(path: path, content: content, data: nil,
                                         state: .text, revision: "1", readOnlyReason: nil, sizeBytes: UInt64(content.utf8.count))
        return ReadOutput(try JSONEncoder().encode(file))
    }

    static func query(stage: WorkflowStage? = nil, turnDiffs: [SessionTurnDiff] = [], binary: Bool = false, truncated: Bool = false,
                      willRead: @escaping @Sendable (ServedRead) async throws -> Void = { _ in },
                      subscribeRead: (@Sendable (ServedRead) -> ServerWatch<ServerSubscriptionUpdate>)? = nil) -> RegistryQuery {
        @Sendable func diff(path: String?, base: String, head: String?) throws -> ReadOutput {
            let patch = """
                diff --git a/Sources/Transport.swift b/Sources/Transport.swift
                --- a/Sources/Transport.swift
                +++ b/Sources/Transport.swift
                @@ -1,5 +1,6 @@
                 import Foundation
                \u{20}
                 \(signature)
                -    try await machine.connect()
                +    let connection = try await machine.connect()
                +    return try await connection.handshake()
                 }
                """
            let diff = WorkspaceDiffSnapshot(baseCommit: base, headCommit: head, path: path,
                                             patch: binary ? "" : patch, binary: binary, truncated: truncated)
            return ReadOutput(try JSONEncoder().encode(diff))
        }

        return RegistryQuery(serve: { read in
            try await willRead(read)
            switch read {
            case .runLs: return earlierRuns
            case .sessionTurnDiffs: return ReadOutput(try JSONEncoder().encode(turnDiffs))
            case .workspaceFilesLs(_, _, ".", nil, _) where stage != nil:
                return ReadOutput("""
                    {"path":"","next_cursor":null,"entries":[{"path":".lf","kind":"directory"},
                    {"path":"Sources","kind":"directory"},{"path":"Tests","kind":"directory"},
                    {"path":"docs","kind":"directory"},{"path":"scripts","kind":"directory"},
                    {"path":"Package.swift","kind":"file"},{"path":"README.md","kind":"file"}]}
                    """)
            case .workspaceFilesLs(_, _, ".", nil, _):
                return ReadOutput("""
                    {"path":"","next_cursor":"next","entries":[{"path":"Sources","kind":"directory"},
                    {"path":"README.md","kind":"file"}]}
                    """)
            case .workspaceFilesLs(_, _, ".", "next", _):
                return ReadOutput("""
                    {"path":"","next_cursor":null,"entries":[{"path":"README.md","kind":"file"},
                    {"path":"Package.swift","kind":"file"}]}
                    """)
            case .workspaceFilesLs(_, _, "Sources", nil, _):
                return ReadOutput("""
                    {"path":"Sources","next_cursor":null,"entries":[{"path":"Sources/Transport.swift","kind":"file"},
                    {"path":"Sources/Welcome.swift","kind":"file"}]}
                    """)
            case .workspaceFileRead(_, _, let path, _, _) where path.hasSuffix(".html"):
                let stamp = path == designPage ? """
                    {"path":"\(path)","build_id":"design","controls":[{
                        "kind":"choice","id":"test","label":"Which case should we test first?",
                        "reference":"Reconnect review: ","options":[
                            {"value":"handshake","label":"Interrupted handshake","reply":"Interrupted handshake"},
                            {"value":"viewers","label":"Two viewers","reply":"Two viewers"}
                        ]
                    }]}
                    """ : "{}"
                let html = """
                    <!doctype html><title>Reconnect review</title>
                    \(ReviewPageBridge.stamp)\(stamp)</script>
                    <script>addEventListener("hashchange", () => { document.title = location.hash; });</script>
                    <style>html {color-scheme:light dark} body {margin:24px;font:16px/1.5 system-ui}
                    h1 {font-size:24px} h2 {font-size:18px;margin-top:32px}</style>
                    <h1>Reconnect review</h1>
                    <p>The laptop now waits for the server to acknowledge the conversation before sending its saved draft.</p>
                    <h2>Interrupted handshake</h2>
                    <p>Put the laptop offline while the second Mac stays connected. Wake it twice. The draft stays in the composer until the handshake completes.</p>
                    <h2>Two viewers</h2>
                    <p>Send once from the laptop. Both machines show the same message, with a single receipt.</p>
                    """
                return try textFile(path, content: html)
            case .sessionTurnFile(_, _, _, _, _, let side, path, _):
                let before = """
                    import Foundation

                    \(signature)
                        try await machine.connect()
                    }
                    """
                return try textFile(path, content: """
                    \(side == .old ? before : source)

                    \(outsideHunk)
                        case handshakeTimedOut
                        case disconnected
                    }
                    """)
            case .workspaceFileRead(_, _, path, _, _):
                return try textFile(path, content: source)
            case .workspaceChanges where stage == .kickoff:
                return ReadOutput("""
                    {"base_commit":"abc","head_commit":"abc",
                    "commits":[],"scratch":[],"scratch_truncated":false,"files":[]}
                    """)
            case .workspaceChanges:
                return ReadOutput("""
                    {"base_commit":"abc","head_commit":"def",
                    "commits":[],"scratch":[],"scratch_truncated":false,"files":[
                    {"path":"Sources/Transport.swift","old_path":null,"committed":false,"staged":false,
                    "unstaged":true,"untracked":false,"changes":1,"lines":{"added":2,"removed":1}},
                    {"path":"README.md","old_path":null,"committed":false,"staged":false,
                    "unstaged":true,"untracked":false,"changes":1,"lines":{"added":1,"removed":0}}]}
                    """)
            case .workspaceDiff(_, _, let path, let base, let head, _):
                return try diff(path: path, base: base, head: head)
            case .sessionTurnChanges:
                return ReadOutput("""
                    [{"path":"Sources/Transport.swift","old_path":null,"lines":{"added":2,"removed":1}}]
                    """)
            case .sessionTurnPatch(_, _, _, let before, let after, let path):
                return try diff(path: path, base: before, head: after)
            default:
                throw RegistryQueryError("Unexpected read \(read)")
            }
        }, subscribeRead: subscribeRead)
    }
}
#endif
