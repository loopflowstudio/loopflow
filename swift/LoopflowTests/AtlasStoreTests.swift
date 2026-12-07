import Foundation
import Observation
import Testing

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct AtlasStoreTests {
    @Test(.timeLimit(.minutes(1)))
    func cachedTreePaintsBeforeAnyTransportCallAndMachinesChangeIndependently() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        try seedAtlasCache(snapshot, in: directory)
        let laptop = try #require(snapshot.machines.first { $0.value.machine?.label == "Laptop" }?.key)
        let studio = try #require(snapshot.machines.first { $0.value.machine?.label == "Studio Mac" }?.key)
        let task = try #require(snapshot.machines[laptop]?.state?.works.first?.workId)
        let studioState = try #require(snapshot.machines[studio]?.state)

        let store = AtlasStore(transport: fixture, directory: directory)
        #expect(await fixture.callCount == 0)
        #expect(store.projection.entries(.all).count == 250)
        #expect(store.projection.entries(.all).first?.work.title == "My Work")
        #expect(store.projection.ancestors(of: task).map(\.title) == ["Delivery", "Studio", "My Work"])
        #expect(store.machines.values.allSatisfy { $0.stateReach == .cached(at: nil) })
        #expect(store.machines.count == 2)
        let runningWork = try #require(studioState.works.first?.workId)
        #expect(store.projection.entries(.running).map(\.id) == store.projection.ancestors(of: runningWork).reversed().map(\.id) + [runningWork])
        #expect(store.projection.states[runningWork]?.first?.cachedAt == studioState.observedAt)
        #expect(store.projection.states[task]?.first { $0.machine.id == laptop }?.value.sentence == "Waiting for review.")
        #expect(store.projection.ready[task]?.count == 2)
        #expect(store.projection.worklessReady.count == 2)
        let quota = try #require(store.projection.worklessReady.first { $0.id == .quota("quota:codex-personal:five_hour") })
        #expect(Set(quota.reports.map(\.machine.label)) == ["Studio Mac", "Laptop"])
        let unbound = try #require(store.projection.unboundWorkspaces.first { $0.machine.id == studio })
        #expect(store.projection.worklessReady.contains {
            $0.id == .item(machine: studio, key: "landing:landing_atlas_fixture:3")
        })
        #expect(unbound.value.landing?.state == .blocked)
        #expect(store.projection.unboundSessions.first?.machine.id == laptop)
        let readyIDs = store.projection.entries(.ready).map(\.id)
        #expect(readyIDs == store.projection.ancestors(of: task).reversed().map(\.id) + [task])
        let cachedReach = store.projection.steerReach(for: try #require(readyIDs.first))
        #expect(cachedReach.sessions.isEmpty)
        #expect(Set(cachedReach.unconfirmedMachines.compactMap(\.id)) == [laptop, studio])

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange {
                store.machines.values.allSatisfy { $0.stateReach.isLive && $0.readyReach.isLive }
            }
            let root = try #require(readyIDs.first)
            let liveReach = store.projection.steerReach(for: root)
            #expect(Set(liveReach.sessions.compactMap(\.machine.id)) == [laptop, studio])
            #expect(liveReach.unconfirmedMachines.isEmpty)

            await fixture.publishState(.cached(at: studioState.observedAt, value: studioState), to: studio)
            try await awaitAtlasChange {
                store.projection.states[runningWork]?.first?.cachedAt == studioState.observedAt
            }
            #expect(!store.projection.entries(.running).isEmpty)
            #expect(store.projection.steerReach(for: root).sessions.compactMap(\.machine.id) == [laptop])

            await fixture.disconnect(studio)
            try await awaitAtlasChange {
                if case .unreachable = store.machines[studio]?.stateReach,
                   case .unreachable = store.machines[studio]?.readyReach { return true }
                return false
            }
            #expect(store.isLive(laptop))
            #expect(store.machines[studio]?.stateReach == .unreachable(
                lastSeenAt: studioState.observedAt, reason: "Fixture Machine is offline."))
            #expect(store.projection.entries(.running).map(\.id).contains(runningWork))
            #expect(store.projection.worklessReady.first?.reports.count == 2)
            let disconnectedReach = store.projection.steerReach(for: root)
            #expect(disconnectedReach.unconfirmedMachines.compactMap(\.id) == [studio])

            let detail = try await store.detail(for: task)
            guard case .cached(_, let unpriced) = detail.spend.machines[1],
                  case .unreachable = detail.spend.machines.last else {
                Issue.record("Spend freshness should survive the detail read.")
                return
            }
            #expect(unpriced.costUsd == nil)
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
    func openWorkSurvivesAnUnreachableFirstFrameAndCloseYieldsToTheOwner() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        let owner = try #require(seed.machines.first { $0.value.machine?.label == "Laptop" }?.key)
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
            await fixture.handleOpenWrites { _, _, _ in
                throw ServerError(code: "unavailable", message: "Owner refused the change", data: .null)
            }
            let refused = try #require(store.close(work))
            #expect(!store.openWork.contains(work))
            #expect(store.canvas == .allWork)
            await refused.value
            #expect(store.openWork.contains(work))
            #expect(store.canvas == .page(.work(work)))
            #expect(store.notices.current?.text.contains("Owner refused the change") == true)

            await fixture.handleOpenWrites { _, _, _ in nil }
            let closing = try #require(store.close(work))
            await closing.value
            #expect(!store.openWork.contains(work))
            let peerState = try #require(seed.machines[peer]?.state)
            let newerPeer = try state(peerState, open: false, at: peerState.observedAt + 1)
            await fixture.publishState(.live(value: newerPeer), to: peer)
            try await awaitAtlasChange { store.machines[peer]?.state == newerPeer }
            #expect(!store.openWork.contains(work))

            // The owner reports Open again before this client ever reads Closed.
            let reopened = try state(opened, open: true, at: opened.observedAt + 1)
            await fixture.publishState(.live(value: reopened), to: owner)
            try await awaitAtlasChange { store.machines[owner]?.state == reopened }
            #expect(store.openWork.contains(work))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func openReportCanArriveBeforeTheAcknowledgement() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        try seedAtlasCache(seed, in: directory)
        let initial = try #require(seed.machines.values.first { $0.machine?.label == "Laptop" }?.state)
        let owner = try #require(initial.machine.id)
        let work = try #require(initial.works.first?.workId)
        let opened = try state(initial, open: true, at: initial.observedAt + 1)
        let (acknowledgements, acknowledge) = AsyncStream<Int64>.makeStream()
        defer { acknowledge.finish() }
        await fixture.handleOpenWrites { [weak fixture] _, _, _ in
            await fixture?.publishState(.live(value: opened), to: owner)
            var answers = acknowledgements.makeAsyncIterator()
            return await answers.next()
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
            acknowledge.yield(opened.observedAt)
            await opening.value
            let closed = try state(opened, open: false, at: opened.observedAt)
            await fixture.publishState(.live(value: closed), to: owner)
            try await awaitAtlasChange { store.machines[owner]?.state == closed }
            #expect(!store.openWork.contains(work))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func firstOpenLearnsItsOwnerWhenACachedOpenReportTurnsLive() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let seed = await fixture.snapshot()
        try seedAtlasCache(seed, in: directory)
        let initial = try #require(seed.machines.values.first { $0.machine?.label == "Laptop" }?.state)
        let owner = try #require(initial.machine.id)
        let work = try #require(initial.works.first?.workId)
        let opened = try state(initial, open: true, at: initial.observedAt + 1)
        let closed = try state(initial, open: false, at: initial.observedAt + 2)
        await fixture.handleOpenWrites { _, _, _ in opened.observedAt }
        let store = AtlasStore(transport: fixture, directory: directory)

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.isLive(owner) }
            let opening = try #require(store.open(work))
            await opening.value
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

    private func state(_ state: MachineState, open: Bool, at: Int64) throws -> MachineState {
        let data = try JSONEncoder().encode(state)
        var fields = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var works = try #require(fields["works"] as? [[String: Any]])
        works[0]["open"] = open
        fields["works"] = works
        fields["observed_at"] = at
        return try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: fields))
    }

    @Test func sessionHandingBackItsTurnDoesNotMakeWorkReady() async throws {
        let fixture = try AtlasFixtureTransport()
        let snapshot = await fixture.snapshot()
        let states = snapshot.machines.compactMapValues(\.state)
        let ready = try snapshot.machines.compactMapValues(\.ready).mapValues { list in
            let data = try JSONEncoder().encode(list)
            var fields = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
            fields["items"] = []
            return try JSONDecoder().decode(ReadyList.self, from: JSONSerialization.data(withJSONObject: fields))
        }
        let machines = states.map { id, state in
            (id, AtlasMachine(state: state, ready: ready[id], stateReach: .live, readyReach: .live))
        }
        let projection = AtlasTreeProjection(works: try #require(snapshot.work).works,
                                             machines: Dictionary(uniqueKeysWithValues: machines))
        #expect(projection.states.values.joined().contains {
            $0.value.sessions.contains { $0.availability == .available }
        })
        #expect(projection.entries(.ready).isEmpty)
        #expect(projection.worklessReady.isEmpty)
    }

    @Test func cachedReadyFollowsTheTasksOwnOpenMembershipWithoutMachineState() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        var snapshot = await fixture.snapshot()
        let laptop = try #require(snapshot.machines.first { $0.value.machine?.label == "Laptop" }?.key)
        let list = try #require(snapshot.machines[laptop]?.ready)
        let item = try #require(list.items.first {
            if case .checkpoint = $0.kind { return true }
            return false
        })
        let task = try #require(item.workId)
        snapshot.machines[laptop]?.state = nil
        try seedAtlasCache(snapshot, in: directory)
        let store = AtlasStore(transport: fixture, directory: directory)
        let area = try #require(store.projection.ancestors(of: task).first)

        let openingArea = store.open(area.id)
        let openingTask = store.open(task)
        #expect(store.machines[laptop]?.state == nil)
        #expect(store.readyCount == 3)
        #expect(store.projection.readyReports(for: task, open: store.openWork).map(\.value) == list.items.filter {
            $0.workId == task && $0 != item
        })
        let parked = try #require(store.projection.reportedCheckpoints(for: task).first)
        #expect(item.kind == .checkpoint(checkpoint: parked.value))
        #expect(parked.cachedAt == list.observedAt)
        #expect(parked.machine.id == laptop)

        await openingArea?.value
        await openingTask?.value
        let closing = store.close(task)
        #expect(store.canvas == .page(.work(area.id)))
        #expect(store.readyCount == 4)
        let report = try #require(store.projection.readyReports(for: task, open: store.openWork)
            .first { $0.value == item })
        #expect(report.cachedAt == parked.cachedAt)
        #expect(report.machine == parked.machine)
        await closing?.value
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
        store.preferences = DesktopPreferences(selection: .work(work))
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange {
                store.projection.work(work) != nil && snapshot.machines.keys.allSatisfy { id in
                    store.machines[id]?.readyReach.isLive == true && store.isLive(id)
                }
            }
            for id in snapshot.machines.keys { await fixture.disconnect(id) }
            group.cancelAll()
        }
        #expect(AtlasSnapshotCache(directory: directory).load() == snapshot)
        let callCount = await fixture.callCount
        let relaunched = AtlasStore(transport: fixture, directory: directory)
        #expect(relaunched.preferences == store.preferences)
        #expect(relaunched.projection.entries(.all).count == 250)
        #expect(await fixture.callCount == callCount)
    }

    @Test func corruptFilesAreRemovedWithoutCallingTransport() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let cache = AtlasSnapshotCache(directory: directory)
        let preferences = DesktopPreferencesStore(directory: directory)
        try Data("broken".utf8).write(to: cache.url)
        try Data("broken".utf8).write(to: preferences.url)

        let store = AtlasStore(transport: fixture, directory: directory)
        #expect(await fixture.callCount == 0)
        #expect(store.projection.entries(.all).isEmpty)
        #expect(store.preferences == DesktopPreferences())
        #expect(!FileManager.default.fileExists(atPath: cache.url.path))
        #expect(!FileManager.default.fileExists(atPath: preferences.url.path))
    }

    private func temporaryDirectory() throws -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }
}

func seedAtlasCache(_ snapshot: AtlasSnapshotCache.Snapshot, in directory: URL) throws {
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    try JSONEncoder().encode(snapshot).write(to: AtlasSnapshotCache(directory: directory).url)
}

/// Wait for the same observable change as the view. Test-level limits bound
/// failures without racing fixture encoding and disk writes against a poll.
@MainActor
func awaitAtlasChange(_ matches: @escaping @MainActor () -> Bool) async throws {
    for await match in Observations({ matches() }) where match { return }
    throw CancellationError()
}
