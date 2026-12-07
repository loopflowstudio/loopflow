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
        let laptop = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
        let studio = try #require(snapshot.machines.first { $0.value.label == "Studio Mac" }?.key)
        let task = try #require(snapshot.machines[laptop]?.state.works.first?.workId)
        let studioState = try #require(snapshot.machines[studio]?.state)

        let store = AtlasStore(transport: fixture, directory: directory)
        #expect(await fixture.callCount == 0)
        #expect(store.projection.entries(.all).count == 250)
        #expect(store.projection.entries(.all).first?.work.title == "My Work")
        #expect(store.projection.ancestors(of: task).map(\.title) == ["Delivery", "Studio", "My Work"])
        for (id, reading) in store.machineStates {
            guard case .cached(let at, let state) = reading.reading else {
                Issue.record("First paint must be cached for \(id).")
                continue
            }
            #expect(at == state.observedAt)
        }
        #expect(store.machineStates.count == 2)
        let runningWork = try #require(studioState.works.first?.workId)
        #expect(store.projection.entries(.running).map(\.id) == store.projection.ancestors(of: runningWork).reversed().map(\.id) + [runningWork])
        #expect(store.projection.states[runningWork]?.first?.cachedAt == studioState.observedAt)
        #expect(store.projection.states[task]?.first { $0.machine.id == laptop }?.value.sentence == "Waiting for review.")
        #expect(store.projection.ready[task]?.count == 1)
        #expect(Set(store.projection.providerLimits.map(\.machine.label)) == ["Studio Mac", "Laptop"])
        let unbound = try #require(store.projection.unboundWorkspaces.first { $0.machine.id == studio })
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
                store.isLive(laptop) && store.isLive(studio)
            }
            let root = try #require(readyIDs.first)
            let liveReach = store.projection.steerReach(for: root)
            #expect(Set(liveReach.sessions.compactMap(\.machine.id)) == [laptop, studio])
            #expect(liveReach.unconfirmedMachines.isEmpty)

            await fixture.publish(.init(machine: studio, label: "Studio Mac",
                reading: .cached(at: studioState.observedAt, value: studioState)))
            try await awaitAtlasChange {
                store.projection.states[runningWork]?.first?.cachedAt == studioState.observedAt
            }
            #expect(!store.projection.entries(.running).isEmpty)
            #expect(store.projection.steerReach(for: root).sessions.compactMap(\.machine.id) == [laptop])

            await fixture.disconnect(studio)
            try await awaitAtlasChange {
                if case .unreachable = store.machineStates[studio]?.reading { return true }
                return false
            }
            guard case .unreachable(let lastSeenAt, let reason) = store.machineStates[studio]?.reading,
                  case .live = store.machineStates[laptop]?.reading else {
                Issue.record("Only the disconnected Machine should be unreachable.")
                return
            }
            #expect(store.machineStates[studio]?.machine == studio)
            #expect(lastSeenAt == studioState.observedAt)
            #expect(reason == "Fixture Machine is offline.")
            #expect(store.projection.entries(.running).isEmpty)
            #expect(store.projection.providerLimits.map(\.machine.id) == [laptop])
            let disconnectedReach = store.projection.steerReach(for: root)
            #expect(disconnectedReach.unconfirmedMachines.compactMap(\.id) == [studio])

            let detail = try await store.detail(for: task)
            let unpriced = detail.spend.machines[1]
            #expect(unpriced.syncedAt != nil)
            #expect(unpriced.costUsd == nil)
            #expect(detail.spend.machines.last?.completeness == .unavailable)
            let area = try #require(detail.lineage.dropLast().last)
            let areaDetail = try await store.detail(for: area.id)
            #expect(areaDetail.work == area)
            #expect(areaDetail.lineage == Array(detail.lineage.dropLast()))
        }

        // Closing the observer cannot leave a live value in memory or on disk.
        guard case .cached = store.machineStates[laptop]?.reading else {
            Issue.record("Closing observation must downgrade live data to cached.")
            return
        }
        let relaunched = AtlasStore(transport: fixture, directory: directory)
        guard case .cached = relaunched.machineStates[laptop]?.reading,
              case .cached = relaunched.machineStates[studio]?.reading else {
            Issue.record("Disk keeps the evidence, never its reader freshness.")
            return
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func watchingAndReadyComeFromTheSameExecutionReport() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let snapshot = await fixture.snapshot()
        let laptop = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
        let studio = try #require(snapshot.machines.first { $0.value.label == "Studio Mac" }?.key)
        let task = try #require(snapshot.machines[laptop]?.state.works.first?.workId)
        try seedAtlasCache(snapshot, in: directory)
        let preferences = DesktopPreferencesStore(directory: directory)
        let legacy = ["openWork": [task.rawValue]]
        try JSONSerialization.data(withJSONObject: legacy).write(to: preferences.url)
        let store = AtlasStore(transport: fixture, directory: directory)
        #expect(store.projection.watched.isEmpty)
        #expect(!store.canSetWatching(task, watching: true))

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.isLive(laptop) && store.isLive(studio) }
            let area = try #require(store.projection.ancestors(of: task).first)
            let watched = try await fixture.setWorkWatching(task, watching: true, on: laptop)
            #expect(watched.status == .ready && watched.watching)
            try await awaitAtlasChange { store.projection.watched == [task] }
            #expect(store.readyCount == 1)
            #expect(store.projection.ready[task]?.map(\.machine.id) == [laptop])
            let idle = try #require(store.projection.states[task]?.first { $0.machine.id == studio }?.value)
            #expect(idle.status == .idle)
            #expect(idle.sessions.first?.availability == .available)
            #expect(store.projection.unboundWorkspaces.contains { $0.value.landing?.state == .blocked })

            await store.setWatching(area.id, watching: true)
            try await awaitAtlasChange { store.projection.watched == [area.id, task] }
            store.show(.page(.work(task)))
            await store.setWatching(task, watching: false)
            try await awaitAtlasChange { store.projection.watched == [area.id] }
            #expect(store.canvas == .page(.work(area.id)))
            #expect(store.readyCount == 1)

            let saved = try JSONSerialization.jsonObject(with: Data(contentsOf: preferences.url)) as? [String: Any]
            #expect(saved?["openWork"] == nil)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func subscribedWorkTreeJoinsPlanningUpdatesWithExistingMachineReports() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let tree = await fixture.workTree(root: nil, depth: nil, includeEnded: false)
        let ready = try #require(tree.works.first { $0.shortName == "record-run" })
        let parent = try #require(ready.parentId)
        let scoped = await fixture.workTree(root: parent, depth: 0, includeEnded: false)
        #expect(scoped.works.map(\.id) == [parent])
        await fixture.publishWorkTree(WorkList(works: tree.works.filter { $0.id != ready.id }, revisions: tree.revisions))

        let store = AtlasStore(transport: fixture, directory: directory)
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.projection.work(parent) != nil && store.projection.states[ready.id] != nil }
            #expect(store.readyCount == 0)
            await fixture.publishWorkTree(tree)
            try await awaitAtlasChange { store.readyCount == 1 }
            #expect(store.projection.entries(.ready).last?.work == ready)
        }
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
                store.projection.entries(.all).count == 250 && snapshot.machines.keys.allSatisfy(store.isLive)
            }
            group.cancelAll()
            try await group.waitForAll()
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
