import Foundation
import Observation
import Testing

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct AtlasStoreTests {
    @Test(.timeLimit(.minutes(1)))
    func entryListsWalkOncePerQueryAndRepeatReadsAreFree() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedAtlasCache(await fixture.snapshot(), in: directory)
        let projection = AtlasStore(transport: fixture, directory: directory).projection

        for _ in 0..<5 { _ = projection.entries(.all) }
        #expect(projection.entryWalks == 1)
        _ = projection.entries(.all, search: "Delivery")
        #expect(projection.entryWalks == 2)
        for _ in 0..<5 { _ = projection.entries(.all, search: "Delivery") }
        #expect(projection.entryWalks == 2)
        let work = try #require(projection.entries(.all).last?.id)
        _ = projection.entries(.all, open: [work], search: "Delivery")
        #expect(projection.entryWalks == 2)
    }

    @Test(.timeLimit(.minutes(1)))
    func machineFrameCarriesWorkTreeEntryListsButRewalksStateFilters() async throws {
        let fixture = try AtlasFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let studio = try #require(snapshot.machines.first { $0.value.label == "Studio Mac" })
        let running = try #require(studio.value.state?.works.first)
        let session = try #require(running.sessions.first)
        let address = AtlasTreeProjection.SessionAddress(machine: studio.key, id: session.id)
        let filter = AtlasSidebarFilter(run: .running)
        let first = AtlasTreeProjection(works: works, machines: snapshot.machines)
        #expect(first.entries(.active).isEmpty)
        for _ in 0..<3 {
            #expect(first.sidebarTree(open: [], filter: filter, collapsed: [], active: nil).isEmpty)
        }
        #expect(first.entryWalks == 3) // All, Active, and the repeated Sidebar read.

        var machines = snapshot.machines
        machines[studio.key]?.stateReach = .live
        let next = AtlasTreeProjection(works: works, machines: machines,
                                       programStatuses: [address: .blocked], carrying: first)
        _ = next.entries(.all)
        #expect(next.entryWalks == 0)
        #expect(next.entries(.active).contains { $0.id == running.workId })
        for _ in 0..<3 {
            let row = next.sidebarTree(open: [], filter: filter, collapsed: [], active: nil).last
            #expect(row?.id == running.workId)
            #expect(row?.attention?.value == .prompt(session: address))
        }
        #expect(next.entryWalks == 2)
    }

    @Test(.timeLimit(.minutes(1)))
    func cachedTreePaintsBeforeAnyTransportCallAndMachinesChangeIndependently() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        try seedAtlasCache(snapshot, in: directory)
        let laptop = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
        let studio = try #require(snapshot.machines.first { $0.value.label == "Studio Mac" }?.key)
        let task = try #require(snapshot.machines[laptop]?.state?.works.first?.workId)
        let studioState = try #require(snapshot.machines[studio]?.state)

        let store = AtlasStore(transport: fixture, directory: directory, localMachineId: laptop)
        #expect(await fixture.callCount == 0)
        #expect(store.localMachineId == laptop)
        #expect(store.projection.entries(.all).count == 250)
        #expect(store.projection.entries(.all).first?.work.title == "My Work")
        #expect(store.projection.ancestors(of: task).map(\.title) == ["Delivery", "Studio", "My Work"])
        #expect(store.machines.values.allSatisfy { $0.stateReach == .cached(at: nil) })
        #expect(store.machines.count == 2)
        let runningWork = try #require(studioState.works.first?.workId)
        #expect(store.projection.states[runningWork]?.first?.cachedAt == studioState.observedAt)
        #expect(store.projection.states[task]?.first { $0.machine == laptop }?.value.sentence == "Waiting for review.")
        #expect(store.projection.ready[task]?.count == 1)
        #expect(store.projection.providerLimits.map(\.label).sorted() == ["Laptop", "Studio Mac"])
        #expect(store.projection.diskNotices.map(\.label).sorted() == ["Laptop", "Studio Mac"])
        #expect(store.projection.diskNotices.allSatisfy { $0.value.sentence == "Disk is low: 1.7 GB free." })
        let unbound = try #require(store.projection.unboundWorkspaces.first { $0.machine == studio })
        #expect(unbound.value.landing?.state == .blocked)
        #expect(store.projection.unboundSessions.first?.machine == laptop)
        let readyIDs = store.projection.entries(.ready).map(\.id)
        #expect(readyIDs == store.projection.ancestors(of: task).reversed().map(\.id) + [task])
        let cachedReach = store.projection.steerReach(for: try #require(readyIDs.first))
        #expect(cachedReach.sessions.isEmpty)
        #expect(Set(cachedReach.unconfirmedMachines.compactMap(\.id)) == [laptop, studio])

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange {
                store.machines.values.allSatisfy { $0.stateReach.isLive }
            }
            let root = try #require(readyIDs.first)
            let liveReach = store.projection.steerReach(for: root)
            #expect(Set(liveReach.sessions.compactMap(\.machine)) == [laptop, studio])
            #expect(liveReach.unconfirmedMachines.isEmpty)

            await fixture.publishState(.cached(at: studioState.observedAt, value: studioState), to: studio)
            try await awaitAtlasChange {
                store.projection.states[runningWork]?.first?.cachedAt == studioState.observedAt
            }
            #expect(store.projection.steerReach(for: root).sessions.compactMap(\.machine) == [laptop])

            await fixture.disconnect(studio)
            try await awaitAtlasChange {
                if case .unreachable = store.machines[studio]?.stateReach { return true }
                return false
            }
            #expect(store.isLive(laptop))
            #expect(store.machines[studio]?.stateReach == .unreachable(
                lastSeenAt: studioState.observedAt, reason: "Fixture Machine is offline."))
            #expect(store.projection.states[runningWork]?.first?.value.status == .running)
            #expect(store.projection.providerLimits.count == 2)
            let disconnectedReach = store.projection.steerReach(for: root)
            #expect(disconnectedReach.unconfirmedMachines.compactMap(\.id) == [studio])

            let detail = try await store.detail(for: task)
            let unpriced = try #require(detail.spend.machines.first { $0.syncedAt != nil })
            #expect(unpriced.usage.costUsd == nil)
            let area = try #require(detail.lineage.dropLast().last)
            let areaDetail = try await store.detail(for: area.id)
            #expect(areaDetail.work == area)
            #expect(areaDetail.lineage == Array(detail.lineage.dropLast()))
        }

        // Closing the observer cannot leave a live value in memory or on disk.
        #expect(store.machines[laptop]?.stateReach == .cached(at: nil))
        let relaunched = AtlasStore(transport: fixture, directory: directory)
        #expect(relaunched.machines[laptop]?.stateReach == .cached(at: nil))
        #expect(relaunched.machines[studio]?.stateReach == .cached(at: nil))

    }

    @Test(.timeLimit(.minutes(1)))
    func cachedAndPreparedSessionsAreReadableWithoutCountingAsLive() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        let laptop = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
        let state = try #require(snapshot.machines[laptop]?.state)
        let execution = try #require(state.works.first)
        let address = AtlasTreeProjection.SessionAddress(machine: laptop, id: try #require(execution.sessions.first?.id))
        try seedAtlasCache(snapshot, in: directory)
        let store = AtlasStore(transport: fixture, directory: directory)
        let selection = AtlasSelection.work(execution.workId)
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
            try await awaitAtlasChange { store.isLive(laptop) }
            #expect(store.projection.chatSessions(for: selection).contains(address))
            #expect(store.projection.sessionStatus(at: address)?.value.state == .unknown)
            #expect(store.projection.work(for: address) == execution.workId)
            #expect(!store.projection.hasLiveSession(address))
            #expect(!store.projection.steerReach(for: execution.workId).sessions.contains { $0.value.id == address.id })
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func openWorkSurvivesAnUnreachableFirstFrameAndCloseYieldsToTheOwner() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        let owner = try #require(seed.machines.first { $0.value.label == "Laptop" }?.key)
        let peer = try #require(seed.machines.first { $0.key != owner }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let opened = try state(initial, open: true, at: initial.observedAt)
        await fixture.publishState(.live(value: opened), to: owner)
        try seedAtlasCache(await fixture.snapshot(), in: directory)
        await fixture.disconnect(owner)
        let store = AtlasStore(transport: fixture, directory: directory)
        #expect(store.openWork.contains(work))

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.machineFreshness(owner).contains("unreachable:") }
            #expect(store.openWork.contains(work))
            #expect(!store.canSetOpen(work))

            await fixture.publishState(.live(value: opened), to: owner)
            try await awaitAtlasChange { store.canSetOpen(work) }
            store.show(.page(.work(work)))

            let closed = try #require(initial.works.first)
            let fence = planning(opened) + 1
            let closedReceipt = try receipt(closed, on: owner, planning: fence)
            await fixture.handleAttendWrites { _, _, _ in closedReceipt }
            let closing = try #require(store.close(work))
            #expect(await closing.value)
            #expect(!store.openWork.contains(work))
            let peerState = try #require(seed.machines[peer]?.state)
            let newerPeer = try state(peerState, open: false, at: peerState.observedAt, sentence: "Peer changed.")
            await fixture.publishState(.live(value: newerPeer), to: peer)
            try await awaitAtlasChange { store.machines[peer]?.state == newerPeer }
            #expect(!store.openWork.contains(work))

            let queued = try state(opened, open: true, at: opened.observedAt, sentence: "Another fleet field changed.")
            await fixture.publishState(.live(value: queued), to: owner)
            try await awaitAtlasChange { store.machines[owner]?.state == queued }
            #expect(!store.openWork.contains(work))

            // The owner reports Open again before this client ever reads Closed.
            let reopened = try state(opened, open: true, at: UnixSeconds(rawValue: opened.observedAt.rawValue + 1),
                                     planning: fence + 1, sentence: "Owner reopened the Work.")
            await fixture.publishState(.live(value: reopened), to: owner)
            try await awaitAtlasChange { store.machines[owner]?.state == reopened }
            #expect(store.openWork.contains(work))
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func refusedCloseRestoresTheOpenRow(navigateToReady: Bool) async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        let owner = try #require(seed.machines.first { $0.value.label == "Laptop" }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let opened = try state(initial, open: true, at: initial.observedAt)
        await fixture.publishState(.live(value: opened), to: owner)
        await fixture.handleAttendWrites { _, _, _ in
            throw ServerError(code: "unavailable", message: "Owner refused the change", data: .null)
        }
        let store = AtlasStore(transport: fixture, directory: directory)
        let page = AtlasCanvas.page(.work(work))

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.openWork.contains(work) && store.canSetOpen(work) }
            store.show(page)
            let closing = try #require(store.close(work))
            #expect(!store.openWork.contains(work))
            #expect(store.canvas == .allWork)
            #expect(store.canvas.selection == nil)

            if navigateToReady { store.show(.ready) }
            #expect(!(await closing.value))

            #expect(store.openWork.contains(work))
            #expect(store.canvas == (navigateToReady ? .ready : page))
            #expect(store.canvas.selection == (navigateToReady ? nil : .work(work)))
            #expect(store.canSetOpen(work))
            #expect(store.notices.current?.text == "Close · Owner refused the change")
        }
    }

    @Test(arguments: [ServerErrorCode.unavailable, .outcomeUnknown])
    func failedFirstOpenDropsTheGuessWithoutAKnownOwner(code: ServerErrorCode) async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        try seedAtlasCache(seed, in: directory)
        let work = try #require(seed.machines.values.first { $0.label == "Laptop" }?.state?.works.first?.workId)
        let previousPage = AtlasSelection.work(try #require(seed.work?.works.first?.id))
        let failure = ServerError(code: code.rawValue, message: "Owner did not confirm Open", data: .null)
        await fixture.handleAttendWrites { _, _, _ in throw failure }
        let store = AtlasStore(transport: fixture, directory: directory)
        #expect(!store.openWork.contains(work))
        #expect(store.projection.work(work)?.owner?.machineId == nil)
        store.show(.page(previousPage))
        store.show(.ready)
        let previousVisits = store.preferences.visits

        let opening = try #require(store.open(work))
        #expect(store.openWork.contains(work))
        #expect(store.canvas == .page(.work(work)))
        #expect(!(await opening.value))

        #expect(!store.openWork.contains(work))
        #expect(store.canvas == (code == .outcomeUnknown ? .page(.work(work)) : .ready))
        #expect(store.canvas.selection == (code == .outcomeUnknown ? .work(work) : nil))
        if code != .outcomeUnknown { #expect(store.preferences.visits == previousVisits) }
        #expect(store.notices.current?.text == "Open · \(failure.localizedDescription)")
        #expect(await fixture.callCount == 1)
    }

    @Test(.timeLimit(.minutes(1)))
    func openAndCloseKeepTheirReceiptsWithoutFleetTicks() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        let machine = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
        let state = try #require(snapshot.machines[machine]?.state)
        let closed = try #require(state.works.first)
        let opened = try #require(self.state(state, open: true, at: state.observedAt).works.first)
        #expect(!closed.attended)
        let fence = planning(state) + 1
        let openedReceipt = try receipt(opened, on: machine, planning: fence)
        let closedReceipt = try receipt(closed, on: machine, planning: fence + 1)
        await fixture.handleAttendWrites { _, open, _ in open ? openedReceipt : closedReceipt }
        let store = AtlasStore(transport: fixture, directory: directory)

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.isLive(machine) }

            let opening = try #require(store.open(closed.workId))
            await opening.value
            #expect(store.isOpen(closed.workId))
            #expect(store.open(closed.workId) == nil)
            #expect(store.canSetOpen(closed.workId))

            let closing = try #require(store.close(closed.workId))
            await closing.value
            #expect(!store.isOpen(closed.workId))
            #expect(store.close(closed.workId) == nil)
            #expect(store.canSetOpen(closed.workId))
        }
    }

    @Test func unreachableFreshnessUsesLatestKnownContact() {
        let observed = UnixSeconds(rawValue: 1_796_507_000)
        let contact = UnixSeconds(rawValue: observed.rawValue + 60)
        let unreachable = MachineReport.Reach.unreachable(lastSeenAt: contact, reason: "offline")
        #expect(unreachable.freshness(observedAt: observed) == "\(MachineReport.asOf(contact)) · unreachable: offline")
        #expect(MachineReport.Reach.unreachable(lastSeenAt: observed, reason: "offline")
            .freshness(observedAt: contact) == "\(MachineReport.asOf(contact)) · unreachable: offline")
    }

    @Test(.timeLimit(.minutes(1)))
    func unconfirmedCloseKeepsTheGuessUntilTheOwnerReports() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        let owner = try #require(seed.machines.first { $0.value.label == "Laptop" }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let opened = try state(initial, open: true, at: initial.observedAt)
        let fresh = try state(opened, open: true, at: UnixSeconds(rawValue: opened.observedAt.rawValue + 1))
        await fixture.publishState(.live(value: opened), to: owner)
        await fixture.handleAttendWrites { _, _, _ in
            throw ServerError(code: "outcome_unknown", message: "Owner did not confirm Close", data: .null)
        }
        let store = AtlasStore(transport: fixture, directory: directory)

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.openWork.contains(work) && store.canSetOpen(work) }
            store.show(.page(.work(work)))
            let closing = try #require(store.close(work))
            #expect(!store.openWork.contains(work))
            #expect(!(await closing.value))
            #expect(!store.openWork.contains(work))
            #expect(store.canvas == .allWork)
            #expect(store.notices.current?.text == "Close · Owner did not confirm Close. It may have happened; refresh before retrying.")

            await fixture.publishState(.cached(at: fresh.observedAt, value: fresh), to: owner)
            try await awaitAtlasChange { store.machines[owner]?.state == fresh }
            #expect(!store.openWork.contains(work))

            await fixture.publishState(.live(value: fresh), to: owner)
            try await awaitAtlasChange { store.isLive(owner) }
            #expect(store.openWork.contains(work))
            #expect(store.canSetOpen(work))
            #expect(store.canvas == .allWork)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func openReportCanArriveBeforeTheAcknowledgement() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        try seedAtlasCache(seed, in: directory)
        let owner = try #require(seed.machines.first { $0.value.label == "Laptop" }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let opened = try state(initial, open: true, at: UnixSeconds(rawValue: initial.observedAt.rawValue + 1),
                               planning: planning(initial) + 1)
        let (acknowledgements, acknowledge) = AsyncStream<AttendReceipt>.makeStream()
        defer { acknowledge.finish() }
        await fixture.handleAttendWrites { [weak fixture] _, _, _ in
            await fixture?.publishState(.live(value: opened), to: owner)
            var answers = acknowledgements.makeAsyncIterator()
            guard let answer = await answers.next() else { throw CancellationError() }
            return answer
        }
        let store = AtlasStore(transport: fixture, directory: directory)

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.isLive(owner) }
            let opening = try #require(store.open(work))
            defer { opening.cancel() }
            #expect(store.openWork.contains(work))
            try await awaitAtlasChange { store.machines[owner]?.state == opened }
            acknowledge.yield(try receipt(try #require(opened.works.first), on: owner, planning: planning(opened)))
            #expect(await opening.value)
            let closed = try state(opened, open: false, at: opened.observedAt)
            await fixture.publishState(.live(value: closed), to: owner)
            try await awaitAtlasChange { store.machines[owner]?.state == closed }
            #expect(!store.openWork.contains(work))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func anAttendWaitsForItsMachineToReadItLive() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        try seedAtlasCache(seed, in: directory)
        let owner = try #require(seed.machines.first { $0.value.label == "Laptop" }?.key)
        let initial = try #require(seed.machines[owner]?.state)
        let work = try #require(initial.works.first?.workId)
        let fence = planning(initial) + 1
        let opened = try state(initial, open: true, at: UnixSeconds(rawValue: initial.observedAt.rawValue + 1), planning: fence)
        let closed = try state(initial, open: false, at: UnixSeconds(rawValue: initial.observedAt.rawValue + 2), planning: fence + 1)
        let answer = try receipt(try #require(opened.works.first), on: owner, planning: fence)
        await fixture.handleAttendWrites { _, _, _ in answer }
        let store = AtlasStore(transport: fixture, directory: directory)

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.isLive(owner) }
            let opening = try #require(store.open(work))
            #expect(await opening.value)
            #expect(store.openWork.contains(work))

            await fixture.publishState(.cached(at: opened.observedAt, value: opened), to: owner)
            try await awaitAtlasChange { !store.isLive(owner) && store.machines[owner]?.state == opened }
            await fixture.publishState(.live(value: opened), to: owner)
            try await awaitAtlasChange { store.isLive(owner) }

            await fixture.publishState(.cached(at: closed.observedAt, value: closed), to: owner)
            try await awaitAtlasChange { store.machines[owner]?.state == closed }
            #expect(!store.openWork.contains(work))
        }
    }

    private func planning(_ state: MachineState) -> Int64 {
        state.readAt.domains["planning"] ?? 0
    }

    private func receipt(_ execution: WorkExecution, on machine: String, planning: Int64) throws -> AttendReceipt {
        try AtlasFixtureTransport.receipt(execution, on: machine, revisions: Revisions(["planning": planning]))
    }

    private func state(_ state: MachineState, open: Bool, at: UnixSeconds, planning: Int64? = nil,
                       sentence: String? = nil) throws -> MachineState {
        let data = try JSONEncoder().encode(state)
        var fields = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var works = try #require(fields["works"] as? [[String: Any]])
        works[0]["attended"] = open
        if let sentence { works[0]["sentence"] = sentence }
        fields["works"] = works
        fields["observed_at"] = at.rawValue
        if let planning { fields["read_at"] = ["planning": planning] }
        return try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: fields))
    }

    @Test func sessionHandingBackItsTurnDoesNotMakeWorkReady() async throws {
        let fixture = try AtlasFixtureTransport()
        let snapshot = await fixture.snapshot()
        let projection = AtlasTreeProjection(works: try #require(snapshot.work).works, machines: snapshot.machines)
        let task = try #require(projection.ready.keys.first)
        let peer = try #require(projection.states[task]?.first { $0.label == "Studio Mac" })
        #expect(peer.value.sessions.contains { $0.availability == .available })
        #expect(peer.value.status == .idle)
        #expect(projection.ready[task]?.map(\.label) == ["Laptop"])
    }

    @Test(.timeLimit(.minutes(1)))
    func successfulReadsRestoreTheTreeOnRelaunchAndPreferencesSurvive() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = AtlasStore(transport: fixture, directory: directory)
        #expect(store.projection.entries(.all).isEmpty)
        let snapshot = await fixture.snapshot()
        let work = try #require(snapshot.work?.works.first?.id)
        store.show(.page(.work(work)))
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange {
                store.projection.work(work) != nil && snapshot.machines.keys.allSatisfy { id in
                    store.isLive(id)
                }
            }
            for id in snapshot.machines.keys { await fixture.disconnect(id) }
            group.cancelAll()
        }
        #expect(AtlasSnapshotCache.load(from: directory) == snapshot)
        let callCount = await fixture.callCount
        await store.flushPreferences()
        let relaunched = AtlasStore(transport: fixture, directory: directory)
        #expect(relaunched.preferences == store.preferences)
        #expect(relaunched.projection.entries(.all).count == 250)
        #expect(await fixture.callCount == callCount)
    }

    @Test func corruptFilesAreRemovedWithoutCallingTransport() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let cacheURL = AtlasSnapshotCache.url(in: directory)
        let preferencesURL = DesktopPreferencesStore.url(in: directory)
        try Data("broken".utf8).write(to: cacheURL)
        try Data("broken".utf8).write(to: preferencesURL)

        let store = AtlasStore(transport: fixture, directory: directory)
        #expect(await fixture.callCount == 0)
        #expect(store.projection.entries(.all).isEmpty)
        #expect(store.canvas == .allWork)
        #expect(!store.canStep(.back) && !store.canStep(.forward))
        #expect(!store.preferences.sidebarCollapsed)
        #expect(store.preferences.sidebarFilter == .init())
        #expect(store.preferences.collapsedWork.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: cacheURL.path))
        #expect(!FileManager.default.fileExists(atPath: preferencesURL.path))
    }

    private func temporaryDirectory() throws -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }
}

func seedAtlasCache(_ snapshot: AtlasSnapshotCache.Snapshot, in directory: URL) throws {
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    try JSONEncoder().encode(snapshot).write(to: AtlasSnapshotCache.url(in: directory))
}

/// Wait for the same observable change as the view. Test-level limits bound
/// failures without racing fixture encoding and disk writes against a poll.
@MainActor
func awaitAtlasChange(_ matches: @escaping @MainActor () -> Bool) async throws {
    for await match in Observations({ matches() }) where match { return }
    throw CancellationError()
}
