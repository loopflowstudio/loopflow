import Foundation
import Observation
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkStoreTests {
    @Test func releasingWritesOnlyPublishesChanges() throws {
        var writes = RevisionFencedWrites<String, Bool>()
        writes.hold("answered", true, at: Revisions(["planning": 2]))
        _ = writes.begin("sending", false, requestID: "first")

        #expect(writes.releasing { _, _ in false } == nil)
        let remaining = try #require(writes.releasing { _, entry in !entry.isSending })
        #expect(remaining["answered"] == nil)
        #expect(remaining["sending"]?.value == false)
    }

    @Test func supersededRequestsCannotChangeTheLatestWrite() {
        var writes = RevisionFencedWrites<String, Bool>()
        _ = writes.begin("work", true, requestID: "first")
        _ = writes.begin("work", false, requestID: "second")
        writes.markUnconfirmed("work", requestID: "first")
        writes.restore(nil, for: "work", requestID: "first")
        #expect(writes["work"]?.phase == .sending("second"))
        #expect(writes["work"]?.value == false)
    }

    @Test func unversionedAnswersLeaveNothingToHold() {
        var writes = RevisionFencedWrites<String, Bool>()
        for revisions in [nil, Revisions([:])] {
            writes.hold("work", true, at: Revisions(["planning": 2]))
            writes.hold("work", false, at: revisions)
            #expect(writes["work"] == nil)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func retryRestartsBothObservationStreams() async throws {
        let fixture = try WorkFixtureTransport(workListFailure: "Work feed closed.")
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        let store = WorkStore(transport: fixture, directory: directory)
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.workListError != nil && store.machines.count == snapshot.machines.count }
            await fixture.closeFleet()
            try await awaitWorkChange { store.fleetError != nil && store.machines.values.allSatisfy { !$0.stateReach.isLive } }
            await fixture.restoreWorkList()
            store.retryFleet()
            try await awaitWorkChange {
                store.fleetError == nil && store.workListError == nil && !store.projection.waiting.isEmpty
            }
            #expect(await fixture.workTreeScopes == [false, false])
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func setAsideChangesWithoutNewMachineReportsSurviveRelaunch() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        let repo = try #require(snapshot.work?.works.first(where: \.isRepository)?.id)
        let store = WorkStore(transport: fixture, directory: directory, snapshot: snapshot)
        let window = store.window()
        let sentence = "No reading from Mini (unreachable: offline)"
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.machines.values.allSatisfy { $0.stateReach.isLive } }
            let reports = store.machines
            await fixture.publishSetAside(.known(repositories: [repo, WorkId("repo_absent")]))
            try await awaitWorkChange { store.projection.setAsideCount(attended: []) == 1 }
            #expect(window.sidebarEntries.isEmpty)
            await fixture.publishSetAside(.unknown(sentence: sentence))
            try await awaitWorkChange { store.projection.unreportedDetail == sentence }
            #expect(store.machines == reports)
            #expect(window.sidebarEntries.first?.id == repo)
        }
        let relaunched = WorkStore(transport: fixture, directory: directory)
        #expect(relaunched.projection.unreportedDetail == sentence)
        #expect(relaunched.machines == snapshot.machines)
    }

    @Test func planningOnlySnapshotIsDistinctFromLegacyCache() async throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let cache = DesktopSnapshotCache(directory: directory, snapshot: nil)
        let list = try #require(snapshot.work)
        try await cache.saveWork(list)
        let restored = try #require(DesktopSnapshotCache.load(from: directory))
        #expect(restored.work == list)
        #expect(restored.setAside == nil)
        let url = DesktopSnapshotCache.url(in: directory)
        try Data(#"{"machines":{}}"#.utf8).write(to: url)
        #expect(DesktopSnapshotCache.load(from: directory) == nil)
        #expect(!FileManager.default.fileExists(atPath: url.path))
    }

    @Test func expandedSidebarReusesRowsAcrossNavigation() async throws {
        let fixture = try WorkFixtureTransport(nestedTail: true)
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        let store = WorkStore(transport: fixture, directory: directory, snapshot: snapshot)
        let window = store.window()
        let child = try #require(snapshot.work?.works.last)
        let parent = try #require(child.parentId)
        #expect(store.projection.scopeParent(of: child.id) == parent)
        window.setScope(store.projection.scopeParent(of: parent))
        window.navigate(to: .init(place: .work(child.id)))

        let order = window.sidebarEntries.map(\.id)
        #expect(order.contains(parent) && order.last == child.id)
        let walks = store.projection.entryWalks
        #expect(store.projection.portfolioRows(window.portfolioQuery).map(\.id) == order)
        window.selectSidebarWork(parent, ordered: order, extending: false, toggling: false)
        #expect(window.canvas == .work(parent))
        #expect(window.sidebarEntries.map(\.id) == order)
        #expect(store.projection.entryWalks == walks)

        window.step(.back)
        let previous = order[order.count - 2]
        window.selectSidebarWork(previous, ordered: order, extending: true, toggling: false)
        #expect(window.sidebarSelection == [previous, child.id])
        #expect(store.attendedWork.isEmpty)
        window.clearSidebarSelection()
        window.toggleBranch(parent)
        #expect(window.sidebarAncestor == parent)
        window.step(.back)
        #expect(window.canvas == .portfolio)
        #expect(window.sidebarAncestor == nil)
        await store.preferences.flush()
    }

    @Test(.timeLimit(.minutes(1)))
    func machineFrameRefreshesPortfolioFiltersOnce() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let studio = try #require(snapshot.machines.first { $0.value.name == "Studio Mac" })
        let running = try #require(studio.value.state?.works.first)
        let filter = PortfolioQuery(filter: .working)
        let first = WorkTreeProjection(works: works, machines: snapshot.machines)
        #expect(first.portfolioRows(filter).isEmpty)
        #expect(first.portfolioRows(.init(filter: .idle)).isEmpty)

        var machines = snapshot.machines
        machines[studio.key]?.stateReach = .live
        let next = WorkTreeProjection(works: works, machines: machines, carrying: first)
        for _ in 0..<3 {
            let row = next.portfolioRows(filter).last
            #expect(row?.id == running.workId)
            #expect(row?.execution?.value.status == .working)
        }
        #expect(next.entryWalks == 1)
        let idle = try #require(studio.value.state?.works.first { $0.status == .idle }?.workId)
        #expect(next.portfolioRows(.init(filter: .idle)).last?.id == idle)
        #expect(!next.portfolioRows(.init(filter: .idle)).contains { $0.id == running.workId })
        #expect(next.portfolioRows(.init(filter: .idle, search: "Fixture Work 4")).isEmpty)
    }

    @Test(.timeLimit(.minutes(1)))
    func cachedTreePaintsBeforeAnyTransportCallAndMachinesChangeIndependently() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        try seedWorkCache(snapshot, in: directory)
        let laptop = try #require(snapshot.machines.first { $0.value.name == "Laptop" }?.key)
        let studio = try #require(snapshot.machines.first { $0.value.name == "Studio Mac" }?.key)
        let laptopState = try #require(snapshot.machines[laptop]?.state)
        let task = try #require(laptopState.works.first?.workId)
        let studioState = try #require(snapshot.machines[studio]?.state)

        let store = WorkStore(transport: fixture, directory: directory, localMachineId: laptop)
        #expect(await fixture.callCount == 0)
        #expect(store.localMachineId == laptop)
        #expect(store.projection.catalog.count == 250)
        #expect(store.projection.catalog.first?.work.title == "My Work")
        #expect(store.projection.ancestors(of: task).map(\.title) == ["Delivery", "Studio", "My Work"])
        #expect(store.machines.values.allSatisfy { $0.stateReach == .cached })
        #expect(store.machines.count == 2)
        let runningWork = try #require(studioState.works.first?.workId)
        #expect(store.projection.states[runningWork]?.first?.cachedAt == studioState.observedAt)
        #expect(store.projection.states[task]?.first { $0.machine == laptop }?.value.sentence == "Waiting for review.")
        #expect(store.projection.waiting.isEmpty)
        #expect(store.checkpointTarget(for: task)?.machine == laptop)
        #expect(store.projection.providerLimits.map(\.label).sorted() == ["Laptop", "Studio Mac"])
        #expect(store.machines[laptop]?.state?.disk?.sentence == "Disk is low: 1.7 GB free.")
        #expect(store.machines[studio]?.state?.disk?.sentence == "Disk is low: 1.7 GB free.")
        let unbound = try #require(store.projection.unboundWorkspaces.first { $0.machine == studio })
        #expect(unbound.value.landing?.state == .blocked)
        #expect(store.projection.unboundSessions.first?.machine == laptop)
        #expect(store.projection.portfolioRows(.init(filter: .waiting)).isEmpty)
        let root = try #require(store.projection.ancestors(of: task).last?.id)
        let cachedReach = store.projection.steerReach(for: root)
        #expect(cachedReach.sessions.isEmpty)
        #expect(Set(cachedReach.unconfirmedMachines) == [laptop, studio])

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange {
                store.machines.values.allSatisfy { $0.stateReach.isLive }
            }
            #expect(store.projection.portfolioRows(.init(filter: .waiting)).map(\.id) == store.projection.branchPath(to: task).reversed() + [task])
            let liveReach = store.projection.steerReach(for: root)
            #expect(Set(liveReach.sessions.compactMap(\.machine)) == [laptop, studio])
            #expect(liveReach.unconfirmedMachines.isEmpty)

            await fixture.publishState(.cached(at: studioState.observedAt, value: studioState), to: studio)
            try await awaitWorkChange {
                store.projection.states[runningWork]?.first?.cachedAt == studioState.observedAt
            }
            #expect(store.projection.steerReach(for: root).sessions.compactMap(\.machine) == [laptop])

            await fixture.disconnect(studio)
            try await awaitWorkChange {
                if case .unreachable = store.machines[studio]?.stateReach { return true }
                return false
            }
            #expect(store.isLive(laptop))
            #expect(store.machines[studio]?.stateReach == .unreachable(
                lastSeenAt: studioState.observedAt, reason: "Fixture Machine is offline."))
            #expect(store.projection.states[runningWork]?.first?.value.status == .working)
            #expect(store.projection.providerLimits.count == 2)
            let disconnectedReach = store.projection.steerReach(for: root)
            #expect(disconnectedReach.unconfirmedMachines == [studio])

            let detail = try await store.detail(for: task)
            let unpriced = try #require(detail.spend.machines.first { $0.syncedAt != nil })
            #expect(unpriced.usage.costUsd == nil)
            let area = try #require(detail.lineage.dropLast().last)
            let areaDetail = try await store.detail(for: area.id)
            #expect(areaDetail.work == area)
            #expect(areaDetail.lineage == Array(detail.lineage.dropLast()))
        }

        // Closing the observer cannot leave a live value in memory or on disk.
        #expect(store.machines[laptop]?.stateReach == .cached)
        let relaunched = WorkStore(transport: fixture, directory: directory)
        #expect(relaunched.machines[laptop]?.stateReach == .cached)
        #expect(relaunched.machines[studio]?.stateReach == .cached)

    }

    @Test func repositoryConversationAppearsOnItsWorkAndLeavesUnboundSessions() async throws {
        let fixture = try WorkFixtureTransport()
        let local = await fixture.localMachine()
        let before = await fixture.snapshot()
        let works = try #require(before.work?.works)
        let repo = try #require(works.first(where: \.isRepository)?.id)
        let state = try #require(before.machines[local]?.state)
        let session = try #require(state.unboundSessions.first)
        let workspace = try #require(state.unboundWorkspaces.first)
        let address = WorkTreeProjection.SessionAddress(machine: local, id: session.id)

        try await fixture.setSessionWorkspace(workspace.id, for: session.id, on: local)
        try await fixture.bindSession(session.id, on: local, to: repo)
        let tree = WorkTreeProjection(works: works, machines: await fixture.snapshot().machines)
        #expect(tree.chatSessions(for: .work(repo)) == [address])
        let files = try #require(tree.checkouts(for: .session(machineId: local, id: session.id)).first)
        #expect(tree.pageOwner(files, asking: tree.work(for: address)) == repo)
        #expect(!tree.unboundSessions.contains { $0.machine == local && $0.value.id == session.id })
    }

    @Test(.timeLimit(.minutes(1)))
    func cachedAndPreparedSessionsAreReadableWithoutCountingAsLive() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        let laptop = try #require(snapshot.machines.first { $0.value.name == "Laptop" }?.key)
        let state = try #require(snapshot.machines[laptop]?.state)
        let execution = try #require(state.works.first)
        let address = WorkTreeProjection.SessionAddress(machine: laptop, id: try #require(execution.sessions.first?.id))
        try seedWorkCache(snapshot, in: directory)
        let store = WorkStore(transport: fixture, directory: directory)
        let selection = ViewAddress.Place.work(execution.workId)
        #expect(store.projection.chatSessions(for: selection).contains(address))
        #expect(store.projection.sessionStatus(at: address)?.cachedAt != nil)
        #expect(!store.projection.hasLiveSession(address))

        var fields = try #require(try JSONSerialization.jsonObject(with: JSONEncoder().encode(state)) as? [String: Any])
        var works = try #require(fields["works"] as? [[String: Any]])
        var sessions = try #require(works[0]["sessions"] as? [[String: Any]])
        sessions[0]["state"] = "unknown"
        works[0]["sessions"] = sessions
        fields["works"] = works
        let prepared = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: fields))
        await fixture.publishState(.live(value: prepared), to: laptop)

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.isLive(laptop) }
            #expect(store.projection.chatSessions(for: selection).contains(address))
            #expect(store.projection.sessionStatus(at: address)?.value.state == .unknown)
            #expect(store.projection.work(for: address) == execution.workId)
            #expect(!store.projection.hasLiveSession(address))
            #expect(!store.projection.steerReach(for: execution.workId).sessions.contains { $0.value.id == address.id })
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func attendedWorkSurvivesAnUnreachableFirstFrameAndUnattendYieldsToTheOwner() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        let owner = try #require(seed.machines.first { $0.value.name == "Laptop" }?.key)
        let peer = try #require(seed.machines.first { $0.key != owner }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let opened = try state(initial, attended: true, at: initial.observedAt)
        await fixture.publishState(.live(value: opened), to: owner)
        try seedWorkCache(await fixture.snapshot(), in: directory)
        await fixture.disconnect(owner)
        let store = WorkStore(transport: fixture, directory: directory)
        let window = store.window()
        #expect(store.attendedWork.contains(work))

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.machineFreshness(owner).contains("unreachable:") }
            #expect(store.attendedWork.contains(work))
            #expect(!store.canSetAttended(work))

            await fixture.publishState(.live(value: opened), to: owner)
            try await awaitWorkChange { store.canSetAttended(work) }
            window.navigate(to: .init(place: .work(work)))

            let closed = try #require(initial.works.first)
            let fence = planning(opened) + 1
            let closedReceipt = try receipt(closed, on: owner, planning: fence)
            await fixture.handleAttendWrites { _ in closedReceipt }
            let closing = try #require(store.setAttended(false, for: work, notices: window.notices))
            #expect(await closing.value == [owner])
            #expect(!store.attendedWork.contains(work))
            let peerState = try #require(seed.machines[peer]?.state)
            let newerPeer = try state(peerState, attended: false, at: peerState.observedAt, sentence: "Peer changed.")
            await fixture.publishState(.live(value: newerPeer), to: peer)
            try await awaitWorkChange { store.machines[peer]?.state == newerPeer }
            #expect(!store.attendedWork.contains(work))

            let queued = try state(opened, attended: true, at: opened.observedAt, sentence: "Another fleet field changed.")
            await fixture.publishState(.live(value: queued), to: owner)
            try await awaitWorkChange { store.machines[owner]?.state == queued }
            #expect(!store.attendedWork.contains(work))

            // The owner reports Open again before this client ever reads Closed.
            let reopened = try state(opened, attended: true, at: UnixSeconds(rawValue: opened.observedAt.rawValue + 1),
                                     planning: fence + 1, sentence: "Owner reopened the Work.")
            await fixture.publishState(.live(value: reopened), to: owner)
            try await awaitWorkChange { store.machines[owner]?.state == reopened }
            #expect(store.attendedWork.contains(work))
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func refusedUnattendRestoresOnlyAttendance(navigateToPortfolio: Bool) async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        let owner = try #require(seed.machines.first { $0.value.name == "Laptop" }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let opened = try state(initial, attended: true, at: initial.observedAt)
        await fixture.publishState(.live(value: opened), to: owner)
        await fixture.handleAttendWrites { _ in
            throw ServerError(code: "unavailable", failure: .sentence("Owner refused the change"), data: .null)
        }
        let store = WorkStore(transport: fixture, directory: directory)
        let window = store.window()
        let page = ViewAddress.Place.work(work)

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.projection.work(work) != nil && store.canSetAttended(work) }
            window.setScope(store.projection.scopeParent(of: work))
            window.navigate(to: .init(place: page))
            let closing = try #require(store.setAttended(false, for: work, notices: window.notices))
            #expect(!store.attendedWork.contains(work))
            #expect(window.sidebarEntries.contains { $0.id == work })
            #expect(window.canvas == page)

            if navigateToPortfolio { window.navigate(to: .init(place: .portfolio)) }
            #expect(await closing.value.isEmpty)

            #expect(store.attendedWork.contains(work))
            #expect(window.sidebarEntries.contains { $0.id == work })
            #expect(window.canvas == (navigateToPortfolio ? .portfolio : page))
            #expect(store.canSetAttended(work))
            let title = store.projection.title(for: .work(work))
            #expect(window.notices.current?.text == "\(title) couldn't be unattended: Owner refused the change")
        }
    }

    @Test(arguments: [ServerErrorCode.unavailable, .outcomeUnknown])
    func firstAttendRevertsOnRefusalAndWaitsForAFreshReadingWhenUnconfirmed(code: ServerErrorCode) async throws {
        try await withLiveFixture { window, fixture in
            let store = window.store
            let laptop = await fixture.localMachine()
            let initial = try #require(store.machines[laptop]?.state)
            let work = try #require(initial.works.first?.workId)
            let failure = ServerError(code: code.rawValue, failure: .sentence("Owner did not confirm Open"), data: .null)
            await fixture.handleAttendWrites { _ in throw failure }
            #expect(!store.attendedWork.contains(work))
            #expect(store.projection.work(work)?.owner?.machineId == nil)
            window.navigate(to: .init(place: .work(work)))
            window.navigate(to: .init(place: .portfolio))
            let previousVisits = window.state.visits

            let opening = try #require(store.setAttended(true, for: work, notices: window.notices))
            #expect(store.attendedWork.contains(work))
            #expect(window.canvas == .portfolio)
            #expect(await opening.value.isEmpty)
            #expect(store.attendedWork.contains(work) == (code == .outcomeUnknown))
            #expect(window.state.visits == previousVisits)
            let title = store.projection.title(for: .work(work))
            let expected = code == .outcomeUnknown
                ? "\(title) may not have been attended. Owner did not confirm Open"
                : "\(title) couldn't be attended: Owner did not confirm Open"
            #expect(window.notices.current?.text == expected)
            #expect(await fixture.attendWrites.count == 1)
            let fresh = try state(initial, attended: false, at: UnixSeconds(rawValue: initial.observedAt.rawValue + 1))
            await fixture.publishState(.live(value: fresh), to: laptop)
            try await awaitWorkChange { store.machines[laptop]?.state == fresh }
            #expect(!store.isAttended(work))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func attendanceReceiptsLeaveNavigationAloneWithoutFleetTicks() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        let machine = try #require(snapshot.machines.first { $0.value.name == "Laptop" }?.key)
        let state = try #require(snapshot.machines[machine]?.state)
        let closed = try #require(state.works.first)
        let work = closed.workId
        let opened = try #require(self.state(state, attended: true, at: state.observedAt).works.first)
        #expect(!closed.attended)
        let fence = planning(state) + 1
        let openedReceipt = try receipt(opened, on: machine, planning: fence)
        let closedReceipt = try receipt(closed, on: machine, planning: fence + 1)
        await fixture.handleAttendWrites { $0.attended ? openedReceipt : closedReceipt }
        let store = WorkStore(transport: fixture, directory: directory)
        let window = store.window()

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.isLive(machine) && store.projection.work(work) != nil }

            let before = window.state
            try #require(await store.setAttended(true, for: work, notices: window.notices)?.value == [machine])
            #expect(window.state == before)
            #expect(store.setAttended(true, for: work, notices: window.notices) == nil)
            #expect(store.canSetAttended(work))

            let closing = try #require(store.setAttended(false, for: work, notices: window.notices))
            #expect(window.canvas == .portfolio)
            try #require(await closing.value == [machine])
            #expect(!store.isAttended(work))
            #expect(store.setAttended(false, for: work, notices: window.notices) == nil)
            #expect(store.canSetAttended(work))

            #expect(window.state == before)
            #expect(!window.canStep(.back))
        }
    }

    @Test func unnamedMachinesStayReadableAcrossCacheAndDesktop() async throws {
        let id = "home_opaque"
        func report(_ label: String?) -> MachineReport {
            MachineReport(.init(machine: id, label: label, reading: .unreachable(lastSeenAt: nil, reason: "offline")),
                          holding: nil)
        }
        #expect(report("  Workshop\n").name == "Workshop")
        #expect(MachineReport(name: "  ", state: nil).name == nil)
        for label in [nil, "", "  ", "\n"] {
            let machine = report(label)
            #expect(machine.name == nil)
            #expect(machine.displayName == "another Machine")
            let data = try JSONEncoder().encode(machine)
            let cached = try JSONDecoder().decode(MachineReport.self, from: data)
            #expect(cached.name == nil)
            #expect(cached.stateReach == .cached)
        }

        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let machines = [id: report(nil)]
        let store = WorkStore(transport: try WorkFixtureTransport(), directory: directory, snapshot: .init(machines: machines))
        let work = WorkId("task_one")
        for machine in [id, "unreported"] {
            #expect(store.machineName(machine) == "another Machine")
            #expect(store.refusals.take(missingCheckout(on: machine), for: work))
            let callout = try #require(store.checkoutCallout(for: work, notices: NoticeCenter()))
            _ = try callout.inspect().find(text: "Checkout missing on another Machine")
        }
        let review = await store.review(work, after: nil, checkpoints: [])
        let banner = ReviewUnavailableCallout(review.unavailable, machineName: store.machineName) {}
        #expect(banner.sentence == "Review unavailable on another Machine")
        #expect(WorkHealthSummary(machines: store.machines).rows.map(\.machineName) == ["another Machine"])
    }

    @Test func snapshotNormalizesNamesAndDiscardsLegacyMachineLabels() throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = DesktopSnapshotCache.url(in: directory)
        try Data(#"{"machines":{"peer":{"name":"  ","state":null}},"setAside":null}"#.utf8).write(to: url)
        let restored = try #require(DesktopSnapshotCache.load(from: directory)?.machines["peer"])
        #expect(restored.name == nil)

        try Data(#"{"machines":{"peer":{"label":"peer","state":null}},"setAside":null}"#.utf8).write(to: url)
        #expect(DesktopSnapshotCache.load(from: directory) == nil)
        #expect(!FileManager.default.fileExists(atPath: url.path))
    }

    @Test func cachedAtDatesTheHeldState() throws {
        let state = try JSONDecoder().decode(MachineState.self, from: loadFixtureData("contract_machine_state.json"))
        let earlier = UnixSeconds(rawValue: state.observedAt.rawValue - 60)
        let later = UnixSeconds(rawValue: state.observedAt.rawValue + 60)
        var report = MachineReport(name: "Mini", state: state)
        #expect(report.cachedAt == state.observedAt)
        #expect(report.freshness == MachineReport.asOf(state.observedAt))
        report.stateReach = .live
        #expect(report.cachedAt == nil)

        report.stateReach = .unreachable(lastSeenAt: later, reason: "offline")
        #expect(report.cachedAt == state.observedAt)
        #expect(report.freshness == "\(MachineReport.asOf(later)) · unreachable: offline")
        report.stateReach = .unreachable(lastSeenAt: earlier, reason: "offline")
        #expect(report.cachedAt == state.observedAt)
        #expect(report.freshness == "\(MachineReport.asOf(state.observedAt)) · unreachable: offline")
    }

    @Test func freshnessWithoutAHeldReport() {
        var report = MachineReport(name: "Mini", state: nil)
        #expect(report.cachedAt == nil)
        #expect(report.freshness == "awaiting report")
        #expect(report.staleness == "awaiting report")
        #expect(report.unavailability == .sentence("awaiting report"))

        report.stateReach = .unreachable(lastSeenAt: UnixSeconds(rawValue: 42), reason: "offline")
        #expect(report.cachedAt == nil)
        report.stateReach = .unreachable(lastSeenAt: nil, reason: "offline")
        #expect(report.freshness == "unreachable: offline")
        #expect(report.staleness == "unreachable: offline")
        #expect(report.unavailability == .sentence("unreachable", machine: "offline"))
    }

    @Test(.timeLimit(.minutes(1)), arguments: [true, false])
    func unconfirmedUnattendKeepsTheGuessUntilTheOwnerReports(local: Bool) async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        let owner = try #require(seed.machines.first { $0.value.name == "Laptop" }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let opened = try state(initial, attended: true, at: initial.observedAt)
        let fresh = try state(opened, attended: true, at: UnixSeconds(rawValue: opened.observedAt.rawValue + 1))
        await fixture.publishState(.live(value: opened), to: owner)
        let unconfirmed: any Error = local
            ? UnconfirmedWrite("The link was lost.")
            : ServerError(code: "outcome_unknown", failure: .sentence("Owner did not confirm Close"), data: .null)
        await fixture.handleAttendWrites { _ in throw unconfirmed }
        let store = WorkStore(transport: fixture, directory: directory)
        let window = store.window()

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.attendedWork.contains(work) && store.canSetAttended(work) }
            window.navigate(to: .init(place: .work(work)))
            let closing = try #require(store.setAttended(false, for: work, notices: window.notices))
            #expect(!store.attendedWork.contains(work))
            #expect(await closing.value.isEmpty)
            #expect(!store.attendedWork.contains(work))
            #expect(window.canvas == .work(work))
            let title = store.projection.title(for: .work(work))
            #expect(window.notices.current?.text == "\(title) may not have been unattended. \(unconfirmed.localizedDescription)")

            await fixture.publishState(.cached(at: fresh.observedAt, value: fresh), to: owner)
            try await awaitWorkChange { store.machines[owner]?.state == fresh }
            #expect(!store.attendedWork.contains(work))

            await fixture.publishState(.live(value: fresh), to: owner)
            try await awaitWorkChange { store.isLive(owner) }
            #expect(store.attendedWork.contains(work))
            #expect(store.canSetAttended(work))
            #expect(window.canvas == .work(work))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func openReportCanArriveBeforeTheAcknowledgement() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        try seedWorkCache(seed, in: directory)
        let owner = try #require(seed.machines.first { $0.value.name == "Laptop" }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let opened = try state(initial, attended: true, at: UnixSeconds(rawValue: initial.observedAt.rawValue + 1),
                               planning: planning(initial) + 1)
        let (acknowledgements, acknowledge) = AsyncStream<AttendReceipt>.makeStream()
        defer { acknowledge.finish() }
        await fixture.handleAttendWrites { [weak fixture] _ in
            await fixture?.publishState(.live(value: opened), to: owner)
            var answers = acknowledgements.makeAsyncIterator()
            guard let answer = await answers.next() else { throw CancellationError() }
            return answer
        }
        let store = WorkStore(transport: fixture, directory: directory)
        let window = store.window()

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.isLive(owner) }
            let opening = try #require(store.setAttended(true, for: work, notices: window.notices))
            defer { opening.cancel() }
            #expect(store.attendedWork.contains(work))
            try await awaitWorkChange { store.machines[owner]?.state == opened }
            acknowledge.yield(try receipt(try #require(opened.works.first), on: owner, planning: planning(opened)))
            #expect(await opening.value == [owner])
            let closed = try state(opened, attended: false, at: opened.observedAt)
            await fixture.publishState(.live(value: closed), to: owner)
            try await awaitWorkChange { store.machines[owner]?.state == closed }
            #expect(!store.attendedWork.contains(work))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func unattendFencesEachHolderUntilItsOwnReadingCatchesUp() async throws {
        try await withLiveFixture { window, fixture in
            let store = window.store
            let (work, laptop, peer) = try await attendOnBothMachines(window, fixture)
            let initial = try #require(store.machines[laptop]?.state)
            let closed = try state(initial, attended: false, at: initial.observedAt, planning: 101)
            let execution = try #require(closed.works.first)
            let localAnswer = try receipt(execution, on: laptop, planning: 101)
            let peerAnswer = try receipt(execution, on: peer, planning: 11)
            await fixture.handleAttendWrites { $0.machine == laptop ? localAnswer : peerAnswer }

            let write = try #require(store.setAttended(false, for: work, notices: window.notices))
            #expect(!store.attendedWork.contains(work))
            #expect(!store.canSetAttended(work))
            #expect(store.setAttended(true, for: work, notices: window.notices) == nil)
            #expect(await write.value == [laptop, peer])
            let writes = await fixture.attendWrites
            #expect(writes.count == 2)
            #expect(writes.allSatisfy { !$0.attended && $0.work == work })
            #expect(Set(writes.compactMap(\.machine)) == [laptop, peer])
            #expect(Set(writes.map(\.requestID)).count == 2)
            #expect(!store.attendedWork.contains(work))

            await fixture.publishState(.live(value: closed), to: laptop)
            try await awaitWorkChange { store.machines[laptop]?.state == closed }
            #expect(!store.attendedWork.contains(work))
            // Another client attends again while the peer still reports its old value.
            let reopened = try state(initial, attended: true, at: initial.observedAt, planning: 102)
            await fixture.publishState(.live(value: reopened), to: laptop)
            try await awaitWorkChange { store.machines[laptop]?.state == reopened }
            #expect(store.holders(of: work) == [laptop])
            #expect(store.attendedWork.contains(work))

            let remote = try #require(store.machines[peer]?.state)
            let caughtUp = try state(remote, attended: false, at: remote.observedAt, planning: 11, work: work)
            await fixture.publishState(.live(value: caughtUp), to: peer)
            try await awaitWorkChange { store.machines[peer]?.state == caughtUp }
            let again = try state(remote, attended: true, at: remote.observedAt, planning: 12, work: work)
            await fixture.publishState(.live(value: again), to: peer)
            try await awaitWorkChange { store.machines[peer]?.state == again }
            #expect(store.holders(of: work) == [laptop, peer])
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func unattendRetriesOnlyTheRefusingHolderEvenWhenTheOwnerConfirmed() async throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let work = WorkId("working")
        var snapshot = try PortfolioFixture(conductor: true, largeCatalog: false) { records in
            let index = try #require(records.firstIndex { $0["id"] as? String == work.rawValue })
            records[index]["owner"] = ["person": "Maya", "machine_id": "desk",
                                       "person_key": NSNull(), "person_id": NSNull()]
        }.snapshot
        snapshot.machines["second"] = snapshot.machines["desk"]
        let fixture = try WorkFixtureTransport()
        let store = WorkStore(transport: fixture, directory: directory, snapshot: snapshot, localMachineId: "desk")
        let window = store.window()
        let execution = try #require(store.projection.execution(for: work)?.value)
        let closed = try WorkFixtureTransport.editing(execution) { $0["attended"] = false }
        let answer = try receipt(closed, on: "desk", planning: .max)
        await fixture.handleAttendWrites { write in
            if write.machine == "desk" { return answer }
            throw ServerError(code: "conflict", failure: .sentence("Peer refused"), data: .null)
        }
        let write = try #require(store.setAttended(false, for: work, notices: window.notices))
        #expect(await write.value == ["desk"])
        #expect(store.holders(of: work) == ["second"])
        #expect(store.attendedWork.contains(work))
        #expect(window.notices.current?.text.contains("Peer refused") == true)

        let retry = try receipt(closed, on: "second", planning: .max)
        await fixture.handleAttendWrites { _ in retry }
        #expect(await store.setAttended(false, for: work, notices: window.notices)?.value == ["second"])
        let writes = await fixture.attendWrites
        #expect(writes.count == 3)
        #expect(Set(writes.prefix(2).compactMap(\.machine)) == ["desk", "second"])
        #expect(writes.last?.machine == "second")
        #expect(!store.isAttended(work))
    }

    @Test(.timeLimit(.minutes(1)), arguments: [true, false])
    func undoRestoresOnlyConfirmedHoldersAndRetriesOnlyMissingOnes(refuseUndo: Bool) async throws {
        try await withLiveFixture { window, fixture in
            let store = window.store
            let (work, laptop, peer) = try await attendOnBothMachines(window, fixture)
            let initial = try #require(store.machines[laptop]?.state)
            let opened = try #require(initial.works.first)
            let closed = try WorkFixtureTransport.editing(opened) { $0["attended"] = false }
            let refusal = ServerError(code: "conflict", failure: .sentence("Peer refused"), data: .null)
            await fixture.handleAttendWrites { write in
                let machine = try #require(write.machine)
                if machine == peer && write.attended == refuseUndo { throw refusal }
                return try WorkFixtureTransport.receipt(write.attended ? opened : closed, on: machine,
                                                       revisions: Revisions(["planning": 200]))
            }

            window.selectSidebarWork(work, ordered: [work], extending: false, toggling: true)
            await window.triage(.unattend, works: [work])
            #expect(window.isSelectedForTriage(work) == !refuseUndo)
            #expect(store.isAttended(work) == !refuseUndo)
            #expect(window.canUndoTriage)
            await window.undoTriage()
            let undo = await fixture.attendWrites.filter(\.attended)
            #expect(Set(undo.compactMap(\.machine)) == (refuseUndo ? [laptop, peer] : [laptop]))
            #expect(window.canUndoTriage == refuseUndo)
            if refuseUndo {
                #expect(store.holders(of: work) == [laptop])
                let answer = try receipt(opened, on: peer, planning: 201)
                await fixture.handleAttendWrites { _ in answer }
                await window.undoTriage()
                let writes = await fixture.attendWrites
                #expect(writes.count == 5)
                #expect(writes.last?.machine == peer && writes.last?.attended == true)
            }
            #expect(store.holders(of: work) == [laptop, peer])
            #expect(!window.canUndoTriage)
        }
    }

    private func attendOnBothMachines(_ window: WorkWindow, _ fixture: WorkFixtureTransport) async throws
        -> (WorkId, String, String) {
        let store = window.store
        let laptop = await fixture.localMachine()
        let peer = try #require(store.machines.keys.first { $0 != laptop })
        let work = try #require(store.machines[laptop]?.state?.works.first?.workId)
        for (machine, revision) in [(laptop, Int64(100)), (peer, Int64(10))] {
            let initial = try #require(store.machines[machine]?.state)
            let opened = try state(initial, attended: true, at: initial.observedAt, planning: revision, work: work)
            await fixture.publishState(.live(value: opened), to: machine)
        }
        try await awaitWorkChange { store.projection.attendedOwners[work] == [laptop, peer] }
        return (work, laptop, peer)
    }

    @Test(.timeLimit(.minutes(1)))
    func cachedPeerAloneCannotBlockFirstAttendOrEnableItWhileThisMacIsOffline() async throws {
        try await withLiveFixture { window, fixture in
            let store = window.store
            let laptop = await fixture.localMachine()
            let peer = try #require(store.machines.keys.first { $0 != laptop })
            let work = try #require(store.machines[peer]?.state?.works.first?.workId)
            let local = try #require(store.machines[laptop]?.state)
            await fixture.disconnect(peer)
            await fixture.disconnect(laptop)
            try await awaitWorkChange { !store.isLive(peer) && !store.isLive(laptop) }
            #expect(!store.canSetAttended(work))
            #expect(store.attendanceHelp(work) == "Attend · This Mac is offline.")
            #expect(store.setAttended(true, for: work, notices: window.notices) == nil)

            await fixture.publishState(.live(value: local), to: laptop)
            try await awaitWorkChange { store.isLive(laptop) }
            #expect(store.projection.states[work]?.map(\.machine) == [peer])
            #expect(!store.canApply(.abandon, to: work))
            #expect(store.canSetAttended(work))
            #expect(await store.setAttended(true, for: work, notices: window.notices)?.value == [laptop])
            let writes = await fixture.attendWrites
            #expect(writes.count == 1 && writes.first?.machine == nil)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func serverRoutesFirstAttendAndUnattendPinsTheAnsweringMachine() async throws {
        try await withLiveFixture { window, fixture in
            let store = window.store
            let laptop = await fixture.localMachine()
            let peer = try #require(store.machines.keys.first { $0 != laptop })
            let work = try #require(store.machines[laptop]?.state?.works.first?.workId)
            _ = try await fixture.setSetting(peer, for: "machine.tasks", in: work)
            let opening = try #require(store.setAttended(true, for: work, notices: window.notices))
            #expect(store.holders(of: work) == [laptop])
            #expect(await opening.value == [peer])
            #expect(store.holders(of: work) == [peer])
            #expect(await store.setAttended(false, for: work, notices: window.notices)?.value == [peer])
            let writes = await fixture.attendWrites
            #expect(writes.map(\.machine) == [nil, peer])
            #expect(!store.isAttended(work))
        }
    }

    @Test func unreportedWorkNeedsThisMacForBothAttendAndAbandon() throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = try PortfolioFixture(largeCatalog: false).snapshot
        let work = WorkId("intermediate")
        let cases: [(String?, String?)] = [
            ("desk", nil),
            ("away", "This Mac is offline."),
            (nil, "No live Machine reports this Work."),
        ]
        for (local, reason) in cases {
            let store = WorkStore(transport: try WorkFixtureTransport(), directory: directory,
                                  snapshot: snapshot, localMachineId: local)
            try #require(store.isLive("travel"))
            try #require(store.projection.states[work] == nil)
            #expect(store.canSetAttended(work) == (reason == nil))
            #expect(store.canApply(.abandon, to: work) == (reason == nil))
            if let reason { #expect(store.attendanceHelp(work) == "Attend · \(reason)") }
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func firstAttendRequiresTheAnsweringMachineForUnattend() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        let laptop = try #require(seed.machines.first { $0.value.name == "Laptop" }?.key)
        let peer = try #require(seed.machines.first { $0.key != laptop }?.key)
        let initial = try #require(seed.machines[laptop]?.state)
        let peerState = try #require(seed.machines[peer]?.state)
        let opened = try state(initial, attended: true, at: initial.observedAt)
        let execution = try #require(opened.works.first)
        let work = execution.workId
        let answer = try receipt(execution, on: peer, planning: planning(peerState) + 1)
        await fixture.handleAttendWrites { _ in answer }
        let store = WorkStore(transport: fixture, directory: directory)
        let window = store.window()
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.isLive(laptop) && store.isLive(peer) && store.publishedWorkTree }
            #expect(try #require(store.projection.work(work)).owner?.machineId == nil)
            #expect(store.canSetAttended(work))
            try #require(await store.setAttended(true, for: work, notices: window.notices)?.value == [peer])
            let fresh = try state(initial, attended: false, at: initial.observedAt, planning: planning(peerState) + 10)
            await fixture.publishState(.live(value: fresh), to: laptop)
            try await awaitWorkChange { store.machines[laptop]?.state == fresh }
            #expect(store.holders(of: work) == [peer])
            await fixture.disconnect(peer)
            try await awaitWorkChange { !store.isLive(peer) }
            #expect(store.isLive(laptop))
            #expect(store.isAttended(work))
            #expect(!store.canSetAttended(work))
            await fixture.publishState(.live(value: peerState), to: peer)
            try await awaitWorkChange { store.canSetAttended(work) }
            #expect(store.isAttended(work))
            let caughtUp = try state(peerState, attended: false, at: peerState.observedAt,
                                     planning: planning(peerState) + 1, work: work)
            await fixture.publishState(.live(value: caughtUp), to: peer)
            try await awaitWorkChange { store.machines[peer]?.state == caughtUp }
            #expect(!store.isAttended(work))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func anAttendWaitsForItsMachineToReadItLive() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        let owner = try #require(seed.machines.first { $0.value.name == "Laptop" }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let (revisions, fence) = try workAnswerRevisions()
        let previous = try state(initial, attended: false, at: initial.observedAt, planning: fence - 1)
        await fixture.publishState(.live(value: previous), to: owner)
        let stale = try state(previous, attended: false, at: initial.observedAt, sentence: "Queued before Attend.")
        let opened = try state(initial, attended: true, at: UnixSeconds(rawValue: initial.observedAt.rawValue + 1), planning: fence)
        let closed = try state(initial, attended: false, at: UnixSeconds(rawValue: initial.observedAt.rawValue + 2), planning: fence + 1)
        let answer = try WorkFixtureTransport.receipt(try #require(opened.works.first), on: owner, revisions: revisions)
        await fixture.handleAttendWrites { _ in answer }
        let store = WorkStore(transport: fixture, directory: directory)
        let window = store.window()

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.isLive(owner) }
            let opening = try #require(store.setAttended(true, for: work, notices: window.notices))
            #expect(await opening.value == [owner])
            #expect(store.attendedWork.contains(work))

            await fixture.publishState(.live(value: stale), to: owner)
            try await awaitWorkChange { store.machines[owner]?.state == stale }
            #expect(store.isAttended(work))

            await fixture.publishState(.cached(at: opened.observedAt, value: opened), to: owner)
            try await awaitWorkChange { !store.isLive(owner) && store.machines[owner]?.state == opened }
            await fixture.publishState(.live(value: opened), to: owner)
            try await awaitWorkChange { store.isLive(owner) }

            // Another client unattends. Even a cached report now shows that change.
            await fixture.publishState(.cached(at: closed.observedAt, value: closed), to: owner)
            try await awaitWorkChange { store.machines[owner]?.state == closed }
            #expect(!store.isAttended(work))
            await fixture.publishState(.live(value: closed), to: owner)
            try await awaitWorkChange { store.isLive(owner) }
            #expect(!store.attendedWork.contains(work))
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func refusedUnattendRestoresOnlyAnUncoveredAttend(coveredDuringWrite: Bool) async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        let owner = try #require(seed.machines.first { $0.value.name == "Laptop" }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let fence = planning(initial) + 1
        let opened = try state(initial, attended: true, at: initial.observedAt, planning: fence)
        let answer = try receipt(try #require(opened.works.first), on: owner, planning: fence)
        let (refusals, refuse) = AsyncStream<Void>.makeStream()
        defer { refuse.finish() }
        await fixture.handleAttendWrites { write in
            if write.attended { return answer }
            var replies = refusals.makeAsyncIterator()
            _ = await replies.next()
            throw ServerError(code: "conflict", failure: .sentence("Owner refused the change"), data: .null)
        }
        let store = WorkStore(transport: fixture, directory: directory)
        let window = store.window()
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.isLive(owner) && store.projection.work(work) != nil }
            window.setScope(store.projection.scopeParent(of: work))
            window.navigate(to: .init(place: .work(work)))
            try #require(await store.setAttended(true, for: work, notices: window.notices)?.value == [owner])
            let closing = try #require(store.setAttended(false, for: work, notices: window.notices))
            #expect(window.canvas == .work(work))
            #expect(!store.isAttended(work))
            if coveredDuringWrite {
                // Another window already closed the Work while our close was in flight.
                let closed = try state(initial, attended: false, at: initial.observedAt, planning: fence + 1)
                await fixture.publishState(.live(value: closed), to: owner)
                try await awaitWorkChange { store.machines[owner]?.state == closed }
            }
            refuse.yield(())
            #expect(await closing.value.isEmpty)
            #expect(store.isAttended(work) == !coveredDuringWrite)
            #expect(window.sidebarEntries.contains { $0.id == work })
            #expect(window.canvas == .work(work))
        }
    }

    private func planning(_ state: MachineState) -> Int64 {
        state.readAt.domains["planning"] ?? 0
    }

    private func receipt(_ execution: WorkExecution, on machine: String, planning: Int64) throws -> AttendReceipt {
        try WorkFixtureTransport.receipt(execution, on: machine, revisions: Revisions(["planning": planning]))
    }

    private func state(_ state: MachineState, attended: Bool, at: UnixSeconds, planning: Int64? = nil,
                       sentence: String? = nil, work: WorkId? = nil) throws -> MachineState {
        let data = try JSONEncoder().encode(state)
        var fields = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var works = try #require(fields["works"] as? [[String: Any]])
        let index = try #require(works.firstIndex { work == nil || $0["work_id"] as? String == work?.rawValue })
        works[index]["attended"] = attended
        if let sentence { works[index]["sentence"] = sentence }
        fields["works"] = works
        fields["observed_at"] = at.rawValue
        if let planning { fields["read_at"] = ["planning": planning] }
        return try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: fields))
    }

    @Test func sessionHandingBackItsTurnDoesNotMakeWorkReady() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let machines = snapshot.machines.mapValues { report in
            var live = report
            live.stateReach = .live
            return live
        }
        let projection = WorkTreeProjection(works: try #require(snapshot.work).works, machines: machines)
        let task = try #require(projection.waiting.first?.work)
        let peer = try #require(projection.states[task]?.first { $0.label == "Studio Mac" })
        #expect(peer.value.sessions.contains { $0.availability == .available })
        #expect(peer.value.status == .idle)
        #expect(projection.waitingItems(for: task).map { machines[$0.machine]?.name } == ["Laptop"])
    }

    @Test(.timeLimit(.minutes(1)))
    func successfulReadsRestoreTheTreeOnRelaunchAndPreferencesSurvive() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: fixture, directory: directory)
        let window = store.window()
        #expect(store.projection.catalog.isEmpty)
        let snapshot = await fixture.snapshot()
        let work = try #require(snapshot.work?.works.first?.id)
        window.navigate(to: .init(place: .work(work)))
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange {
                store.projection.work(work) != nil && snapshot.machines.keys.allSatisfy { id in
                    store.isLive(id)
                }
            }
            for id in snapshot.machines.keys { await fixture.disconnect(id) }
            group.cancelAll()
        }
        #expect(DesktopSnapshotCache.load(from: directory) == snapshot)
        let callCount = await fixture.callCount
        await store.preferences.flush()
        let relaunched = WorkStore(transport: fixture, directory: directory)
        #expect(relaunched.window().state == window.state)
        #expect(relaunched.projection.catalog.count == 250)
        #expect(await fixture.callCount == callCount)
    }

    @Test func corruptFilesAreRemovedWithoutCallingTransport() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let cacheURL = DesktopSnapshotCache.url(in: directory)
        let preferencesURL = DesktopPreferencesStore.url(in: directory)
        try Data("broken".utf8).write(to: cacheURL)
        try Data("broken".utf8).write(to: preferencesURL)

        let store = WorkStore(transport: fixture, directory: directory)
        let window = store.window()
        #expect(await fixture.callCount == 0)
        #expect(store.projection.catalog.isEmpty)
        #expect(window.canvas == .portfolio)
        #expect(!window.canStep(.back) && !window.canStep(.forward))
        #expect(!window.state.sidebarCollapsed)
        #expect(window.state.sidebarFilter == .init())
        #expect(window.state.expandedWork == nil)
        #expect(!FileManager.default.fileExists(atPath: cacheURL.path))
        #expect(!FileManager.default.fileExists(atPath: preferencesURL.path))
    }

    private func temporaryDirectory() throws -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }
}

func seedWorkCache(_ snapshot: DesktopSnapshotCache.Snapshot, in directory: URL) throws {
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    try JSONEncoder().encode(snapshot).write(to: DesktopSnapshotCache.url(in: directory))
}

/// Wait for the same observable change as the view. Test-level limits bound
/// failures without racing fixture encoding and disk writes against a poll.
@MainActor
func awaitWorkChange(_ matches: @escaping @MainActor () -> Bool) async throws {
    for await match in Observations({ matches() }) where match { return }
    throw CancellationError()
}
