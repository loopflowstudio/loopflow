#if os(macOS)
import AppKit
import Foundation
import UniformTypeIdentifiers
import WebKit
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkDesktopNavigationTests {
    @Test func needsMeUsesLiveFleetEvidenceAndRollsUpCollapsedBranches() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let studio = try #require(snapshot.machines.first { $0.value.label == "Studio Mac" }?.key)
        var machines = snapshot.machines.mapValues { report in
            var live = report
            live.stateReach = .live
            return live
        }
        let laptop = try #require(machines.first { $0.value.label == "Laptop" }?.key)
        let reply = try #require(machines[laptop]?.state?.works.first)
        let failed = try #require(machines[studio]?.state?.works.first)
        let parent = try #require(works.first { $0.id == reply.workId }?.parentId)

        var remote = try #require(machines[studio]?.state)
        var body = try fields(remote)
        var execution = try fields(failed)
        var run = try fields(#require(failed.primaryRun))
        run["state"] = "failed"
        execution["primary_run"] = run
        execution["sentence"] = "Implement exited with status 1."
        execution["status"] = "stopped"
        execution["failed"] = true
        var interrupted = execution
        run["state"] = "interrupted"
        interrupted["primary_run"] = run
        interrupted["failed"] = false
        interrupted["work_id"] = works[5].id.rawValue
        interrupted["sentence"] = "Implement was interrupted."
        body["works"] = [execution, interrupted]
        remote = try decode(body)
        machines[studio]?.state = remote

        // The blocked landing takes precedence over the incident on this Machine.
        var local = try loadFixture("contract_machine_state.json")
        var rows = try #require(local["works"] as? [[String: Any]])
        rows[0]["checkpoints"] = []
        rows[0]["primary_run"] = NSNull()
        rows[0]["sentence"] = "Required checks did not pass."
        local["works"] = rows
        machines[laptop]?.state = try decode(local)

        let projection = WorkTreeProjection(works: works, machines: machines)
        #expect(projection.waiting.map(\.sentence) == ["Required checks did not pass."])
        #expect(projection.waiting.map(\.work) == [reply.workId])
        #expect(projection.status(for: failed.workId)?.failed == true)
        #expect(projection.status(for: works[5].id)?.status == .stopped)
        #expect(projection.status(for: works[5].id)?.failed == false)
        let waiting = PortfolioQuery(filter: .waiting)
        let expanded = projection.portfolioRows(waiting, active: reply.workId)
        #expect(expanded.filter { $0.execution != nil }.map(\.id) == [reply.workId])
        #expect(expanded.first { $0.id == parent }?.execution == nil)

        let collapsed = projection.portfolioRows(.init(expanded: Set(projection.branchPath(to: parent))), active: reply.workId)
        let group = try #require(collapsed.last)
        #expect(group.id == parent)
        #expect(group.hidesActive)
        #expect(group.execution?.value.status == .waiting)

        let stopped = PortfolioQuery(filter: .stopped, machine: studio)
        let filtered = projection.portfolioRows(stopped)
        #expect(Set(filtered.filter { $0.execution != nil }.map(\.id)) == [failed.workId, works[5].id])

        machines[studio]?.stateReach = .unreachable(lastSeenAt: remote.observedAt, reason: "offline")
        let cached = WorkTreeProjection(works: works, machines: machines)
        #expect(cached.waiting.map(\.work) == [reply.workId])
        #expect(cached.portfolioRows(.init(filter: .stopped)).isEmpty)
        #expect(cached.portfolioRows(.init(attendedOnly: true, attended: [failed.workId], machine: studio)).last?.id == failed.workId)
    }

    @Test func runningWorkWithoutAskCountsAsMoving() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let laptop = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
        var machine = try #require(snapshot.machines[laptop])
        var body = try loadFixture("contract_machine_state.json")
        var executions = try #require(body["works"] as? [[String: Any]])
        var run = try #require(executions[0]["primary_run"] as? [String: Any])
        run["state"] = "running"
        executions[0]["primary_run"] = run
        executions[0]["status"] = "working"
        executions[0]["sessions"] = []
        executions[0]["workspaces"] = []
        body["works"] = executions
        let state: MachineState = try decode(body)
        machine.state = state
        machine.stateReach = .live
        let work = try #require(state.works.first)

        let live = WorkTreeProjection(works: works, machines: [laptop: machine])
        #expect(live.portfolioRows(.init(filter: .working)).last?.id == work.workId)
        #expect(live.workingWorkCount == 1)
        #expect(live.waiting.isEmpty)

        machine.stateReach = .cached(at: nil)
        #expect(WorkTreeProjection(works: works, machines: [laptop: machine]).workingWorkCount == 0)
    }

    @Test func heldWorkAsksNothing() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let laptop = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
        var machine = try #require(snapshot.machines[laptop])
        var body = try loadFixture("contract_machine_state.json")
        var executions = try #require(body["works"] as? [[String: Any]])
        var run = try #require(executions[0]["primary_run"] as? [String: Any])
        run["state"] = "interrupted"
        executions[0]["primary_run"] = run
        executions[0]["status"] = "stopped"
        executions[0]["sentence"] = "Held here."
        body["works"] = executions
        let state: MachineState = try decode(body)
        machine.state = state
        machine.stateReach = .live
        let work = try #require(state.works.first)
        #expect(work.workspaces.contains { $0.ciIncident != nil })

        let projection = WorkTreeProjection(works: works, machines: [laptop: machine])
        #expect(projection.waiting.isEmpty)
        #expect(projection.portfolioRows(.init(filter: .waiting)).isEmpty)
        let rows = projection.portfolioRows(.init(filter: .stopped))
        let row = try #require(rows.last)
        #expect(row.id == work.workId)
        #expect(row.execution?.value.failed == false)
    }

    @Test("A checkpoint a parent's Session answers is Working")
    func parentAnsweredCheckpointAsksNothing() async throws {
        let (projection, work) = try await laptopProjection(status: "working", run: "waiting")
        #expect(projection.waitingItems(for: work).isEmpty)
        #expect(projection.portfolioRows(.init(filter: .working)).last?.id == work)
        #expect(projection.portfolioRows(.init(filter: .waiting)).isEmpty)
    }

    @Test("A running Run with a blocked landing is Waiting")
    func runningWorkThatAsksIsNotWorking() async throws {
        let (projection, work) = try await laptopProjection(status: "waiting", run: "running", keepingIncident: true)
        #expect(!projection.waitingItems(for: work).isEmpty)
        #expect(projection.workingWorkCount == 0)
        #expect(projection.portfolioRows(.init(filter: .waiting))
            .last?.id == work)
        #expect(projection.portfolioRows(.init(filter: .working)).isEmpty)
    }

    /// One live Laptop execution with the given Work and Run states.
    private func laptopProjection(status: String, run state: String,
                                  keepingIncident: Bool = false) async throws -> (WorkTreeProjection, WorkId) {
        let snapshot = await (try WorkFixtureTransport()).snapshot()
        let works = try #require(snapshot.work?.works)
        let laptop = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
        var machine = try #require(snapshot.machines[laptop])
        var body = try loadFixture("contract_machine_state.json")
        var executions = try #require(body["works"] as? [[String: Any]])
        var run = try #require(executions[0]["primary_run"] as? [String: Any])
        run["state"] = state
        executions[0]["primary_run"] = run
        executions[0]["status"] = status
        executions[0]["checkpoints"] = []
        if !keepingIncident { executions[0]["workspaces"] = [] }
        body["works"] = executions
        let decoded: MachineState = try decode(body)
        machine.state = decoded
        machine.stateReach = .live
        let work = try #require(decoded.works.first).workId
        return (WorkTreeProjection(works: works, machines: [laptop: machine]), work)
    }

    @Test(.timeLimit(.minutes(1)))
    func doneLoadsEndedWorkOnDemandAndRestoresSidebarPreferences() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let store = WorkStore(transport: fixture, directory: directory)
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }

            try await awaitWorkChange { store.projection.waiting.count == 1 }
            let checkpoint = try #require(store.projection.waiting.first)
            #expect(checkpoint.sentence == "Land the checked head?")
            #expect(store.navigationTargets == store.projection.topLevelIds.map(ViewAddress.Place.work))
            store.preferences.sidebarFilter.run = .waiting
            #expect(store.navigationTargets.last == .work(checkpoint.work))
            let index = try #require(store.navigationTargets.firstIndex(of: .work(checkpoint.work)))
            #expect(WorkAction.sidebar.perform(store))
            #expect(WorkAction.numbered[index].perform(store))
            #expect(store.canvas == .work(checkpoint.work))
            store.preferences.sidebarFilter.run = .done
            try await awaitWorkChange { store.sidebarEntries.last?.work.ended != nil }
            let ended = try #require(store.sidebarEntries.last)
            #expect(ended.work.title == "Retired fixture")
            #expect(!store.isAttended(ended.id))

            let parent = try #require(ended.work.parentId)
            #expect(store.preferences.expandedWork?.contains(parent) == true)
            store.toggleBranch(parent)
            #expect(store.navigationTargets.last == .work(ended.id))
            await store.flushPreferences()
            let relaunched = WorkStore(transport: fixture, directory: directory)
            #expect(relaunched.preferences == store.preferences)

            store.preferences.sidebarFilter.run = .all
            try await awaitWorkChange { store.projection.work(ended.id) == nil }
            #expect(store.navigationTargets.last == .work(parent))
            #expect(await fixture.workTreeScopes == [false, true, false])
        }
    }

    @Test func legacyPagesAndWindowRatiosSurviveRelaunch() throws {
        let decoder = JSONDecoder()
        for legacy in [#""ready""#, #""allWork""#, #"{"allWork":{}}"#] {
            #expect(try decoder.decode(ViewAddress.Place.self, from: Data(legacy.utf8)) == .portfolio)
        }
        let old = #"{"page":{"_0":{"workspace":{"machineId":"studio","id":"ws_review"}}}}"#
        let place = try decoder.decode(ViewAddress.Place.self, from: Data(old.utf8))
        #expect(place == .workspace(machineId: "studio", id: WorkspaceId(rawValue: "ws_review")))
        var preferences = DesktopPreferences(selection: place)
        preferences.primarySplitRatio = 0.55
        preferences.shellHeightRatio = 0.32
        preferences.zoomed = true
        let saved = try JSONEncoder().encode(preferences)
        #expect(try decoder.decode(DesktopPreferences.self, from: saved) == preferences)
    }

    @Test func reselectingTheCurrentPlaceKeepsTargetAndFocus() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            let place = store.canvas
            store.showCompanion(.workflow)
            let session = try #require(store.projection.retainedSessions.first)
            for focus in [PaneFocus.terminal(session), .checkpoint, .companion] {
                store.noteFocus(focus, on: place)
                let generation = store.navigationGeneration
                let visit = store.restoringVisit
                store.navigate(to: .init(place: place))
                #expect(store.visitFocus == focus)
                #expect(store.navigationGeneration == generation)
                #expect(store.restoringVisit == visit)
            }
            store.navigate(to: .init(place: place), focus: .composer)
            #expect(store.visitFocus == .composer && store.restoringVisit.target == .workflow())
        }
    }

    @Test func fileLinksSelectTheReportedCheckoutAndUpdateOneHistoryEntry() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            let report = try #require(store.projection.states.values.flatMap { $0 }.first {
                $0.value.workspaces.contains { $0.endedAt == nil }
            })
            let checkout = try #require(report.value.workspaces.first { $0.endedAt == nil })
            let work = report.value.workId
            store.navigate(to: .init(place: .work(work)))
            let visit = store.restoringVisit.id
            let url = try #require(URL(string: "loopflow://fixture/task/example?path=Sources/Main.swift&line=42"))
            let response = """
                [{"label":"File","url":"\(url)","markdown":"","fallback_argv":[],
                  "target":{"kind":"task","repo_path":"/example","task_id":"\(work.rawValue)",
                            "session":null,"execution_machine":"\(report.machine)","path":"Sources/Main.swift","line":42},
                  "conversation":"unknown","route":{"host":null,"reason":""}}]
                """
            let query = RegistryQuery(serve: { _ in ReadOutput(response) })
            try await store.openChatLink(url, using: query)
            let coldStore = WorkStore(transport: store.transport, directory: FileManager.default.temporaryDirectory,
                                      snapshot: nil)
            let machine = try #require(store.machines[report.machine])
            let state = try #require(machine.state)
            let rows = [MachineReading(machine: report.machine, label: machine.label, reading: .live(value: state))]
            let fleetJSON = try JSONEncoder().encode(FleetState(machines: rows, setAside: .known(repositories: [])))
            let coldQuery = RegistryQuery(serve: { read in
                if case .machinesState = read { return ReadOutput(String(decoding: fleetJSON, as: UTF8.self)) }
                return ReadOutput(response)
            })
            #expect(try await coldStore.resolveLink(url, using: coldQuery) == .init(place: .work(work),
                target: .file(machineId: report.machine, workspace: checkout.id,
                              path: "Sources/Main.swift", line: 42, revision: nil)))
            #expect(store.restoringVisit.id == visit)
            #expect(store.visitFocus == .companion)
            #expect(store.restoringVisit.target == .file(machineId: report.machine, workspace: checkout.id,
                                                         path: "Sources/Main.swift", line: 42, revision: nil))
            store.navigate(to: .init(place: .portfolio))
            store.step(.back)
            #expect(store.restoringVisit.id == visit && store.restoringVisit.target != nil)

            let remote = try #require(store.projection.unboundWorkspaces.first { $0.machine != store.localMachineId })
            let place = ViewAddress.Place.workspace(machineId: remote.machine, id: remote.value.id)
            let address = try store.fileAddress(in: place, machine: remote.machine, workspace: remote.value.id,
                                                path: remote.value.path + "/README.md", line: 7)
            #expect(address.target == .file(machineId: remote.machine, workspace: remote.value.id,
                                            path: "README.md", line: 7, revision: nil))
            for path in ["../escape", "/outside", "./", "src/../outside"] {
                #expect(throws: RegistryQueryError.self) {
                    try store.fileAddress(in: place, machine: remote.machine, workspace: remote.value.id, path: path, line: nil)
                }
            }
        }
    }

    @Test func terminalPathsOpenTheSameLineOnTheSessionsMachine() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            let checkouts = store.projection.unboundWorkspaces
            let local = try #require(checkouts.first { $0.machine == store.localMachineId })
            let remote = try #require(checkouts.first { $0.machine != store.localMachineId })
            let path = "swift/Loopflow/Models/TerminalHyperlink.swift"
            for checkout in [local, remote] {
                let place = ViewAddress.Place.workspace(machineId: checkout.machine, id: checkout.value.id)
                for target in [path + ":42", checkout.value.path + "/" + path + ":42:10",
                               "file://" + checkout.value.path + "/" + path + "#L42"] {
                    store.navigate(to: .init(place: place, target: .brief))
                    store.openTerminalLink(.init(target: target), in: place, machine: checkout.machine,
                                           workspace: checkout.value.id, query: fixture.deck.query)
                    #expect(store.visitFocus == .companion)
                    #expect(store.restoringVisit.target == .file(machineId: checkout.machine, workspace: checkout.value.id,
                                                                path: path, line: 42, revision: nil))
                }
            }

            let generation = store.navigationGeneration
            let foreign = "file://elsewhere.invalid" + local.value.path + "/AGENTS.md#L12"
            store.openTerminalLink(.init(target: foreign), in: store.canvas, machine: local.machine,
                                   workspace: local.value.id, query: fixture.deck.query)
            #expect(store.notices.current?.text == "File is on another Machine.")
            store.openTerminalLink(.init(target: "/outside/file"), in: store.canvas, machine: remote.machine,
                                   workspace: remote.value.id, query: fixture.deck.query)
            #expect(store.notices.current?.text == "This file is on \(store.machineName(remote.machine)).")
            store.openTerminalLink(.init(target: "./AGENTS.md:12"), in: store.canvas, machine: local.machine,
                                   workspace: nil, query: fixture.deck.query)
            #expect(store.notices.current?.text == "This file needs an active Workspace on \(store.machineName(local.machine)).")
            #expect(store.navigationGeneration == generation)
        }
    }

    @Test func terminalRevealsLocalFoldersAndOutsideFilesWithoutLeavingThePage() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: UUID().uuidString)
        let checkout = root.appending(path: "checkout")
        let folder = checkout.appending(path: "swift")
        try manager.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? manager.removeItem(at: root) }
        let outside = root.appending(path: "outside.txt")
        try Data("outside".utf8).write(to: outside)
        try manager.createSymbolicLink(at: checkout.appending(path: "escape"), withDestinationURL: root)

        let transport = try WorkFixtureTransport(workCount: 4)
        let local = await transport.localMachine()
        var snapshot = await transport.snapshot()
        var state = try fields(#require(snapshot.machines[local]?.state))
        var workspace = try fields(#require(snapshot.machines[local]?.state?.unboundWorkspaces.first))
        workspace["path"] = checkout.path
        state["unbound_workspaces"] = [workspace]
        snapshot.machines[local]?.state = try decode(state)
        let store = WorkStore(transport: transport, directory: root, snapshot: snapshot, localMachineId: local)
        let id = try #require(snapshot.machines[local]?.state?.unboundWorkspaces.first?.id)
        let generation = store.navigationGeneration
        var revealed: [String] = []
        func open(_ target: String) throws {
            guard case .file(let file) = TerminalHyperlink(target: target) else {
                Issue.record("Expected a terminal file link")
                return
            }
            try store.openTerminalFile(file, in: store.canvas, machine: local, workspace: id) { revealed.append($0.path) }
        }
        try open("./swift")
        try open(outside.path)
        #expect(throws: RegistryQueryError.self) { try open("./escape") }
        #expect(revealed == [folder, outside].map { $0.resolvingSymlinksInPath().path })
        #expect(store.navigationGeneration == generation)
    }

    @Test func olderDesktopPreferencesKeepTheirSelection() throws {
        let old = try JSONDecoder().decode(DesktopPreferences.self, from: Data("""
            {"selection":{"work":{"_0":"task_old"}}}
            """.utf8))
        #expect(old.visits.current.canvas.selection == .work(WorkId("task_old")))
        #expect(old.sidebarFilter == WorkSidebarFilter())
        #expect(old.expandedWork == nil)
    }

    @Test func readyVisitAndRunningFilterMigrateInSavedPreferences() throws {
        let id = "18572094-2FF9-4FFE-9FE3-A25F2511E786"
        let json = """
            {"sidebarFilter":{"run":"running","machine":"studio"},"sidebarCollapsed":true,
             "visits":{"visits":[{"id":"\(id)","canvas":{"ready":{}},"focus":{"page":{}},"scrollOffsetY":41}],
                       "trail":["\(id)"],"cursor":0}}
            """
        let decoder = JSONDecoder()
        let saved = try decoder.decode(DesktopPreferences.self, from: Data(json.utf8))
        #expect(saved.visits.current.canvas == .portfolio)
        #expect(saved.visits.current.scrollOffsetY == 41)
        #expect(saved.visits.current.focus == .companion)
        #expect(saved.sidebarFilter == WorkSidebarFilter(run: .working, machine: "studio"))
        #expect(saved.sidebarCollapsed)
        #expect(try decoder.decode(WorkStatusFilter.self, from: Data(#""any""#.utf8)) == .all)
        let persisted = try JSONEncoder().encode(saved)
        #expect(try decoder.decode(DesktopPreferences.self, from: persisted) == saved)
        #expect(!String(decoding: persisted, as: UTF8.self).contains("ready"))
    }

    @Test func historyRestoresPaneAndScrollAndKeepsRecentsOnANewBranch() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: fixture, directory: directory)
        let local = ViewAddress.Place.work(WorkId("task_local"))
        let remote = ViewAddress.Place.session(machineId: "studio", id: "session_remote")
        let checkout = ViewAddress.Place.workspace(machineId: "rental", id: WorkspaceId(rawValue: "ws_rental"))
        let pane = PaneFocus.terminal(.init(machine: "studio", id: "session_remote"))

        store.noteScroll(74, on: .portfolio)
        store.navigate(to: .init(place: local))
        store.noteFocus(.composer, on: local)
        store.noteScroll(345, on: local)
        store.navigate(to: .init(place: remote))
        store.noteFocus(pane, on: remote)
        store.noteScroll(82, on: remote)

        #expect(WorkAction.back.perform(store))
        #expect(store.canvas == local)
        #expect(store.restoringVisit.focus == .composer)
        #expect(store.restoringVisit.scrollOffsetY == 345)
        #expect(store.recent == [local, remote])

        store.step(.back)
        #expect(store.canvas == .portfolio)
        #expect(store.restoringVisit.scrollOffsetY == 74)
        store.step(.forward)
        store.step(.forward)
        #expect(store.canvas == remote)
        #expect(store.restoringVisit.focus == pane)
        #expect(store.restoringVisit.scrollOffsetY == 82)

        store.step(.back)
        store.navigate(to: .init(place: checkout))
        #expect(!store.canStep(.forward))
        #expect(store.recent == [checkout, local, remote])
        await store.flushPreferences()
        let relaunched = WorkStore(transport: fixture, directory: directory)
        #expect(relaunched.canvas == checkout)
        #expect(relaunched.recent == store.recent)
        relaunched.step(.back)
        #expect(relaunched.restoringVisit.scrollOffsetY == 345)
    }

    @Test func historyCapsVisitsAndDeduplicatesRecentTargets() throws {
        var log = WorkVisitLog()
        for index in 1...80 { log.record(WorkVisit(canvas: .work(.init("task_\(index)")))) }
        #expect(log.recent.count == 64)
        #expect(log.recent.last == .work(.init("task_17")))

        log.record(WorkVisit(canvas: .work(.init("task_75"))))
        #expect(log.recent.first == .work(.init("task_75")))
        #expect(log.recent.count == 63)
        #expect(try JSONDecoder().decode(WorkVisitLog.self, from: JSONEncoder().encode(log)) == log)
    }

    enum SwitcherFocus: CaseIterable {
        case web
        #if canImport(GhosttyKit)
        case terminal
        #endif
    }

    @Test(arguments: SwitcherFocus.allCases)
    func modifierReleaseCommitsWithTerminalOrWebFocus(focus: SwitcherFocus) throws {
        bootstrapLoopflowApp()
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: fixture, directory: directory)
        let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 300, height: 200),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let responder: NSView
        switch focus {
        case .web:
            let web = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
            responder = web
        #if canImport(GhosttyKit)
        case .terminal:
            responder = GhosttyMetalView(terminal: .session("fixture", machineId: "local"))
        #endif
        }
        window.contentView?.addSubview(responder)
        #expect(window.makeFirstResponder(responder))
        let monitor = WorkKeyMonitor.Coordinator(store: store)
        monitor.install(for: responder)
        defer { monitor.uninstall(); window.close() }

        let first = ViewAddress.Place.work(WorkId("task_first"))
        let second = ViewAddress.Place.session(machineId: "studio", id: "session_second")
        let third = ViewAddress.Place.workspace(machineId: "rental", id: WorkspaceId(rawValue: "ws_third"))
        store.navigate(to: .init(place: first))
        store.navigate(to: .init(place: second))
        store.navigate(to: .init(place: third))
        let tab = try event(.keyDown, flags: .control, text: "\t", code: 48)
        let reverse = try event(.keyDown, flags: [.control, .shift], text: "\u{19}", code: 48)
        let release = try event(.flagsChanged, flags: [], text: "", code: 59)
        let escape = try event(.keyDown, flags: .control, text: "\u{1b}", code: 53)

        #expect(monitor.handle(tab, in: window))
        #expect(store.switcher.highlighted == second)
        #expect(monitor.handle(reverse, in: window))
        #expect(store.switcher.highlighted == third)
        #expect(monitor.handle(reverse, in: window))
        #expect(store.switcher.highlighted == first)
        #expect(store.canvas == third)
        #expect(!monitor.handle(release, in: window))
        #expect(store.canvas == first)
        #expect(store.switcher.mode == nil)

        #expect(monitor.handle(tab, in: window))
        #expect(monitor.handle(escape, in: window))
        #expect(!monitor.handle(release, in: window))
        #expect(store.canvas == first)
        for boundary in [NSWindow.didResignKeyNotification, NSWindow.willBeginSheetNotification] {
            #expect(monitor.handle(tab, in: window))
            NotificationCenter.default.post(name: boundary, object: window)
            #expect(store.switcher.mode == nil)
            #expect(!monitor.handle(release, in: window))
            #expect(store.canvas == first)
        }

        let ordinaryM = try event(.keyDown, flags: [], text: "m", code: 46)
        #expect(!monitor.handle(ordinaryM, in: window))
        #expect(store.canvas == first)
    }

    @Test(.timeLimit(.minutes(1)))
    func waitingShortcutVisitsCheckpointAndLandingOnSeparateMachines() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let store = WorkStore(transport: fixture, directory: directory)
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.projection.waiting.count == 1 && store.machines.values.allSatisfy { $0.stateReach.isLive } }

            let reply = try #require(store.projection.waiting.first)
            let studio = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
            let workspace = try #require(store.projection.unboundWorkspaces.first { $0.machine == studio })
            try await fixture.reportWorkspace(workspace.value, on: studio, for: reply.work)
            try await awaitWorkChange { store.projection.waiting.count == 2 }

            let landing = try #require(store.projection.waiting.first { $0.machine == studio })
            #expect(landing.id == .landing(machine: studio, workspace: workspace.value.id))
            #expect(store.projection.waiting.allSatisfy { $0.work == reply.work })
            let waitingTrigger = try WorkTopBarView(store: store).inspect()
                .find(viewWithAccessibilityIdentifier: "work-waiting")
            _ = try waitingTrigger.find(text: "2")
            let waitingFilter = try WorkSidebarView(store: store).inspect().find(button: "Waiting")
            _ = try waitingFilter.find(text: "1")
            try waitingFilter.tap()
            #expect(store.preferences.sidebarFilter.run == .waiting)
            #expect(store.sidebarEntries.filter { $0.execution?.value.status == .waiting }.map(\.id) == [reply.work])
            store.navigate(to: .init(place: .portfolio))
            for item in store.projection.waiting + [store.projection.waiting[0]] {
                #expect(WorkAction.nextWaiting.perform(store))
                #expect(store.canvas == .work(reply.work))
                #expect(store.selectedWaitingItem == item.id)
                #expect(store.restoringVisit.focus == (item.id == landing.id ? .companion : .checkpoint))
            }
            await fixture.disconnect(studio)
            try await awaitWorkChange { store.projection.waiting.map(\.id) == [reply.id] }
            store.navigate(to: .init(place: .portfolio))
            store.openWaiting(landing)
            #expect(store.canvas == .portfolio)
            #expect(store.selectedWaitingItem == nil)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func sidebarBatchUnattendAndUndoYieldToTextTerminalAndWebFocus() async throws {
        bootstrapLoopflowApp()
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let store = WorkStore(transport: fixture, directory: directory)
        let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 300, height: 200),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let monitor = WorkKeyMonitor.Coordinator(store: store)
        let undo = try event(.keyDown, flags: .command, text: "z", code: 6)
        let portfolio = try event(.keyDown, flags: [], text: "m", code: 46)
        #expect(!monitor.handle(undo, in: window))

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.localMachineId != nil && store.machines.values.allSatisfy { $0.stateReach.isLive } }
            let works = try [4, 5, 6].map { index in
                try #require(store.projection.catalog.first { $0.work.shortName == "fixture-\(index)" }?.id)
            }
            for work in works { try #require(await store.setAttended(true, for: work)?.value == true) }
            store.reveal(works[0])
            let ordered = store.sidebarEntries.map(\.id)
            store.selectSidebarWork(works[0], ordered: ordered, extending: false, toggling: false)
            store.selectSidebarWork(works[2], ordered: ordered, extending: true, toggling: false)
            #expect(Set(store.sidebarSelection) == Set(works))
            store.selectSidebarWork(works[1], ordered: ordered, extending: false, toggling: true)
            #expect(Set(store.sidebarSelection) == [works[0], works[2]])
            await store.triage(.unattend)
            #expect(store.attendedWork.intersection(works) == [works[1]])
            #expect(store.sidebarSelection.isEmpty)
            #expect(store.canUndoTriage)

            let web = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
            var responders: [NSView] = [NSTextView(), web]
            #if canImport(GhosttyKit)
            responders.append(GhosttyMetalView(terminal: .session("fixture", machineId: "local")))
            #endif
            for responder in responders {
                window.contentView?.addSubview(responder)
                #expect(window.makeFirstResponder(responder))
                #expect(!monitor.handle(undo, in: window))
                #expect(!monitor.handle(portfolio, in: window))
                responder.removeFromSuperview()
            }
            #expect(window.makeFirstResponder(nil))
            let canvas = store.canvas
            #expect(monitor.handle(undo, in: window))
            try await awaitWorkChange { !store.triaging && Set(works).isSubset(of: store.attendedWork) }
            #expect(store.canvas == canvas)
            #expect(!monitor.handle(undo, in: window))
            #expect(monitor.handle(portfolio, in: window))
            #expect(store.canvas == .portfolio)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func batchLifecycleKeepsOnlySuccessfulCompletionsForUndo() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: fixture, directory: directory)
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.localMachineId.map(store.isLive) == true && store.projection.catalog.count == 250 }
            let first = try #require(store.projection.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let second = try #require(store.projection.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            try await awaitWorkChange { store.projection.status(for: first)?.status == .working }
            store.reveal(first)
            let ordered = store.sidebarEntries.map(\.id)
            @MainActor func selectBoth() {
                store.clearSidebarSelection()
                for work in [first, second] {
                    store.selectSidebarWork(work, ordered: ordered, extending: false, toggling: true)
                }
            }
            selectBoth()
            await store.triage(.pause)
            // Only the first Work has a current Run to pause.
            #expect(await fixture.triageWrites.map(\.work) == [first])
            #expect(!store.canUndoTriage)
            await fixture.handleTriageWrites { action, work in
                if action == "complete" && work == second { throw RegistryQueryError("There are open children.") }
            }
            selectBoth()
            await store.triage(.complete)
            #expect(store.sidebarSelection == [second])
            #expect(store.notices.current?.text == "Complete fixture-5 · There are open children.")
            await store.undoTriage()
            #expect(await fixture.triageWrites.filter { $0.action == "reopen" }.map(\.work) == [first])
            #expect(!store.canUndoTriage)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func sidebarDropsStayOnTheirWorkAndSyncToTheLiveSeat() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: fixture, directory: directory)
        var saves = await fixture.observeDraftUpdates().makeAsyncIterator()
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            let live = WorkTreeProjection.SessionAddress(machine: "home_00000000000000000000000000000001", id: "session_work_fixture")
            try await awaitWorkChange {
                store.projection.hasLiveSession(live)
                    && store.projection.catalog.contains { $0.work.shortName == "fixture-5" }
            }
            let work = try #require(store.projection.work(for: live))
            let local = try #require(store.projection.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            let link = try #require(URL(string: "https://example.com/design"))
            let file = directory.appending(path: "Screen capture.png")
            let text = "Take a look at this"
            let snippet = try #require(WorkDrop.load(NSItemProvider(object: text as NSString)))
            try await store.stageDrop(try await snippet.value, onto: work)
            #expect(store.canvas == .portfolio)
            #expect(store.notices.current?.text == "Staged in fixture-4 draft")
            let open = try #require(store.notices.current?.action)
            #expect(open.title == "Open")
            open.perform()
            #expect(store.canvas == .work(work))
            #expect(store.restoringVisit.focus == .composer)
            let save = try #require(await saves.next(isolation: MainActor.shared))
            #expect(save.session == live.id && save.text == text)
            #expect(save.seat == .installation(device: "Mac"))

            try await store.stageDrop(.url(link), onto: local)
            try await store.stageDrop(.url(file), onto: local)
            let draft = store.composer(for: .work(local))
            #expect(draft.draft == "\(link.absoluteString)\n\n\(file.absoluteString)")
            let invalid = try #require(URL(string: "javascript:alert(1)"))
            await #expect(throws: WorkDrop.Failure.unsupportedURL) { try await store.stageDrop(.url(invalid), onto: local) }
            await #expect(throws: WorkDrop.Failure.tooLarge) {
                try await store.stageDrop(.text(String(repeating: "é", count: 16_385)), onto: local)
            }
            let png = try #require(Data(base64Encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"))
            let provider = NSItemProvider()
            provider.registerDataRepresentation(forTypeIdentifier: UTType.png.identifier, visibility: .all) { reply in
                reply(png, nil)
                return nil
            }
            let image = try #require(WorkDrop.load(provider))
            try await store.stageDrop(try await image.value, onto: local)
            let savedImage = try #require(draft.draft.components(separatedBy: "\n\n").last.flatMap(URL.init(string:)))
            #expect(savedImage.isFileURL)
            #expect(try Data(contentsOf: savedImage) == png)

            store.composer(for: .work(work)).clear()
            let cleared = try #require(await saves.next(isolation: MainActor.shared))
            #expect(cleared.session == live.id && cleared.text.isEmpty)

            let waitingWork = try #require(store.projection.waiting.first?.work)
            let answering = store.composer(for: .work(waitingWork))
            answering.edit("An unsent steer", to: WorkSteerTarget(.work(workId: waitingWork), title: "Review", machine: nil))
            try await store.stageDrop(.text("Steer with this"), onto: waitingWork)
            #expect(answering.draft == "An unsent steer\n\nSteer with this")
        }
    }

    @Test func sidebarDropJoinsOnlyTheVisibleChatAndKeepsItsUnsentText() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: fixture, directory: directory)
        let work = WorkId("work")
        let composer = store.composer(for: .work(work))
        let chat = WorkTreeProjection.SessionAddress(machine: "studio", id: "shared")
        let other = WorkTreeProjection.SessionAddress(machine: "laptop", id: "shared")
        let model = SessionChatModel()
        model.draft = "Unsent text"
        let otherModel = SessionChatModel()
        composer.offerChatDropTarget(chat, host: UUID())
        try await store.stageDrop(.text("Look at this"), onto: work)

        await composer.consumePendingDrop(into: otherModel, at: other)
        #expect(otherModel.draft.isEmpty)
        await composer.consumePendingDrop(into: model, at: chat)
        await composer.consumePendingDrop(into: model, at: chat)
        #expect(model.draft == "Unsent text\n\nLook at this")
        #expect(composer.pendingDrop == nil && composer.draft.isEmpty)
    }

    @Test(.timeLimit(.minutes(1)))
    func chatWorkLinkOpensTheWorkOrItsExactSession() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: fixture, directory: directory)
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            let session = WorkTreeProjection.SessionAddress(
                machine: "home_00000000000000000000000000000001", id: "session_work_fixture")
            try await awaitWorkChange { store.projection.hasLiveSession(session) }
            let work = try #require(store.projection.work(for: session))
            let pageLink = try #require(URL(string: "loopflow://fixture/task/example"))
            let sessionLink = try #require(URL(string: pageLink.absoluteString + "?session=\(session.id)"))
            let response = """
                [{"label":"Example","url":"\(pageLink)","markdown":"","fallback_argv":[],
                  "target":{"kind":"task","repo_path":"/example","task_id":"\(work.rawValue)",
                            "session":"\(session.id)","execution_machine":"\(session.machine)","path":null,"line":null},
                  "conversation":"unknown","route":{"host":null,"reason":""}}]
                """
            let query = RegistryQuery(serve: { read in
                guard case .workLinkResolve = read else { throw RegistryQueryError("Expected a Work link") }
                return ReadOutput(response)
            })

            try await store.openChatLink(pageLink, using: query)
            #expect(store.canvas == .work(work))
            try await store.openChatLink(sessionLink, using: query)
            #expect(store.canvas == .session(machineId: session.machine, id: session.id))
        }
    }

    private func event(_ type: NSEvent.EventType, flags: NSEvent.ModifierFlags, text: String, code: UInt16) throws -> NSEvent {
        try #require(NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags, timestamp: 0,
                                    windowNumber: 0, context: nil, characters: text, charactersIgnoringModifiers: text,
                                    isARepeat: false, keyCode: code))
    }

    private func fields(_ value: some Encodable) throws -> [String: Any] {
        try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? [String: Any])
    }

    private func decode<Value: Decodable>(_ fields: [String: Any]) throws -> Value {
        try JSONDecoder().decode(Value.self, from: JSONSerialization.data(withJSONObject: fields))
    }
}
#endif
