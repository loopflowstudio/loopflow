#if os(macOS)
import AppKit
import Foundation
import UniformTypeIdentifiers
import WebKit
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowDesign
@testable import LoopflowMac

@MainActor
struct WorkDesktopNavigationTests {
    @Test func needsMeUsesLiveFleetEvidenceAndRollsUpCollapsedBranches() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let studio = try #require(snapshot.machines.first { $0.value.name == "Studio Mac" }?.key)
        var machines = snapshot.machines.mapValues { report in
            var live = report
            live.stateReach = .live
            return live
        }
        let laptop = try #require(machines.first { $0.value.name == "Laptop" }?.key)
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
        execution.setExecutionStatus(.stopped, failed: true)
        var interrupted = execution
        run["state"] = "interrupted"
        interrupted["primary_run"] = run
        interrupted.setExecutionStatus(.stopped)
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

        let projection = WorkTreeProjection(list: snapshot.work, machines: machines)
        #expect(projection.waiting.map(\.sentence) == ["Required checks did not pass."])
        #expect(projection.waiting.map(\.work) == [reply.workId])
        #expect(projection.status(for: failed.workId)?.failed == true)
        #expect(projection.status(for: works[5].id)?.status == .stopped)
        #expect(projection.status(for: works[5].id)?.failed == false)
        let waiting = PortfolioQuery(filter: .waiting)
        let expanded = projection.portfolioRows(waiting)
        #expect(expanded.filter { $0.execution != nil }.map(\.id) == [reply.workId])
        #expect(expanded.first { $0.id == parent }?.execution == nil)

        let collapsed = projection.sidebarEntries(.init())
        let group = try #require(collapsed.last)
        #expect(group.id == parent && group.expanded == nil)
        #expect(group.execution?.value.status == .waiting)
        #expect(projection.sidebarAncestor(of: reply.workId, in: .init()) == parent)
        for row in collapsed {
            let facts = row.activity.repositoryStatus(usage: nil)
            #expect(facts.map(\.text) == ["1 waiting", "1 failed", "1 stopped"])
            #expect(facts.map(\.tone) == [.warning, .failure, nil])
        }

        let stopped = PortfolioQuery(filter: .stopped, machine: studio)
        let filtered = projection.portfolioRows(stopped)
        #expect(Set(filtered.filter { $0.execution != nil }.map(\.id)) == [failed.workId, works[5].id])

        machines[studio]?.stateReach = .unreachable(lastSeenAt: remote.observedAt, reason: "offline")
        let cached = WorkTreeProjection(list: snapshot.work, machines: machines)
        #expect(cached.waiting.map(\.work) == [reply.workId])
        #expect(cached.portfolioRows(.init(filter: .stopped)).isEmpty)
        #expect(cached.portfolioRows(.init(attendedOnly: true, attended: [failed.workId], machine: studio)).last?.id == failed.workId)
    }

    @Test func workspaceSessionsKeepLocalMembershipAndPreferThePrimaryChat() async throws {
        let fixture = try WorkFixtureTransport()
        let laptop = await fixture.localMachine()
        let snapshot = await fixture.snapshot()
        var machine = try #require(snapshot.machines[laptop])
        let state = try #require(machine.state)
        let work = try #require(state.works.first)
        let workspace = try #require(work.workspaces.first)
        let primary = try #require(work.sessions.first)
        let loose = try #require(state.unboundSessions.first)
        var body = try fields(state)
        var row = try fields(work)
        var second = try fields(primary)
        second["id"] = "second"
        row["sessions"] = [second, try fields(primary)]
        body["works"] = [row]
        var unbound = try fields(loose)
        unbound["workspace_id"] = workspace.id.rawValue
        body["unbound_sessions"] = [unbound]
        machine.state = try decode(body) as MachineState
        machine.stateReach = .live

        let place = ViewAddress.Place.workspace(machineId: laptop, id: workspace.id)
        // A peer sorted first reports the same IDs. Only this Machine's primary can lead.
        let live = WorkTreeProjection(list: nil, machines: [laptop: machine, "another": machine])
        let expected = [primary.id, "second", loose.id].map { WorkTreeProjection.SessionAddress(machine: laptop, id: $0) }
        #expect(live.chatSessions(for: place) == expected)
        #expect(Set(live.liveSessions(for: place)) == Set(expected))

        let cached = WorkTreeProjection(list: nil, machines: [laptop: machine.cached])
        #expect(cached.liveSessions(for: place).isEmpty)
        #expect(cached.chatSessions(for: place).map(\.id) == ["second", primary.id, loose.id])
    }

    @Test(arguments: [false, true])
    func sessionCheckoutNarrowsLiveWorkspacesAndFallsBackWhenEnded(ended: Bool) async throws {
        let fixture = try WorkFixtureTransport()
        let machine = await fixture.localMachine()
        let state = try #require(await fixture.snapshot().machines[machine]?.state)
        let work = try #require(state.works.first)
        let bound = try #require(work.sessions.first)
        let unbound = try #require(state.unboundSessions.first)
        var fields = try fields(#require(state.unboundWorkspaces.first))
        if ended { fields["ended_at"] = 1_796_000_000 }
        let checkout: Workspace = try decode(fields)
        try await fixture.reportWorkspace(checkout, on: machine, for: work.workId)
        for session in [bound, unbound] {
            try await fixture.setSessionWorkspace(checkout.id, for: session.id, on: machine)
        }

        let projection = WorkTreeProjection(list: nil, machines: await fixture.snapshot().machines)
        let own = WorkspaceAddress(workspace: checkout.id, machine: machine)
        let fallback = WorkspaceAddress(workspace: try #require(work.workspaces.first?.id), machine: machine)
        #expect(projection.checkouts(for: .work(work.workId)).count == (ended ? 1 : 2))
        #expect(projection.checkouts(for: .session(machineId: machine, id: bound.id)) == [ended ? fallback : own])
        #expect(projection.checkouts(for: .session(machineId: machine, id: unbound.id)) == (ended ? [] : [own]))
    }

    @Test func boundChatReviewsAnUnboundWorkspaceFromEveryPlace() async throws {
        try await withLiveFixture(query: CompanionFixture.query()) { window, transport in
            let machine = await transport.localMachine()
            let state = try #require(window.store.machines[machine]?.state)
            let task = try #require(state.works.first?.workId)
            let session = try #require(state.unboundSessions.first)
            let checkout = try #require(state.unboundWorkspaces.first)
            let address = WorkTreeProjection.SessionAddress(machine: machine, id: session.id)
            let workspace = ViewAddress.Place.workspace(machineId: machine, id: checkout.id)
            try await transport.setSessionWorkspace(checkout.id, for: session.id, on: machine)
            try await transport.bindSession(session.id, on: machine, to: task)
            try await awaitWorkChange { window.store.projection.work(for: address) == task }

            let path = CompanionFixture.designPage
            let target = ViewAddress.Target.page(machineId: machine, workspace: checkout.id, path: path)
            let chat = try await sessionChat(window, for: address)
            chat.model.apply(.available(CompanionFixture.pageTranscript))
            let (mounted, host) = CompanionFixture.mount(chat)
            defer { mounted.contentView = nil }
            try await host.pressAX("Two viewers")
            #expect(window.deck.transcripts.reviewQueues[task].queued(onPage: path) == 1)
            #expect(host.axElement("Open") == nil)
            try await host.pressAX("Open full page")
            #expect(window.canvas == address.place)
            #expect(window.restoringVisit.target == target)
            try await expectViewersInReview(window)

            for place in [.work(task), workspace] {
                let actions = try await sessionChat(window, for: address, on: place).actions
                try #require(actions.pages).open(path)
                #expect(window.canvas == .work(task))
                #expect(window.restoringVisit.target == target)
                try await expectViewersInReview(window)
                if place == workspace {
                    window.step(.back)
                    #expect(window.canvas == workspace)
                }
                actions.openLink(.page(path: path, fragment: nil))
                #expect(window.canvas == .work(task))
                #expect(window.restoringVisit.target == target)
            }
        }
    }

    private func expectViewersInReview(_ window: WorkWindow) async throws {
        let (review, reader) = CompanionFixture.mount(WorkDetailView(window: window, selection: window.canvas))
        defer { review.contentView = nil }
        let web = try await reader.waitForReviewPage(title: "Reconnect review")
        let answer = try await web.callAsyncJavaScript("""
            const state = await window.webkit.messageHandlers.loopflow.postMessage({type:'ready', build_id:'design'})
            return state?.choices.test.value
            """, arguments: [:], in: nil, contentWorld: .page)
        #expect(answer as? String == "viewers")
    }

    @Test(arguments: [false, true])
    func chatQueuesPageChoicesWithTheWorkspaceOwner(sessionBound: Bool) async throws {
        try await withLiveFixture(query: CompanionFixture.query()) { window, transport in
            let machine = await transport.localMachine()
            let state = try #require(window.store.machines[machine]?.state)
            let session = try #require(state.unboundSessions.first)
            let checkout = try #require(state.works.first?.workspaces.first)
            let owner = try #require(checkout.workId)
            let other = try #require(window.store.projection.catalog.first { $0.work.shortName == "fixture-4" })
            let task = sessionBound ? other.id : nil
            let address = WorkTreeProjection.SessionAddress(machine: machine, id: session.id)
            try await transport.setSessionWorkspace(checkout.id, for: session.id, on: machine)
            if let task { try await transport.bindSession(session.id, on: machine, to: task) }
            try await awaitWorkChange {
                window.store.projection.session(address.place)?.value.workspaceId == checkout.id &&
                    window.store.projection.work(for: address) == task
            }

            let chat = try await sessionChat(window, for: address)
            let queues = window.deck.transcripts.reviewQueues
            #expect(chat.model.review === task.map { queues[$0] })
            let path = CompanionFixture.designPage
            chat.model.apply(.available(CompanionFixture.pageTranscript))
            let (mounted, host) = CompanionFixture.mount(chat)
            defer { mounted.contentView = nil }
            try await host.waitForAX("Two viewers")
            #expect(host.axElement("Open") == nil)
            try await host.pressAX("Two viewers")
            #expect(queues[owner].queued(onPage: path) == 1)
            if let task { #expect(queues[task].items.isEmpty) }
            let title = window.store.projection.title(for: .work(owner))
            try await host.waitForAX("1 note goes with your next message in \(title)")
            try await host.pressAX("Open")
            #expect(window.canvas == .work(owner))
            window.step(.back)
            #expect(window.canvas == address.place)
            try await host.pressAX("Open full page")
            #expect(window.canvas == .work(owner))
            #expect(window.restoringVisit.target == .page(machineId: machine, workspace: checkout.id, path: path))
            let destination = try #require(window.reviewComments(for: window.canvas))
            let pageState = try #require(destination.savedPageState(path: path, buildID: "design"))
            #expect(pageState["choices"]["test"]["value"] == .string("viewers"))
        }
    }

    @Test(arguments: [false, true])
    func sessionPageLinksOpenTheOwnerUnlessAlreadyInScope(bound: Bool) async throws {
        try await withFixture { window, transport in
            let machine = await transport.localMachine()
            let state = try #require(window.store.machines[machine]?.state)
            let work = try #require(state.works.first)
            let checkout = try #require(work.workspaces.first)
            let session = try #require(bound ? work.sessions.first : state.unboundSessions.first)
            let place = ViewAddress.Place.session(machineId: machine, id: session.id)
            let path = CompanionFixture.designPage

            window.navigate(to: .init(place: place, target: .files))
            window.openLink(.page(path: path, fragment: "topic:7"),
                            files: .workspace(place: place, machine: machine, workspace: checkout.id,
                                              asking: bound ? work.workId : nil))
            #expect(window.canvas == (bound ? place : .work(work.workId)))
            #expect(window.restoringVisit.target == .page(machineId: machine, workspace: checkout.id,
                                                          path: path, fragment: "topic:7"))
            if !bound {
                window.step(.back)
                #expect(window.canvas == place)
                #expect(window.restoringVisit.target == .files)
            }
        }
    }

    @Test func unboundPageWithoutAnOwnerLeavesSessionFilesOpen() async throws {
        try await withFixture { window, _ in
            let projection = window.store.projection
            let session = try #require(projection.unboundSessions.first)
            let place = ViewAddress.Place.session(machineId: session.machine, id: session.value.id)
            let checkout = try #require(projection.unboundWorkspaces.first { $0.machine == session.machine })
            window.navigate(to: .init(place: place, target: .files))
            let generation = window.navigationGeneration
            for workspace in [checkout.value.id, nil] {
                window.openLink(.page(path: CompanionFixture.designPage, fragment: nil),
                                files: .workspace(place: place, machine: session.machine, workspace: workspace, asking: nil))
                #expect(window.notices.current?.text == "Review pages need a Work.")
                #expect(window.canvas == place)
                #expect(window.restoringVisit.target == .files)
                #expect(window.navigationGeneration == generation)
            }
        }
    }

    @Test func crossBoundChatOpensTheWorkspaceOwnersPageAndForksOnTheSessionMachine() async throws {
        let fixture = try WorkFixtureTransport(workCount: 5)
        let local = await fixture.localMachine()
        let seed = await fixture.snapshot()
        let remote = try #require(seed.machines.keys.first { $0 != local })
        let state = try #require(seed.machines[local]?.state)
        let session = try #require(state.unboundSessions.first)
        let checkout = try #require(state.works.first?.workspaces.first)
        let owner = try #require(checkout.workId)
        let task = try #require(seed.machines[remote]?.state?.works.first?.workId)
        try await fixture.setSessionWorkspace(checkout.id, for: session.id, on: local)
        try await fixture.bindSession(session.id, on: local, to: task)
        var snapshot = await fixture.snapshot()
        let list = try #require(snapshot.work)
        var works = list.works
        let index = try #require(works.firstIndex { $0.id == task })
        var row = try fields(works[index])
        row["owner"] = ["person": "Maya", "machine_id": remote, "person_key": NSNull(), "person_id": NSNull()]
        works[index] = try decode(row)
        snapshot.work = WorkList(works: works, routes: list.routes, revisions: list.revisions)

        let path = CompanionFixture.designPage
        let query = RegistryQuery(serve: { read in
            #expect(read == .workspaceFileRead(checkout.id, machine: local, path: path, at: nil, maxBytes: 1024))
            return try CompanionFixture.textFile(path, content: "demo")
        }, operate: { operation in
            guard case .command(let write) = operation else { throw RegistryQueryError("Expected a fork command") }
            #expect(write == .sessionTurnFork(session: session.id, afterOID: "abc", task: task, machine: local))
            let answer = #"{"work":"child","identifier":"LOO-13","url":"loopflow://work/child"}"#
            return RawJSON(Data(answer.utf8))
        })
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: fixture, directory: directory, snapshot: snapshot, localMachineId: local)
        let window = store.fixtureWindow(query: query)
        let address = WorkTreeProjection.SessionAddress(machine: local, id: session.id)
        let workspace = ViewAddress.Place.workspace(machineId: local, id: checkout.id)
        let chat = try await sessionChat(window, for: address, on: workspace).actions
        let fork = try #require(chat.forkTurn)
        #expect(try await fork("abc").identifier == "LOO-13")

        let actions = try await sessionChat(window, for: address).actions
        let pages = try #require(actions.pages)
        #expect(try await pages.read(path, 1024).content == "demo")
        #expect(pages.destination?.title == store.projection.title(for: .work(owner)))
        pages.open(path)
        #expect(window.canvas == .work(owner))
        #expect(window.restoringVisit.target == .page(machineId: local, workspace: checkout.id, path: path))
    }

    @Test func runningWorkWithoutAskCountsAsMoving() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let laptop = try #require(snapshot.machines.first { $0.value.name == "Laptop" }?.key)
        var machine = try #require(snapshot.machines[laptop])
        var body = try loadFixture("contract_machine_state.json")
        var executions = try #require(body["works"] as? [[String: Any]])
        var run = try #require(executions[0]["primary_run"] as? [String: Any])
        run["state"] = "running"
        executions[0]["primary_run"] = run
        executions[0].setExecutionStatus(.working)
        executions[0]["sessions"] = []
        executions[0]["workspaces"] = []
        body["works"] = executions
        let state: MachineState = try decode(body)
        machine.state = state
        machine.stateReach = .live
        let work = try #require(state.works.first)

        let live = WorkTreeProjection(list: snapshot.work, machines: [laptop: machine])
        #expect(live.portfolioRows(.init(filter: .working)).last?.id == work.workId)
        #expect(live.activity(in: nil).working == 1)
        #expect(live.waiting.isEmpty)

        let cached = WorkTreeProjection(list: snapshot.work, machines: [laptop: machine.cached])
        #expect(cached.activity(in: nil).working == 0)
    }

    @Test func heldWorkAsksNothing() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let laptop = try #require(snapshot.machines.first { $0.value.name == "Laptop" }?.key)
        var machine = try #require(snapshot.machines[laptop])
        var body = try loadFixture("contract_machine_state.json")
        var executions = try #require(body["works"] as? [[String: Any]])
        var run = try #require(executions[0]["primary_run"] as? [String: Any])
        run["state"] = "interrupted"
        executions[0]["primary_run"] = run
        executions[0].setExecutionStatus(.stopped)
        executions[0]["sentence"] = "Held here."
        body["works"] = executions
        let state: MachineState = try decode(body)
        machine.state = state
        machine.stateReach = .live
        let work = try #require(state.works.first)
        #expect(work.workspaces.contains { $0.ciIncident != nil })

        let projection = WorkTreeProjection(list: snapshot.work, machines: [laptop: machine])
        #expect(projection.waiting.isEmpty)
        #expect(projection.portfolioRows(.init(filter: .waiting)).isEmpty)
        let rows = projection.portfolioRows(.init(filter: .stopped))
        let row = try #require(rows.last)
        #expect(row.id == work.workId)
        #expect(row.execution?.value.failed == false)
    }

    @Test("A checkpoint a parent's Session answers is Working")
    func parentAnsweredCheckpointAsksNothing() async throws {
        let (projection, work) = try await laptopProjection(status: .working, run: "waiting")
        #expect(projection.waitingItems(for: work).isEmpty)
        #expect(projection.portfolioRows(.init(filter: .working)).last?.id == work)
        #expect(projection.portfolioRows(.init(filter: .waiting)).isEmpty)
    }

    @Test("A running Run with a blocked landing is Waiting")
    func runningWorkThatAsksIsNotWorking() async throws {
        let (projection, work) = try await laptopProjection(status: .waiting, run: "running", keepingIncident: true)
        #expect(!projection.waitingItems(for: work).isEmpty)
        #expect(projection.activity(in: nil).working == 0)
        #expect(projection.portfolioRows(.init(filter: .waiting))
            .last?.id == work)
        #expect(projection.portfolioRows(.init(filter: .working)).isEmpty)
    }

    /// One live Laptop execution with the given Work and Run states.
    private func laptopProjection(status: WorkExecutionStatus, run state: String,
                                  keepingIncident: Bool = false) async throws -> (WorkTreeProjection, WorkId) {
        let snapshot = await (try WorkFixtureTransport()).snapshot()
        let laptop = try #require(snapshot.machines.first { $0.value.name == "Laptop" }?.key)
        var machine = try #require(snapshot.machines[laptop])
        var body = try loadFixture("contract_machine_state.json")
        var executions = try #require(body["works"] as? [[String: Any]])
        var run = try #require(executions[0]["primary_run"] as? [String: Any])
        run["state"] = state
        executions[0]["primary_run"] = run
        executions[0].setExecutionStatus(status)
        executions[0]["checkpoints"] = []
        if !keepingIncident { executions[0]["workspaces"] = [] }
        body["works"] = executions
        let decoded: MachineState = try decode(body)
        machine.state = decoded
        machine.stateReach = .live
        let work = try #require(decoded.works.first).workId
        return (WorkTreeProjection(list: snapshot.work, machines: [laptop: machine]), work)
    }

    @Test(.timeLimit(.minutes(1)))
    func doneLoadsEndedWorkOnDemandAndRestoresSidebarPreferences() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let workWindow = WorkStore(transport: fixture, directory: directory).window()
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await workWindow.store.observe() }
            defer { group.cancelAll() }

            try await awaitWorkChange { workWindow.store.projection.waiting.count == 1 }
            let checkpoint = try #require(workWindow.store.projection.waiting.first)
            #expect(checkpoint.sentence == "Land the checked head?")
            let wave = try #require(workWindow.store.projection.scopeParent(of: checkpoint.work))
            #expect(workWindow.sidebarEntries.map(\.title) == ["studio", "delivery"])
            workWindow.setScope(wave)
            workWindow.state.sidebarFilter.run = .waiting
            #expect(workWindow.sidebarEntries.last?.id == checkpoint.work)
            let index = try #require(workWindow.sidebarEntries.firstIndex { $0.id == checkpoint.work })
            #expect(WorkAction.sidebar.perform(workWindow))
            #expect(WorkAction.numbered[index].perform(workWindow))
            #expect(workWindow.canvas == .work(checkpoint.work))
            workWindow.state.sidebarFilter.run = .done
            try await awaitWorkChange { workWindow.sidebarEntries.last?.work.ended != nil }
            let ended = try #require(workWindow.sidebarEntries.last)
            #expect(ended.work.title == "Retired fixture")
            #expect(!workWindow.store.isAttended(ended.id))

            let parent = try #require(ended.work.parentId)
            let other = workWindow.store.window(for: WorkWindowID())
            other.reveal(ended.id)
            #expect(other.state.expandedWork?.contains(parent) == true)
            #expect(!other.sidebarEntries.contains { $0.id == ended.id })
            #expect(!other.store.projection.portfolioRows(other.portfolioQuery).contains { $0.id == ended.id })
            #expect(workWindow.state.expandedWork?.contains(parent) == true)
            workWindow.toggleBranch(parent)
            #expect(workWindow.sidebarEntries.last?.id == ended.id)
            await workWindow.store.preferences.flush()
            let relaunched = WorkStore(transport: fixture, directory: directory).window()
            #expect(relaunched.state == workWindow.state)

            workWindow.state.sidebarFilter.run = .all
            try await awaitWorkChange { workWindow.store.projection.work(ended.id) == nil }
            #expect(workWindow.scope == parent)
            #expect(workWindow.sidebarEntries.first?.id == checkpoint.work)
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
        var preferences = WorkWindowState(canvas: place)
        preferences.primarySplitRatio = 0.55
        preferences.shellHeightRatio = 0.32
        preferences.zoomed = true
        let saved = try JSONEncoder().encode(preferences)
        #expect(try decoder.decode(WorkWindowState.self, from: saved) == preferences)
    }

    @Test func reselectingTheCurrentPlaceKeepsTargetAndFocus() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let place = workWindow.canvas
            workWindow.showCompanion(.workflow)
            let session = try #require(workWindow.store.projection.retainedSessions.first)
            for focus in [PaneFocus.terminal(session), .checkpoint, .companion] {
                workWindow.noteFocus(focus, on: place)
                let generation = workWindow.navigationGeneration
                let visit = workWindow.restoringVisit
                workWindow.navigate(to: .init(place: place))
                #expect(workWindow.visitFocus == focus)
                #expect(workWindow.navigationGeneration == generation)
                #expect(workWindow.restoringVisit == visit)
            }
            workWindow.navigate(to: .init(place: place), focus: .composer)
            #expect(workWindow.visitFocus == .composer && workWindow.restoringVisit.target == .workflow())
        }
    }

    @Test func fileLinksSelectTheReportedCheckoutAndUpdateOneHistoryEntry() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let report = try #require(workWindow.store.projection.states.values.flatMap { $0 }.first {
                $0.value.workspaces.contains { $0.endedAt == nil }
            })
            let checkout = try #require(report.value.workspaces.first { $0.endedAt == nil })
            let work = report.value.workId
            workWindow.navigate(to: .init(place: .work(work)))
            let visit = workWindow.restoringVisit.id
            let url = try #require(URL(string: "loopflow://fixture/task/example?path=Sources/Main.swift&line=42"))
            let response = """
                [{"label":"File","url":"\(url)","markdown":"","fallback_argv":[],
                  "target":{"kind":"task","repo_path":"/example","repo_id":null,"task":null,"wave":null,
                            "task_id":"\(work.rawValue)",
                            "session":null,"execution_machine":"\(report.machine)","path":"Sources/Main.swift","line":42},
                  "conversation":"unknown","route":{"host":null,"reason":""}}]
                """
            let query = RegistryQuery(serve: { _ in ReadOutput(response) })
            try await workWindow.openChatLink(url, using: query)
            let coldStore = WorkStore(transport: workWindow.store.transport, directory: FileManager.default.temporaryDirectory,
                                      snapshot: nil)
            let machine = try #require(workWindow.store.machines[report.machine])
            let state = try #require(machine.state)
            let rows = [MachineReading(machine: report.machine, label: machine.name, reading: .live(value: state))]
            let fleetJSON = try JSONEncoder().encode(FleetState(machines: rows, setAside: .known(repositories: [])))
            let coldQuery = RegistryQuery(serve: { read in
                if case .machinesState = read { return ReadOutput(String(decoding: fleetJSON, as: UTF8.self)) }
                return ReadOutput(response)
            })
            #expect(try await coldStore.resolveLink(url, using: coldQuery) == .init(place: .work(work),
                target: .file(machineId: report.machine, workspace: checkout.id,
                              path: "Sources/Main.swift", line: 42, revision: nil)))
            #expect(workWindow.restoringVisit.id == visit)
            #expect(workWindow.visitFocus == .companion)
            #expect(workWindow.restoringVisit.target == .file(machineId: report.machine, workspace: checkout.id,
                                                         path: "Sources/Main.swift", line: 42, revision: nil))
            workWindow.navigate(to: .init(place: .portfolio))
            workWindow.step(.back)
            #expect(workWindow.restoringVisit.id == visit && workWindow.restoringVisit.target != nil)

            let remote = try #require(workWindow.store.projection.unboundWorkspaces.first { $0.machine != workWindow.store.localMachineId })
            let place = ViewAddress.Place.workspace(machineId: remote.machine, id: remote.value.id)
            let address = try workWindow.store.fileAddress(in: place, machine: remote.machine, checkout: remote.value,
                                                path: remote.value.path + "/README.md", line: 7)
            #expect(address.target == .file(machineId: remote.machine, workspace: remote.value.id,
                                            path: "README.md", line: 7, revision: nil))
            for path in ["../escape", "/outside", "./", "src/../../escape"] {
                #expect(throws: RegistryQueryError.self) {
                    try workWindow.store.fileAddress(in: place, machine: remote.machine, checkout: remote.value, path: path, line: nil)
                }
            }
        }
    }

    @Test func chatAndTerminalPathsOpenTheSameLineOnTheSessionsMachine() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let checkouts = workWindow.store.projection.unboundWorkspaces
            let local = try #require(checkouts.first { $0.machine == workWindow.store.localMachineId })
            let remote = try #require(checkouts.first { $0.machine != workWindow.store.localMachineId })
            let path = "swift/Loopflow/Models/TerminalHyperlink.swift"
            for checkout in [local, remote] {
                let place = ViewAddress.Place.workspace(machineId: checkout.machine, id: checkout.value.id)
                for link in [
                    TerminalHyperlink(path: path, line: 42),
                    TerminalHyperlink(target: path + ":42"),
                    TerminalHyperlink(target: checkout.value.path + "/" + path + ":42:10"),
                    TerminalHyperlink(target: "file://" + checkout.value.path + "/" + path + "#L42"),
                ] {
                    workWindow.navigate(to: .init(place: place, target: .brief))
                    workWindow.openLink(link, files: .workspace(place: place, machine: checkout.machine,
                                                                workspace: checkout.value.id, asking: nil))
                    #expect(workWindow.visitFocus == .companion)
                    #expect(workWindow.restoringVisit.target == .file(machineId: checkout.machine, workspace: checkout.value.id,
                                                                path: path, line: 42, revision: nil))
                }
            }

            let generation = workWindow.navigationGeneration
            let foreign = "file://elsewhere.invalid" + local.value.path + "/AGENTS.md#L12"
            workWindow.openLink(.init(target: foreign),
                                files: .workspace(place: workWindow.canvas, machine: local.machine,
                                                  workspace: local.value.id, asking: nil))
            #expect(workWindow.notices.current?.text == "File couldn’t be shown: File is on another Machine.")
            workWindow.openLink(.init(target: "/outside/file"),
                                files: .workspace(place: workWindow.canvas, machine: remote.machine,
                                                  workspace: remote.value.id, asking: nil))
            #expect(workWindow.notices.current?.text == "File couldn’t be shown: This file is on \(workWindow.store.machineName(remote.machine)).")
            workWindow.openLink(.init(target: "./AGENTS.md:12"),
                                files: .workspace(place: workWindow.canvas, machine: local.machine,
                                                  workspace: nil, asking: nil))
            #expect(workWindow.notices.current?.text == "File couldn’t be shown: This file needs an active Workspace on \(workWindow.store.machineName(local.machine)).")
            #expect(workWindow.navigationGeneration == generation)
        }
    }

    @Test func terminalLinksProbeTheSessionsMachineAndKeepTheLine() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let page = try #require(fixture.page)
            let store = page.store
            let work = try #require(store.projection.workID(for: page.canvas))
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let remote = try #require(store.projection.unboundWorkspaces.first { $0.machine != store.localMachineId })
            let workspace = remote.value.id
            let machine = remote.machine
            try await transport.reportWorkspace(remote.value, on: machine, for: work)
            try await eventually { store.activeCheckout(machine: machine, workspace: workspace)?.workId == work }
            let query = RegistryQuery(serve: { read in
                guard case .workspaceFileRead(_, _, let path, _, _) = read else {
                    throw RegistryQueryError("Unexpected read")
                }
                #expect(read == .workspaceFileRead(workspace, machine: machine, path: path, at: nil, maxBytes: 0))
                let state: WorkspaceFileState
                switch path {
                case "swift/Loopflow/Foo.swift", "swift/README.md", "swift/Package.swift", "rust/Cargo.toml":
                    state = .truncated
                case "swift/rust/loopflow/src/main.rs", "rust/rust/loopflow/src/main.rs", "swift/Cargo.toml":
                    state = .missing
                case "swift/offline.txt": throw RegistryQueryError("Machine unavailable")
                default: throw RegistryQueryError("Unexpected path \(path)")
                }
                let file = WorkspaceFileSnapshot(path: path, content: nil, data: nil,
                                                 state: state, revision: nil, readOnlyReason: nil, sizeBytes: 0)
                return ReadOutput(try JSONEncoder().encode(file))
            })
            let window = store.fixtureWindow(for: WorkWindowID(), query: query)
            @MainActor func click(_ target: String) {
                let link = TerminalHyperlink(target: target, transcript: transcriptWithDirectories("rust", "swift"),
                                             reportedDirectory: remote.value.path)
                window.openLink(link, files: .workspace(place: .work(work), machine: machine, workspace: workspace, asking: work))
            }
            for (target, path) in [("../AGENTS.md:42", "AGENTS.md"),
                                   ("./README.md:42", "swift/README.md"),
                                   ("./Package.swift:42", "swift/Package.swift"),
                                   ("Cargo.toml:42", "rust/Cargo.toml"),
                                   ("Loopflow/Foo.swift:42", "swift/Loopflow/Foo.swift"),
                                   ("rust/loopflow/src/main.rs:42", "rust/loopflow/src/main.rs")] {
                click(target)
                try await eventually {
                    window.restoringVisit.target == .file(machineId: machine, workspace: workspace,
                                                          path: path, line: 42, revision: nil)
                }
            }
            let generation = window.navigationGeneration
            click("../../outside.txt")
            #expect(window.notices.current?.text == "File couldn’t be shown: This link does not name a file inside the Workspace.")
            #expect(window.navigationGeneration == generation)
            click("./offline.txt")
            try await eventually { window.notices.current?.text == "File couldn’t be shown: Machine unavailable" }
            #expect(window.navigationGeneration == generation)
        }
    }

    @Test func fileLinksRevealLocalFoldersAndOutsideFilesWithoutLeavingThePage() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: UUID().uuidString)
        let checkout = root.appending(path: "checkout")
        let folder = checkout.appending(path: "swift")
        let nested = folder.appending(path: "Loopflow")
        try manager.createDirectory(at: nested, withIntermediateDirectories: true)
        defer { try? manager.removeItem(at: root) }
        let outside = root.appending(path: "outside.txt")
        try Data("outside".utf8).write(to: outside)
        try manager.createSymbolicLink(at: checkout.appending(path: "escape"), withDestinationURL: root)

        let transport = try WorkFixtureTransport(workCount: 4)
        let local = await transport.localMachine()
        let snapshot = await transport.snapshot()
        var values = try fields(#require(snapshot.machines[local]?.state?.unboundWorkspaces.first))
        values["path"] = checkout.path
        let workspace: Workspace = try decode(values)
        let workWindow = WorkStore(transport: transport, directory: root, snapshot: snapshot, localMachineId: local).window()
        let generation = workWindow.navigationGeneration
        var revealed: [String] = []
        func open(_ link: TerminalHyperlink) throws {
            guard case .file(let file) = link else {
                Issue.record("Expected a file link")
                return
            }
            try workWindow.openFileLink(file, in: workWindow.canvas, machine: local, checkout: workspace) { revealed.append($0.path) }
        }
        try open(.init(target: "./swift"))
        try open(TerminalHyperlink(target: "./Loopflow", directories: [folder.path]))
        try open(.init(target: "..", directories: [nested.path]))
        #expect(throws: RegistryQueryError.self) { try open(.init(target: "../../outside.txt", directories: [folder.path])) }
        try open(.init(path: outside.path, line: 7))
        #expect(throws: RegistryQueryError.self) { try open(.init(target: "./escape")) }
        #expect(revealed == [folder, nested, folder, outside].map { $0.resolvingSymlinksInPath().path })
        #expect(workWindow.navigationGeneration == generation)
    }

    @Test func repositoryScopePreservesSavedProjectsSpelling() throws {
        var window = WorkWindowState()
        window.portfolioRecords = .repositories
        let data = try JSONEncoder().encode(window)
        let fields = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(fields["portfolioScope"] as? String == "projects")
        let restored = try JSONDecoder().decode(WorkWindowState.self, from: data)
        #expect(restored.portfolioRecords == .repositories)
    }

    @Test func flatPreferencesMigrateToOneWindowWithSharedShellTabs() throws {
        let id = "18572094-2FF9-4FFE-9FE3-A25F2511E786"
        let json = """
            {"sidebarFilter":{"run":"running","machine":"studio"},"sidebarCollapsed":true,
             "shellTabs":[{"workspace":"ws_review","machine":"studio"},["first","second"]],
             "primarySplitRatio":0.55,"portfolioScope":"allRecords","expandedWork":["task_old"],
             "visits":{"visits":[{"id":"\(id)","canvas":{"ready":{}},"focus":{"page":{}},"scrollOffsetY":41}],
                       "trail":["\(id)"],"cursor":0}}
            """
        let decoder = JSONDecoder()
        let saved = try decoder.decode(DesktopPreferences.self, from: Data(json.utf8))
        let state = try #require(saved.windows.first)
        #expect(saved.windows.count == 1 && state.visits.current.scope == nil)
        #expect(state.visits.current.canvas == .portfolio)
        #expect(state.visits.current.scrollOffsetY == 41)
        #expect(state.visits.current.focus == .companion)
        #expect(state.sidebarFilter == WorkSidebarFilter(run: .working, machine: "studio"))
        #expect(state.sidebarCollapsed)
        #expect(!state.agentsExpanded)
        #expect(state.primarySplitRatio == 0.55 && state.portfolioRecords == .allRecords)
        #expect(state.expandedWork == [WorkId("task_old")])
        let checkout = WorkspaceAddress(workspace: WorkspaceId(rawValue: "ws_review"), machine: "studio")
        #expect(saved.shellTabs[checkout] == ["first", "second"])
        #expect(try decoder.decode(WorkStatusFilter.self, from: Data(#""any""#.utf8)) == .all)
        let persisted = try JSONEncoder().encode(saved)
        #expect(try decoder.decode(DesktopPreferences.self, from: persisted) == saved)
        #expect(!String(decoding: persisted, as: UTF8.self).contains("ready"))
    }

    @Test func historyRestoresPaneAndScrollAndKeepsRecentsOnANewBranch() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let workWindow = WorkStore(transport: fixture, directory: directory).window()
        let local = ViewAddress.Place.work(WorkId("task_local"))
        let remote = ViewAddress.Place.session(machineId: "studio", id: "session_remote")
        let checkout = ViewAddress.Place.workspace(machineId: "rental", id: WorkspaceId(rawValue: "ws_rental"))
        let pane = PaneFocus.terminal(.init(machine: "studio", id: "session_remote"))

        workWindow.noteScroll(74, on: .portfolio)
        workWindow.navigate(to: .init(place: local))
        workWindow.noteFocus(.composer, on: local)
        workWindow.noteScroll(345, on: local)
        workWindow.navigate(to: .init(place: remote))
        workWindow.noteFocus(pane, on: remote)
        workWindow.noteScroll(82, on: remote)

        #expect(WorkAction.back.perform(workWindow))
        #expect(workWindow.canvas == local)
        #expect(workWindow.restoringVisit.focus == .composer)
        #expect(workWindow.restoringVisit.scrollOffsetY == 345)
        #expect(workWindow.recent == [local, remote])

        workWindow.step(.back)
        #expect(workWindow.canvas == .portfolio)
        #expect(workWindow.restoringVisit.scrollOffsetY == 74)
        workWindow.step(.forward)
        workWindow.step(.forward)
        #expect(workWindow.canvas == remote)
        #expect(workWindow.restoringVisit.focus == pane)
        #expect(workWindow.restoringVisit.scrollOffsetY == 82)

        workWindow.step(.back)
        workWindow.navigate(to: .init(place: checkout))
        #expect(!workWindow.canStep(.forward))
        #expect(workWindow.recent == [checkout, local, remote])
        await workWindow.store.preferences.flush()
        let relaunched = WorkStore(transport: fixture, directory: directory).window()
        #expect(relaunched.canvas == checkout)
        #expect(relaunched.recent == workWindow.recent)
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
        Loopflow.bootstrapLoopflowApp()
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let workWindow = WorkStore(transport: fixture, directory: directory).window()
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
        let monitor = WorkKeyMonitor.Coordinator(workWindow: workWindow)
        monitor.install(for: responder)
        defer { monitor.uninstall(); window.close() }

        let first = ViewAddress.Place.work(WorkId("task_first"))
        let second = ViewAddress.Place.session(machineId: "studio", id: "session_second")
        let third = ViewAddress.Place.workspace(machineId: "rental", id: WorkspaceId(rawValue: "ws_third"))
        workWindow.navigate(to: .init(place: first))
        workWindow.navigate(to: .init(place: second))
        workWindow.navigate(to: .init(place: third))
        let tab = try event(.keyDown, flags: .control, text: "\t", code: 48)
        let reverse = try event(.keyDown, flags: [.control, .shift], text: "\u{19}", code: 48)
        let release = try event(.flagsChanged, flags: [], text: "", code: 59)
        let escape = try event(.keyDown, flags: .control, text: "\u{1b}", code: 53)

        #expect(monitor.handle(tab, in: window))
        #expect(workWindow.switcher.highlighted == second)
        #expect(monitor.handle(reverse, in: window))
        #expect(workWindow.switcher.highlighted == third)
        #expect(monitor.handle(reverse, in: window))
        #expect(workWindow.switcher.highlighted == first)
        #expect(workWindow.canvas == third)
        #expect(!monitor.handle(release, in: window))
        #expect(workWindow.canvas == first)
        #expect(workWindow.switcher.mode == nil)

        #expect(monitor.handle(tab, in: window))
        #expect(monitor.handle(escape, in: window))
        #expect(!monitor.handle(release, in: window))
        #expect(workWindow.canvas == first)
        for boundary in [NSWindow.didResignKeyNotification, NSWindow.willBeginSheetNotification] {
            #expect(monitor.handle(tab, in: window))
            NotificationCenter.default.post(name: boundary, object: window)
            #expect(workWindow.switcher.mode == nil)
            #expect(!monitor.handle(release, in: window))
            #expect(workWindow.canvas == first)
        }

        let ordinaryM = try event(.keyDown, flags: [], text: "m", code: 46)
        #expect(!monitor.handle(ordinaryM, in: window))
        #expect(workWindow.canvas == first)
    }

    @Test func nextWaitingOpensFailedCompletionInCompanion() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false, queued: true)
        try await withPalette(fixture.snapshot) { window, _ in
            let work = WorkId("cli")
            let target = WaitingItem.ID.completion(machine: "desk", work: work)
            for _ in window.store.projection.waiting {
                #expect(WorkAction.nextWaiting.perform(window))
                if window.selectedWaitingItem == target { break }
            }
            #expect(window.selectedWaitingItem == target)
            #expect(window.canvas == .work(work))
            #expect(window.restoringVisit.focus == .companion)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func waitingShortcutVisitsCheckpointAndLandingOnSeparateMachines() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let workWindow = WorkStore(transport: fixture, directory: directory).window()
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await workWindow.store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { workWindow.store.projection.waiting.count == 1 && workWindow.store.machines.values.allSatisfy { $0.stateReach.isLive } }

            let reply = try #require(workWindow.store.projection.waiting.first)
            let studio = try #require(workWindow.store.machines.first { $0.value.name == "Studio Mac" }?.key)
            let workspace = try #require(workWindow.store.projection.unboundWorkspaces.first { $0.machine == studio })
            try await fixture.reportWorkspace(workspace.value, on: studio, for: reply.work)
            try await awaitWorkChange { workWindow.store.projection.waiting.count == 2 }

            let landing = try #require(workWindow.store.projection.waiting.first { $0.machine == studio })
            #expect(landing.id == .landing(machine: studio, workspace: workspace.value.id))
            #expect(workWindow.store.projection.waiting.allSatisfy { $0.work == reply.work })
            let waitingTrigger = try WorkTopBarView(window: workWindow).inspect()
                .find(viewWithAccessibilityIdentifier: "work-waiting")
            _ = try waitingTrigger.find(text: "2")
            let waitingFilter = try WorkSidebarView(window: workWindow).inspect().find(button: "Waiting")
            _ = try waitingFilter.find(text: "1")
            try waitingFilter.tap()
            #expect(workWindow.state.sidebarFilter.run == .waiting)
            #expect(workWindow.sidebarEntries.map(\.title) == ["studio", "delivery"])
            workWindow.setScope(workWindow.store.projection.scopeParent(of: reply.work))
            #expect(workWindow.sidebarEntries.map(\.id) == [reply.work])
            workWindow.navigate(to: .init(place: .portfolio))
            for item in workWindow.store.projection.waiting + [workWindow.store.projection.waiting[0]] {
                #expect(WorkAction.nextWaiting.perform(workWindow))
                #expect(workWindow.canvas == .work(reply.work))
                #expect(workWindow.selectedWaitingItem == item.id)
                #expect(workWindow.restoringVisit.focus == (item.id == landing.id ? .companion : .checkpoint))
            }
            await fixture.disconnect(studio)
            try await awaitWorkChange { workWindow.store.projection.waiting.map(\.id) == [reply.id] }
            workWindow.navigate(to: .init(place: .portfolio))
            workWindow.openWaiting(landing)
            #expect(workWindow.canvas == .portfolio)
            #expect(workWindow.selectedWaitingItem == nil)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func sidebarBatchUnattendAndUndoYieldToTextTerminalAndWebFocus() async throws {
        Loopflow.bootstrapLoopflowApp()
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let workWindow = WorkStore(transport: fixture, directory: directory).window()
        let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 300, height: 200),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let monitor = WorkKeyMonitor.Coordinator(workWindow: workWindow)
        let undo = try event(.keyDown, flags: .command, text: "z", code: 6)
        let portfolio = try event(.keyDown, flags: [], text: "m", code: 46)
        let scopeUp = try event(.keyDown, flags: [.command, .numericPad], text: "\u{f700}", code: 126)
        #expect(!monitor.handle(undo, in: window))

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await workWindow.store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { workWindow.store.localMachineId != nil && workWindow.store.machines.values.allSatisfy { $0.stateReach.isLive } }
            let works = try [4, 5, 6].map { index in
                try #require(workWindow.store.projection.catalog.first { $0.work.shortName == "fixture-\(index)" }?.id)
            }
            for work in works { try #require(await workWindow.store.setAttended(true, for: work, notices: workWindow.notices)?.value.count == 1) }
            workWindow.setScope(workWindow.store.projection.scopeParent(of: works[0]))
            let ordered = workWindow.sidebarEntries.map(\.id)
            workWindow.selectSidebarWork(works[0], ordered: ordered, extending: false, toggling: false)
            workWindow.selectSidebarWork(works[2], ordered: ordered, extending: true, toggling: false)
            #expect(Set(workWindow.sidebarSelection) == Set(works))
            workWindow.selectSidebarWork(works[1], ordered: ordered, extending: false, toggling: true)
            #expect(Set(workWindow.sidebarSelection) == [works[0], works[2]])
            await workWindow.triage(.unattend, works: workWindow.sidebarSelection)
            #expect(workWindow.store.attendedWork.intersection(works) == [works[1]])
            #expect(workWindow.sidebarSelection.isEmpty)
            #expect(workWindow.canUndoTriage)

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
                #expect(!monitor.handle(scopeUp, in: window))
                responder.removeFromSuperview()
            }
            #expect(window.makeFirstResponder(nil))
            let canvas = workWindow.canvas
            #expect(monitor.handle(undo, in: window))
            try await awaitWorkChange { !workWindow.triaging && Set(works).isSubset(of: workWindow.store.attendedWork) }
            #expect(workWindow.canvas == canvas)
            #expect(!monitor.handle(undo, in: window))
            let scope = try #require(workWindow.scope)
            #expect(monitor.handle(scopeUp, in: window))
            #expect(workWindow.scope == workWindow.store.projection.scopeParent(of: scope))
            #expect(workWindow.sidebarCursor == scope)
            #expect(monitor.handle(portfolio, in: window))
            #expect(workWindow.canvas == .portfolio)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func batchLifecycleKeepsOnlySuccessfulCompletionsForUndo() async throws {
        try await withLiveFixture { workWindow, fixture in
            let first = try #require(workWindow.store.projection.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let second = try #require(workWindow.store.projection.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            let laptop = await fixture.localMachine()
            let peer = try #require(workWindow.store.machines.keys.first { $0 != laptop })
            await fixture.publishRoute(peer, for: first)
            try await awaitWorkChange { workWindow.store.projection.list?.routes[first] == peer }
            workWindow.setScope(workWindow.store.projection.scopeParent(of: first))
            let ordered = workWindow.sidebarEntries.map(\.id)
            @MainActor func selectBoth() {
                workWindow.clearSidebarSelection()
                for work in [first, second] {
                    workWindow.selectSidebarWork(work, ordered: ordered, extending: false, toggling: true)
                }
            }
            selectBoth()
            await workWindow.triage(.pause, works: workWindow.sidebarSelection)
            let writes = await fixture.triageWrites
            #expect(writes.map(\.work) == [first])
            #expect(writes.map(\.action) == [.pause(run: RunId(rawValue: "run_work_fixture"), on: peer)])
            #expect(workWindow.notices.current?.text == "fixture-5 couldn't be paused: Work is unavailable for this action.")
            #expect(!workWindow.canUndoTriage)
            await fixture.handleTriageWrites { action, work in
                if action == .complete && work == second { throw RegistryQueryError("The pull request has not merged.") }
            }
            selectBoth()
            await workWindow.triage(.complete, works: workWindow.sidebarSelection)
            #expect(workWindow.sidebarSelection == [second])
            #expect(workWindow.notices.current?.text == "fixture-5 couldn't be completed: The pull request has not merged.")
            await workWindow.undoTriage()
            #expect(await fixture.triageWrites.filter { $0.action == .reopen }.map(\.work) == [first])
            #expect(!workWindow.canUndoTriage)
        }
    }

    @Test(arguments: ["Retain queued drafts", "Resume after sleep"])
    func queuedLeafWithoutAShortNameUsesItsTitle(title: String) async throws {
        try await withLiveFixture(WorkFixtureTransport(stage: .kickoff)) { window, fixture in
            let leaf = try #require(window.store.projection.catalog.first { $0.work.title == title }?.id)
            await fixture.setPR(.open, for: [leaf])
            await window.triage(.complete, works: [leaf])
            #expect(window.notices.current?.text == "\(title): Completes when PR #1979 merges")
        }
    }

    @Test(arguments: [false, true])
    func queuedLeafStaysOpenAndSelectedAlongsideAParent(blocked: Bool) async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 9, branchSize: 1)) { window, fixture in
            let tree = window.store.projection
            let parent = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let leaf = try #require(tree.catalog.first { $0.work.shortName == "fixture-6" }?.id)
            await fixture.setPR(.open, for: blocked ? [leaf, parent] : [leaf])
            window.setScope(tree.scopeParent(of: parent))
            for id in [parent, leaf] {
                window.selectSidebarWork(id, ordered: window.sidebarEntries.map(\.id), extending: false, toggling: true)
            }
            await window.triage(.complete, works: window.sidebarSelection)
            if blocked {
                #expect(window.asking == nil)
                #expect(window.sidebarSelection == [parent, leaf])
                #expect(window.notices.current?.text.hasPrefix("fixture-4 couldn't be completed") == true)
            } else {
                await window.answer(try #require(window.asking), with: .rehome)
                #expect(window.sidebarSelection == [leaf])
                #expect(window.notices.current?.text == "fixture-6: Completes when PR #1979 merges")
            }
            #expect(await fixture.triageWrites.map(\.work) == (blocked ? [leaf] : [leaf, parent]))
            #expect(window.store.projection.work(leaf)?.isOpen == true)
            #expect(!window.canUndoTriage)
            #expect(window.notices.current?.action == nil)
        }
    }

    @Test func unmergedParentKeepsSelectionAndShowsTheRefusalWithoutAQuestion() async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 7, branchSize: 1)) { window, fixture in
            let tree = window.store.projection
            let parent = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            await fixture.setPR(.open, for: [parent])
            window.setScope(tree.scopeParent(of: parent))
            window.selectSidebarWork(parent, ordered: window.sidebarEntries.map(\.id), extending: false, toggling: true)
            await window.triage(.complete, works: window.sidebarSelection)
            #expect(window.asking == nil)
            #expect(
                window.notices.current?.text == "fixture-4 couldn't be completed: PR #1979 has not merged; merge it or abandon the Task"
            )
            #expect(window.sidebarSelection == [parent])
            #expect(await fixture.triageWrites.isEmpty)
        }
    }

    @Test func rowAbandonAsksOnlyAboutTheClickedWorkAndKeepsMarksOnCancel() async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 7)) { window, fixture in
            let tree = window.store.projection
            let clicked = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            window.setScope(tree.scopeParent(of: clicked))
            let ordered = window.sidebarEntries.map(\.id)
            let marked = Array(ordered.filter { $0 != clicked }.prefix(2))
            try #require(marked.count == 2)
            for id in marked {
                window.selectSidebarWork(id, ordered: ordered, extending: false, toggling: true)
            }

            let menu = window.rowMenu(for: .work(clicked))
            #expect(menu.last?.map(\.title) == ["Abandon Work…"])
            let abandon = try #require(menu.last?.first)
            try #require(abandon.enabled)
            #expect(abandon.help == nil)
            abandon.perform(window)
            try await awaitWorkChange { window.asking != nil }
            let question = try #require(window.asking)
            #expect(question.ending == .abandon)
            #expect(question.works.map(\.id) == [clicked])
            let busy = try #require(window.abandonAction(for: clicked))
            #expect(!busy.enabled && busy.help == "Another triage action is in progress.")
            try EndWorkSheet(window: window, question: question).inspect().find(button: "Cancel").tap()
            #expect(window.asking == nil)
            #expect(window.sidebarSelection == marked)
            #expect(await fixture.triageWrites.isEmpty)
        }
    }

    @Test func abandonIsHiddenForIneligibleWorkAndDisabledOnlyInMenusWhenOffline() async throws {
        let sample = try PortfolioFixture(largeCatalog: false) { records in
            records[3]["ended"] = ["at": 1, "reason": "completed"] as [String: Any]
            let index = try #require(records.firstIndex { $0["id"] as? String == "stale" })
            records[index]["owner"] = ["person": "Jack", "machine_id": "away",
                                       "person_key": NSNull(), "person_id": NSNull()]
        }
        try await withPalette(sample.snapshot, localMachineId: "desk") { window, palette in
            let offline = ViewAddress.Place.work(WorkId("stale"))
            let places: [ViewAddress.Place] = [
                .portfolio, .work(sample.list.works[1].id), .work(sample.list.works[3].id),
                .work(WorkId("outside")), offline,
                .workspace(machineId: "desk", id: WorkspaceId(rawValue: "ws_unbound")),
                .session(machineId: "desk", id: "session_unbound"),
            ]
            for place in places {
                let menu = window.rowMenu(for: place)
                if place == offline {
                    #expect(menu.first?.first?.enabled == false)
                    #expect(menu.first?.first?.help == "Attend · Away is offline.")
                    let abandon = try #require(menu.last?.first)
                    #expect(abandon.title == "Abandon Work…" && !abandon.enabled)
                    #expect(abandon.help == "Away is offline.")
                } else if case .work = place {
                    #expect(menu.count == 2)
                    #expect(menu.first?.map(\.title) == ["Attend"])
                } else {
                    #expect(menu.map { $0.map(\.title) } == [["Open in New Window"]])
                }
                window.navigate(to: .init(place: place))
                #expect(window.canvas == place)
                WorkAction.search.perform(window)
                palette.text = "abandon"
                #expect(!palette.rows.contains { $0.title == "Abandon Work…" })
                palette.cancel()
            }

            let id = WorkId("working")
            window.store.confirm(id, ended: true, at: Revisions(["planning": .max]))
            #expect(window.rowMenu(for: .work(id)).count == 2)
            #expect(!window.canTriage(.abandon, selection: [id]))
        }
    }

    @Test func openMenuPinsTheMachineItNamedEvenAfterTheRouteChanges() async throws {
        try await withLiveFixture { window, fixture in
            let store = window.store
            let laptop = await fixture.localMachine()
            let peer = try #require(store.machines.keys.first { $0 != laptop })
            let work = try #require(store.projection.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            await fixture.publishRoute(peer, for: work)
            try await awaitWorkChange { store.projection.list?.routes[work] == peer }
            let attend = try #require(window.rowMenu(for: .work(work)).first?.first)
            try #require(attend.enabled && attend.help?.contains("on Studio Mac.") == true)

            await fixture.publishRoute(laptop, for: work)
            try await awaitWorkChange { store.projection.list?.routes[work] == laptop }
            attend.perform(window)
            try await awaitWorkChange { store.isAttended(work) && store.canSetAttended(work) }
            #expect(store.holders(of: work) == [peer])
            #expect(await fixture.attendWrites.map(\.machine) == [peer])
        }
    }

    @Test func triageAndAttendanceDoNotRequireATeammatesMachineOnline() async throws {
        let sample = try PortfolioFixture(conductor: true, largeCatalog: false) { records in
            for (work, owner) in [("working", "away"), ("failed", "unknown"), ("intermediate", "away")] {
                let index = try #require(records.firstIndex { $0["id"] as? String == work })
                records[index]["owner"] = ["person": "Maya", "machine_id": owner,
                                           "person_key": NSNull(), "person_id": NSNull()]
            }
        }
        try await withPalette(sample.snapshot, localMachineId: "desk") { window, _ in
            for id in [WorkId("working"), WorkId("failed")] {
                #expect(window.canChangeAttendance(id))
                #expect(window.store.canApply(.unattend, to: id))
            }
            let claimed = WorkId("intermediate")
            let attend = try #require(window.rowMenu(for: .work(claimed)).first?.first)
            #expect(attend.enabled)
            #expect(attend.help == "Attend · Its checkpoints come to you on this Mac. Its conversation can answer for unattended Work beneath it.")
            for id in [WorkId("working"), WorkId("failed"), claimed] {
                #expect(window.abandonAction(for: id)?.enabled == true)
                #expect(window.canTriage(.complete, selection: [id]))
            }

            let stale = WorkId("stale")
            #expect(!window.canChangeAttendance(stale))
            #expect(window.store.attendanceHelp(stale) == "Attend · Away is offline.")
            // Away is a placement default. Nothing claims the Work there.
            #expect(window.abandonAction(for: stale)?.enabled == true)
            #expect(window.canTriage(.complete, selection: [stale]))
        }
    }

    @Test func abandonFollowsTheLiveHolderWhileCompleteRequiresThisMac() async throws {
        let sample = try PortfolioFixture(largeCatalog: false) { records in
            let index = try #require(records.firstIndex { $0["id"] as? String == "working" })
            records[index]["owner"] = ["person": "Jack", "machine_id": "desk",
                                       "person_key": NSNull(), "person_id": NSNull()]
        }
        try await withPalette(sample.snapshot, localMachineId: "away") { window, _ in
            let work = WorkId("working")
            #expect(!window.canTriage(.complete, selection: [work]))
            #expect(window.abandonAction(for: work)?.enabled == true)
            #expect(window.abandonAction(for: WorkId("intermediate"))?.help == "This Mac is offline.")
        }
    }

    @Test func childlessAbandonWritesOnlyEligibleWorkWithoutAnotherPreview() async throws {
        try await withLiveFixture { window, fixture in
            let tree = window.store.projection
            let work = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let repository = try #require(tree.ancestors(of: work).first { $0.isRepository })
            await window.triage(.abandon, works: [work])
            let cancelled = try #require(window.asking)
            #expect(!window.canTriage(.complete, selection: [work]))
            window.asking = nil

            await window.triage(.abandon, works: [repository.id, work])
            let question = try #require(window.asking)
            #expect(question.works.map(\.id) == [work])
            await window.answer(cancelled, with: nil)
            #expect(await fixture.triageWrites.isEmpty)
            await fixture.fail(.completion, with: RegistryQueryError("Unexpected second preview"))
            await fixture.handleTriageWrites { [weak window] _, id in
                await MainActor.run {
                    let action = window?.abandonAction(for: id)
                    #expect(action?.enabled == false)
                    #expect(action?.help == "Another triage action is in progress.")
                }
            }
            await window.answer(question, with: nil)
            let writes = await fixture.triageWrites
            #expect(writes.map(\.work) == [work])
            #expect(writes.first?.children == nil)
            #expect(window.notices.current == nil)
        }
    }

    @Test(arguments: [TaskChildPolicy.rehome, .abandon])
    func abandonIncludesUnmergedParentsAndWritesSelectedChildrenFirst(policy: TaskChildPolicy) async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 10, branchSize: 2)) { window, fixture in
            let tree = window.store.projection
            let parent = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let children = tree.children(of: parent).map(\.id)
            let selected = try #require(children.first)
            await fixture.setPR(.open, for: [parent])
            await window.triage(.abandon, works: [parent, selected])
            let question = try #require(window.asking)
            #expect(question.ending == .abandon)
            #expect(question.preview.parents.map(\.work.id) == [parent])
            #expect(question.preview.descendants == Array(children.dropFirst()))
            await window.answer(question, with: policy)
            let writes = await fixture.triageWrites
            let choice = TaskChildChoice(policy: policy, seen: question.preview.descendants)
            #expect(writes.map(\.work) == [selected, parent])
            #expect(writes.map(\.children) == [choice, choice])
            #expect(writes.allSatisfy { $0.action == .abandon })
            #expect(!window.canUndoTriage)
            #expect(window.notices.current == nil)
        }
    }

    @Test(arguments: [nil, ServerError(code: "conflict", failure: .sentence("Write refused"), data: .null),
                      WorkDesktopNavigationTests.openChildren])
    func abandonBatchReportsRetainedWorkEvenWhenAnotherWriteFails(failure: ServerError?) async throws {
        try await withLiveFixture { window, fixture in
            let tree = window.store.projection
            let first = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let second = try #require(tree.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            window.setScope(tree.scopeParent(of: first))
            let ordered = window.sidebarEntries.map(\.id)
            for id in [first, second] {
                window.selectSidebarWork(id, ordered: ordered, extending: false, toggling: true)
            }
            await fixture.setRetainedAbandon(for: [second])
            await fixture.handleTriageWrites { _, work in
                if work == first, let failure { throw failure }
            }
            await window.triage(.abandon, works: window.sidebarSelection)
            await window.answer(try #require(window.asking), with: nil)
            #expect(window.sidebarSelection == (failure == nil ? [] : [first]))
            #expect(window.notices.event?.text == "Server retained fixture-5")
            #expect(!window.canUndoTriage)
        }
    }

    @Test(arguments: [false, true])
    func abandonNoticeShowsRetainedCheckoutOutsideOpenWork(reportFirst: Bool) async throws {
        try await withLiveFixture { window, fixture in
            let machine = await fixture.localMachine()
            let tree = window.store.projection
            let work = try #require(tree.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            let other = try #require(tree.unboundWorkspaces.first { $0.machine != machine })
            try await fixture.reportWorkspace(other.value, on: other.machine, for: work)
            try await awaitWorkChange { window.store.projection.checkouts(for: .work(work)).count == 1 }
            func report() async throws -> Workspace {
                let checkout = try await fixture.reportRetirement(for: work, on: machine, needsPerson: true)
                try await awaitWorkChange { window.store.projection.checkouts(for: .work(work)).count == 2 }
                return checkout
            }
            await fixture.setRetainedAbandon(for: [work])
            await window.triage(.abandon, works: [work])
            let early = reportFirst ? try await report() : nil
            await window.answer(try #require(window.asking), with: nil)
            let show = try #require(window.notices.event?.action)
            #expect(show.title == "Show")
            let retained = if let early { early } else { try await report() }
            try await awaitWorkChange { window.store.projection.work(work) == nil }
            show.perform()
            let checkout = WorkspaceAddress(workspace: retained.id, machine: machine)
            #expect(window.canvas == checkout.place)
            #expect(window.companion(for: checkout.place).target == .brief)
            #expect(window.store.projection.checkouts(for: window.canvas) == [checkout])
        }
    }

    @Test(arguments: [false, true])
    func retiringWorkspaceShowsStatusInsteadOfActions(needsPerson: Bool) async throws {
        try await withLiveFixture { window, fixture in
            let machine = await fixture.localMachine()
            let work = try #require(window.store.projection.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            try await fixture.setWorkEnded(work, reason: needsPerson ? .abandoned : .completed)
            let checkout = try await fixture.reportRetirement(for: work, on: machine, needsPerson: needsPerson)
            let place = ViewAddress.Place.workspace(machineId: machine, id: checkout.id)
            try await awaitWorkChange { window.store.projection.workspace(place) != nil }
            let brief = try WorkDetailView(window: window, selection: place).inspect()
            _ = try brief.find(text: #require(checkout.retirement).sentence)
            #expect(brief.findAll(WorkspaceActionsView.self).isEmpty)
            #expect(!window.store.canOperateWorkspace(place))
            await #expect(throws: (any Error).self) { try await window.perform(.sync, on: place) }
        }
    }

    @Test(arguments: [false, true])
    func abandonWithoutCheckoutOffersShowOnlyForListedWork(includeEnded: Bool) async throws {
        try await withLiveFixture { window, fixture in
            if includeEnded {
                window.state.sidebarFilter.run = .done
                try await awaitWorkChange { window.store.projection.catalog.contains { $0.work.ended != nil } }
            }
            let work = try #require(window.store.projection.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            await fixture.setRetainedAbandon(for: [work])
            // Deliver the Work list change before the abandon receipt.
            await fixture.handleTriageWrites { [weak fixture, weak window] _, id in
                guard let window, let fixture else { return }
                try await fixture.setWorkEnded(id, reason: .abandoned)
                try await awaitWorkChange {
                    let listed = window.store.projection.work(id)
                    return includeEnded ? listed?.ended != nil : listed == nil
                }
            }
            await window.triage(.abandon, works: [work])
            await window.answer(try #require(window.asking), with: nil)
            let notice = try #require(window.notices.event)
            #expect((notice.action != nil) == includeEnded)
            if let show = notice.action {
                show.perform()
                #expect(window.canvas == .work(work))
            }
        }
    }

    @Test func abandonBatchCountsOnlyRetainedWork() async throws {
        try await withLiveFixture { window, fixture in
            let works = window.store.projection.catalog.filter {
                ["fixture-4", "fixture-5", "fixture-6"].contains($0.work.shortName)
            }
            await fixture.setRetainedAbandon(for: works.prefix(2).map(\.id))
            await window.triage(.abandon, works: works.map(\.id))
            await window.answer(try #require(window.asking), with: nil)
            #expect(await fixture.triageWrites.count == 3)
            #expect(window.notices.posted == 1)
            #expect(window.notices.event?.action == nil)
            #expect(window.notices.event?.text == "Canceled, but cleanup didn’t finish for 2 Work. Checkouts, branches or PRs may remain.")
        }
    }

    @Test func refusedAbandonWithoutRemainingChildrenDoesNotRetry() async throws {
        try await withLiveFixture { window, fixture in
            let tree = window.store.projection
            let work = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let other = try #require(tree.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            await window.triage(.complete, works: [other])
            #expect(window.canUndoTriage)
            await window.triage(.abandon, works: [work])
            #expect(!window.canUndoTriage)
            await fixture.handleTriageWrites { _, _ in throw Self.openChildren }
            await window.answer(try #require(window.asking), with: nil)
            #expect(window.asking == nil)
            #expect(window.notices.current?.text == "fixture-4 couldn't be abandoned: Open children")
            #expect(window.store.ended(work) == false)
            #expect(window.canUndoTriage)
            #expect(await fixture.triageWrites.map(\.work) == [other])
        }
    }

    @Test func freshlyMergedParentOpensTheChildQuestionOnRecheck() async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 7, branchSize: 1)) { window, fixture in
            let tree = window.store.projection
            let parent = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let child = try #require(tree.children(of: parent).first?.id)
            await fixture.setPR(.open, for: [parent])
            #expect(try await fixture.completionPreview([parent], ending: .complete).parents.isEmpty)
            await fixture.handleTriageWrites { [weak fixture] _, _ in
                await fixture?.setPR(.merged, for: [parent])
                throw Self.openChildren
            }
            await window.triage(.complete, works: [parent])
            let question = try #require(window.asking)
            #expect(question.preview.parents.map(\.work.id) == [parent])
            #expect(question.preview.descendants == [child])
            #expect(window.notices.current == nil)
            #expect(await fixture.triageWrites.isEmpty)
        }
    }

    @Test func mixedBatchAsksOnlyAboutTheParentThatCanComplete() async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 10, nestedTail: true, branchSize: 1)) { window, fixture in
            let tree = window.store.projection
            let blocked = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let other = try #require(tree.catalog.first { $0.work.shortName == "fixture-6" }?.id)
            await fixture.setPR(.open, for: [blocked])
            await window.triage(.complete, works: [blocked, other])
            let question = try #require(window.asking)
            #expect(question.preview.parents.map(\.work.id) == [other])
            await window.answer(question, with: .rehome)
            #expect(window.asking == nil)
            #expect(await fixture.triageWrites.map(\.work) == [other])
            #expect(
                window.notices.current?.text == "fixture-4 couldn't be completed: PR #1979 has not merged; merge it or abandon the Task"
            )
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func parentQuestionHoldsWholeSelectionAndOnlyLeavesAreUndoable() async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 10, branchSize: 2)) { window, fixture in
            let tree = window.store.projection
            let parent = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let leaf = try #require(tree.catalog.first { $0.work.shortName == "fixture-7" }?.id)
            window.setScope(tree.scopeParent(of: parent))
            for id in [parent, leaf] {
                window.selectSidebarWork(id, ordered: window.sidebarEntries.map(\.id), extending: false, toggling: true)
            }
            await window.triage(.complete, works: window.sidebarSelection)
            let question = try #require(window.asking)
            #expect(question.preview.parents.map(\.work.displayName) == ["fixture-4"])
            #expect(question.preview.parents.first?.children.map(\.displayName) == ["fixture-5", "fixture-6"])
            #expect(question.preview.moveTitle == "Move Children to delivery")
            #expect(!window.canTriage(.pause, selection: [parent]))
            window.asking = nil
            #expect(window.sidebarSelection == [parent, leaf])
            #expect(await fixture.triageWrites.isEmpty)

            await window.triage(.complete, works: window.sidebarSelection)
            await window.answer(question, with: .abandon) // A delayed click from the cancelled sheet.
            #expect(await fixture.triageWrites.isEmpty)
            await window.answer(try #require(window.asking), with: .abandon)
            #expect(window.asking == nil)
            #expect(window.sidebarSelection.isEmpty)
            #expect(window.notices.current?.text == "Completed fixture-4")
            #expect(window.notices.current?.action?.title == "Reopen")
            await window.undoTriage()
            let writes = await fixture.triageWrites
            #expect(writes.map(\.work) == [leaf, parent, leaf])
            let choice = TaskChildChoice(policy: .abandon, seen: question.preview.descendants)
            #expect(writes.map(\.children) == [choice, choice, nil])
            #expect(!window.canUndoTriage)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func nestedRehomeUsesTheSameAnswerForBothWrites() async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 10, nestedTail: true)) { window, fixture in
            let tree = window.store.projection
            let parent = try #require(tree.catalog.first { $0.work.shortName == "fixture-6" }?.id)
            let child = try #require(tree.children(of: parent).first?.id)
            let grandchild = try #require(tree.children(of: child).first?.id)
            await window.triage(.complete, works: [parent, child])
            let question = try #require(window.asking)
            #expect(question.preview.parents.first?.children.first?.id == grandchild)
            #expect(question.preview.openGrandchildren)
            #expect(question.preview.moveTitle == "Move Children to delivery")
            await fixture.handleTriageWrites { [weak fixture] action, id in
                if action == .complete, id == child { try await fixture?.moveWork(grandchild, to: parent) }
            }
            await window.answer(question, with: .rehome)
            #expect(window.asking == nil)
            #expect(!window.canUndoTriage)
            try #require(window.notices.current?.text == "Completed 2 parents")
            let choice = TaskChildChoice(policy: .rehome, seen: question.preview.descendants)
            #expect(await fixture.triageWrites.map(\.children) == [choice, choice])
            let reopen = try #require(window.notices.current?.action)
            reopen.perform()
            try await awaitWorkChange { window.store.ended(child) == false && window.store.ended(parent) == false }
            #expect(await fixture.triageWrites.map(\.work) == [child, parent, parent, child])
        }
    }

    nonisolated private static let openChildren = ServerError(
        code: "conflict", failure: .sentence("Open children"), data: .object(["reason": .string("open_children")])
    )

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func selectedChildCompletesFirstOrPromptsOnFailure(fail: Bool) async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 7, branchSize: 1)) { window, fixture in
            let tree = window.store.projection
            let parent = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let child = try #require(tree.children(of: parent).first?.id)
            await fixture.handleTriageWrites { _, id in
                guard fail else { return }
                if id == child { throw RegistryQueryError("The pull request has not merged.") }
                throw Self.openChildren
            }
            await window.triage(.complete, works: [parent, child])
            let writes = await fixture.triageWrites
            if fail {
                #expect(writes.isEmpty)
                #expect(window.asking?.preview.descendants == [child])
                #expect(window.notices.current?.text.contains("fixture-5") == true)
            } else {
                #expect(window.asking == nil)
                #expect(writes.map(\.work) == [child, parent])
                #expect(writes.allSatisfy { $0.children == nil })
                #expect(window.canUndoTriage)
            }
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func mixedDestinationsShareOneChoiceAndKeepTheFailureNotice() async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 10, nestedTail: true, branchSize: 1)) { window, fixture in
            let tree = window.store.projection
            let first = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let second = try #require(tree.catalog.first { $0.work.shortName == "fixture-6" }?.id)
            let repository = try #require(tree.ancestors(of: second).first { $0.isRepository })
            try await fixture.moveWork(second, to: repository.id)
            try await awaitWorkChange { window.store.projection.work(second)?.parentId == repository.id }
            await window.triage(.complete, works: [second])
            #expect(window.asking?.preview.moveTitle == "Move Children to Top Level")
            window.asking = nil
            await window.triage(.complete, works: [first, second])
            #expect(window.asking?.preview.parents.map(\.work.id) == [first, second])
            #expect(window.asking?.preview.moveTitle == "Move Children Up")
            await fixture.handleTriageWrites { _, work in
                if work == second { throw RegistryQueryError("Child is still running.") }
            }
            await window.answer(try #require(window.asking), with: .abandon)
            #expect(await fixture.triageWrites.map(\.work) == [first])
            #expect(window.notices.current?.text == "fixture-6 couldn't be completed: Child is still running.")
        }
    }

    @Test(arguments: [WorkEnding.complete, .abandon])
    func failedCompletionPreviewKeepsTheSelectionAndWritesNothing(ending: WorkEnding) async throws {
        try await withLiveFixture { window, fixture in
            let work = try #require(window.store.projection.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            window.setScope(window.store.projection.scopeParent(of: work))
            window.selectSidebarWork(work, ordered: window.sidebarEntries.map(\.id), extending: false, toggling: true)
            await fixture.fail(.completion, with: RegistryQueryError("Machine is offline."))
            await window.triage(.end(ending), works: window.sidebarSelection)
            #expect(window.sidebarSelection == [work])
            #expect(window.asking == nil)
            #expect(window.notices.current?.text.contains("Machine is offline.") == true)
            #expect(await fixture.triageWrites.isEmpty)
            #expect(window.canTriage(.end(ending), selection: [work]))
        }
    }

    @Test(arguments: [WorkEnding.complete, .abandon])
    func unseenGrandchildReopensOnlyTheParentAndPreservesUndoPolicy(ending: WorkEnding) async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 9, branchSize: 1)) { window, fixture in
            let tree = window.store.projection
            let parent = try #require(tree.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let child = try #require(tree.children(of: parent).first?.id)
            let leaf = try #require(tree.catalog.first { $0.work.shortName == "fixture-6" }?.id)
            let arriving = try #require(tree.catalog.first { $0.work.shortName == "fixture-7" }?.id)
            await fixture.setPR(.merged, for: [child])
            await window.triage(.end(ending), works: [parent, leaf])
            let original = try #require(window.asking)
            #expect(original.preview.allMerged)
            try await fixture.moveWork(arriving, to: child)
            await fixture.handleTriageWrites { _, id in
                if id == parent { throw Self.openChildren }
            }
            await window.answer(original, with: .abandon)
            let refreshed = try #require(window.asking)
            #expect(refreshed.ending == ending)
            #expect(refreshed.works.map(\.id) == [parent])
            #expect(!refreshed.preview.allMerged && refreshed.preview.openGrandchildren)
            #expect(window.notices.current == nil)
            window.asking = nil
            await window.undoTriage()
            #expect(await fixture.triageWrites.map(\.work) == (ending == .complete ? [leaf, leaf] : [leaf]))
        }
    }

    private func dropPNG() throws -> Data {
        try #require(Data(base64Encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"))
    }

    @Test func rejectedSidebarDropsLeaveNoImageBehind() async throws {
        try await withLiveFixture { workWindow, _ in
            let projection = workWindow.store.projection
            let local = try #require(projection.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            let invalid = try #require(URL(string: "javascript:alert(1)"))
            await #expect(throws: WorkDrop.Failure.unsupportedURL) { _ = try await workWindow.stageDrop(.url(invalid), onto: local) }
            await #expect(throws: WorkDrop.Failure.tooLarge) {
                _ = try await workWindow.stageDrop(.text(String(repeating: "é", count: 16_385)), onto: local)
            }
            let png = try dropPNG()
            try await workWindow.stageDrop(.image(png), onto: local)
            let draft = workWindow.composer(for: .work(local))
            let savedImage = try #require(URL(string: draft.draft))
            #expect(savedImage.isFileURL)
            #expect(try Data(contentsOf: savedImage) == png)
            let target = try #require(draft.draftTarget)
            draft.edit(String(repeating: "é", count: 16_384), to: target)
            await #expect(throws: WorkDrop.Failure.tooLarge) {
                _ = try await workWindow.stageDrop(.image(png), onto: local)
            }
            let images = try FileManager.default.contentsOfDirectory(atPath: savedImage.deletingLastPathComponent().path)
            #expect(images == [savedImage.lastPathComponent])
        }
    }

    @Test func mixedDropsKeepTheOpenActionAndTheDiagnostic() async throws {
        try await withLiveFixture { window, _ in
            let work = try #require(window.store.projection.catalog.first { $0.work.shortName == "fixture-5" }?.id)
            await window.stageDrops([Task { .text("Keep this") }, Task { throw RegistryQueryError(machine: "read: EIO") }],
                                    onto: work)
            let notice = try #require(window.notices.current)
            #expect(notice.text == "Staged in fixture-5 draft. Another item couldn’t be staged")
            #expect(notice.machine == "read: EIO")
            #expect(notice.action?.title == "Open")
        }
    }

    @Test func sidebarDropsPersistBeforeOpeningTheWork() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        var snapshot = await fixture.snapshot()
        for machine in snapshot.machines.keys { snapshot.machines[machine]?.stateReach = .live }
        let workWindow = WorkStore(transport: fixture, directory: directory, snapshot: snapshot).window()
        let projection = workWindow.store.projection
        let work = try #require(projection.waiting.first?.work)
        let local = try #require(projection.catalog.first { $0.work.shortName == "fixture-5" }?.id)
        let address = try #require(projection.primarySession(for: work))
        let sessions = projection.chatSessions(for: .work(work))
        let other = try #require(sessions.dropFirst().first)
        let panes = try #require(workWindow.deck.panes(for: .work(work), sessions: sessions))
        panes.openBeside(other, from: address)
        let key = workWindow.deck.transcriptKey(for: address, in: projection)
        let link = try #require(URL(string: "https://example.com/design"))
        let file = directory.appending(path: "Screen capture.png")
        let text = "Take a look at this"
        let snippet = try #require(WorkDrop.load(NSItemProvider(object: text as NSString)))
        try await workWindow.stageDrop(try await snippet.value, onto: work)
        let url = key.file(in: directory.appending(path: "session-chat-drafts"))
        let saved = try JSONDecoder().decode(SavedChatDraft.self, from: Data(contentsOf: url))
        #expect(saved.text == text)
        let id = try #require(saved.id)
        #expect(workWindow.composer(for: .work(work)).draft.isEmpty)

        try await workWindow.stageDrop(.url(link), onto: local)
        try await workWindow.stageDrop(.url(file), onto: local)
        let draft = workWindow.composer(for: .work(local))
        #expect(draft.draft == "\(link.absoluteString)\n\n\(file.absoluteString)")

        let png = try dropPNG()
        let provider = NSItemProvider()
        provider.registerDataRepresentation(forTypeIdentifier: UTType.png.identifier, visibility: .all) { reply in
            reply(png, nil)
            return nil
        }
        let image = try #require(WorkDrop.load(provider))
        try await workWindow.stageDrop(.url(link), onto: work)
        try await workWindow.stageDrop(.url(file), onto: work)
        await workWindow.stageDrops([image], onto: work)
        #expect(workWindow.canvas == .portfolio)
        #expect(workWindow.notices.current?.text == "Staged in \(projection.title(for: .work(work))) draft")
        let reopened = WorkStore(transport: fixture, directory: directory, snapshot: snapshot).window()
        let restored = await reopened.deck.transcripts.open(key, query: reopened.deck.query)
        let parts = restored.model.draft.components(separatedBy: "\n\n")
        #expect(Array(parts.dropLast()) == [text, link.absoluteString, file.absoluteString])
        let imageURL = try #require(parts.last.flatMap(URL.init(string:)))
        #expect(try Data(contentsOf: imageURL) == png)
        #expect(restored.model.draftID == id)
        #expect(reopened.composer(for: .work(local)).draft.isEmpty)

        workWindow.deck.setMode(.tui, for: address, model: nil)
        let open = try #require(workWindow.notices.current?.action)
        #expect(open.title == "Open")
        open.perform()
        #expect(workWindow.canvas == .work(work))
        #expect(workWindow.restoringVisit.focus == .composer)
        #expect(workWindow.deck.mode(for: address) == .chat)
        #expect(workWindow.deck.existingPanes(for: .work(work))?.focused == address)
    }

    @Test(arguments: [false, true])
    func sidebarDropJoinsSavedDraftWithoutOverwritingUnreadableStorage(damaged: Bool) async throws {
        try await withLiveFixture { window, _ in
            let projection = window.store.projection
            let work = try #require(projection.waiting.first?.work)
            let selection = ViewAddress.Place.work(work)
            let sessions = projection.chatSessions(for: selection)
            let first = try #require(sessions.first)
            let second = try #require(sessions.dropFirst().first)
            let panes = try #require(window.deck.panes(for: selection, sessions: sessions))
            panes.openBeside(second, from: first)
            window.navigate(to: .init(place: selection))
            let key = window.deck.transcriptKey(for: second, in: projection)
            let directory = window.store.imageDirectory.deletingLastPathComponent()
            let url = key.file(in: directory.appending(path: "session-chat-drafts"))
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            let saved = try JSONEncoder().encode(SavedChatDraft(id: "D1", text: "v1", confirmed: true))
            let corrupt = Data("damaged".utf8)
            try (damaged ? corrupt : saved).write(to: url)
            let composer = window.composer(for: selection)
            composer.edit("carry", to: WorkSteerTarget(.work(workId: work), title: "Review", machine: nil))
            await window.stageDrops([Task { .text("v2") }], onto: work)
            let transcript = try #require(window.deck.transcripts.store(for: key))
            #expect(window.deck.transcripts.store(for: window.deck.transcriptKey(for: first, in: projection)) == nil)
            #expect(composer.draft.isEmpty)
            if damaged {
                let warning = try #require(transcript.draftFile.warning)
                #expect(window.notices.current?.text.contains(warning) == true)
                #expect(try Data(contentsOf: url) == corrupt)
                try saved.write(to: url)
                transcript.draftFile.retryStorage()
            }
            let joined = try JSONDecoder().decode(SavedChatDraft.self, from: Data(contentsOf: url))
            #expect(joined.text == (damaged ? "carry\n\nv2\n\nv1" : "v1\n\ncarry\n\nv2"))
            #expect(joined.id == "D1" && !joined.confirmed)
            await #expect(throws: WorkDrop.Failure.tooLarge) {
                _ = try await window.stageDrop(.text(String(repeating: "é", count: 16_384)), onto: work)
            }
            #expect(transcript.model.draft == joined.text)
        }
    }

    @Test(arguments: [false, true])
    func unopenedStepLeavesItsDropWithTheWork(endsBeforeOpen: Bool) async throws {
        try await withLiveFixture { window, fixture in
            let projection = window.store.projection
            let work = try #require(projection.catalog.first { $0.work.shortName == "fixture-4" }?.id)
            let selection = ViewAddress.Place.work(work)
            let sessions = projection.chatSessions(for: selection)
            let address = try #require(sessions.first)
            #expect(sessions.count == 1 && projection.primarySession(for: work) == nil)
            let key = window.deck.transcriptKey(for: address, in: projection)
            let directory = window.store.imageDirectory.deletingLastPathComponent()
            let url = key.file(in: directory.appending(path: "session-chat-drafts"))
            await window.stageDrops([Task { .text("Review this") }], onto: work)
            #expect(!FileManager.default.fileExists(atPath: url.path))
            let composer = window.composer(for: selection)
            #expect(composer.draft == "Review this")

            if endsBeforeOpen {
                try await fixture.removeSessions(from: work)
                try await awaitWorkChange { window.store.projection.chatSessions(for: selection).isEmpty }
            }
            let open = try #require(window.notices.current?.action)
            open.perform()
            #expect(window.canvas == selection)
            #expect(window.composer(for: window.canvas).draft == "Review this")
            guard !endsBeforeOpen else { return }

            let transcript = await window.deck.transcripts.open(key, query: window.deck.query)
            try composer.moveDraft(to: transcript)
            #expect(composer.draft.isEmpty && transcript.model.draft == "Review this")
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func chatWorkLinkOpensTheWorkOrItsExactSession() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let workWindow = WorkStore(transport: fixture, directory: directory).window()
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await workWindow.store.observe() }
            defer { group.cancelAll() }
            let session = WorkTreeProjection.SessionAddress(
                machine: "home_00000000000000000000000000000001", id: "session_work_fixture")
            try await awaitWorkChange { workWindow.store.projection.hasLiveSession(session) }
            let work = try #require(workWindow.store.projection.work(for: session))
            let pageLink = try #require(URL(string: "loopflow://fixture/task/example"))
            let sessionLink = try #require(URL(string: pageLink.absoluteString + "?session=\(session.id)"))
            let response = """
                [{"label":"Example","url":"\(pageLink)","markdown":"","fallback_argv":[],
                  "target":{"kind":"task","repo_path":"/example","repo_id":null,"task":null,"wave":null,
                            "task_id":"\(work.rawValue)",
                            "session":"\(session.id)","execution_machine":"\(session.machine)","path":null,"line":null},
                  "conversation":"unknown","route":{"host":null,"reason":""}}]
                """
            let query = RegistryQuery(serve: { read in
                guard case .workLinkResolve = read else { throw RegistryQueryError("Expected a Work link") }
                return ReadOutput(response)
            })

            try await workWindow.openChatLink(pageLink, using: query)
            #expect(workWindow.canvas == .work(work))
            try await workWindow.openChatLink(sessionLink, using: query)
            #expect(workWindow.canvas == .session(machineId: session.machine, id: session.id))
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
