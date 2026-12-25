#if os(macOS)
import Foundation
import Loopflow
import Testing
@testable import LoopflowMac

@MainActor
struct LiveWorkTransportTests {
    @Test(.timeLimit(.minutes(1)))
    func batchCompleteAndUndoReopenWorkWithACheckout() async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        let created = try await fixture.json(["work", "create", "--title", "Triaged Work", "--json"])
        let work = WorkId(try #require((created["task"] as? [String: Any])?["id"] as? String))
        _ = try await fixture.run(["work", "checkout", work.rawValue, "--json"])
        let server = LocalServerFixture(fixture.lf)
        let store = WorkStore(transport: LiveWorkTransport(location: server.location()), directory: fixture.root)
        do {
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                try await awaitWorkChange {
                    store.projection.work(work) != nil && store.localMachineId.map(store.isLive) == true
                }
                try #require(await store.attend(work)?.value == true)
                store.selectSidebarWork(work, ordered: store.sidebarEntries.map(\.id), extending: false, toggling: true)
                await store.triage(.complete)
                try #require(store.canUndoTriage, "\(store.notices.current?.text ?? "Complete has no receipt")")
                #expect(try await store.detail(for: work).work.ended?.reason == .completed)
                await store.undoTriage()
                #expect(try await store.detail(for: work).work.ended == nil)
                #expect(!store.canUndoTriage)
            }
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }

    @Test(.timeLimit(.minutes(1)))
    func cachedPaintUpgradesToTheLiveTreeAndFollowsWorkOpen() async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        let initial = try await fixture.json(["work", "create", "--title", "Live Work", "--json"])
        let work = WorkId(try #require((initial["task"] as? [String: Any])?["id"] as? String))
        let server = LocalServerFixture(fixture.lf)
        let location = server.location()
        let spawns = SpawnCounter()
        let transport = LiveWorkTransport(location: location) { args, cwd in
            await spawns.record()
            return try await fixture.lf.run(args, cwd: cwd.map(URL.init(fileURLWithPath:)))
        }
        let cacheDirectory = fixture.root.appending(path: "cache")
        try seedWorkCache(await WorkFixtureTransport().snapshot(), in: cacheDirectory)
        let store = WorkStore(transport: transport, directory: cacheDirectory)
        #expect(store.projection.entries(.all).count == 250)
        #expect(!store.machines.isEmpty)
        #expect(store.machines.keys.allSatisfy { !store.isLive($0) })
        #expect(await server.processID == nil)

        do {
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                try await awaitWorkChange {
                    store.projection.work(work) != nil && store.machines.keys.contains { store.isLive($0) }
                }
                #expect(store.projection.entries(.all).count < 250)
                #expect(try await store.detail(for: work).work.id == work)

                let new = try await fixture.json(["work", "create", "--title", "Created while observing", "--json"])
                let created = WorkId(try #require((new["task"] as? [String: Any])?["id"] as? String))
                try await awaitWorkChange { store.projection.work(created)?.title == "Created while observing" }

                let opening = try #require(store.attend(work))
                #expect(store.attendedWork.contains(work))
                #expect(await opening.value)
                try await awaitWorkChange { store.projection.states[work]?.contains { $0.value.attended } == true }
                let closing = try #require(store.unattend(work))
                #expect(!store.attendedWork.contains(work))
                #expect(await closing.value)
                try await awaitWorkChange { store.projection.states[work]?.contains { $0.value.attended } != true }
                _ = try await transport.attendWork(work, attended: true, requestID: UUID().uuidString)
                try await awaitWorkChange { store.attendedWork.contains(work) }

                let usage = try #require(try await store.usage(for: work))
                #expect(usage.totalCostUsd == nil)
                let config = try await ServerClient.read(
                    .configExplain(destination: .object(["kind": .string("personal_global")]), key: "agent"),
                    location: location
                ).decode(ConfigExplain.self)
                #expect(!config.layers.isEmpty)

                // Core clicks ride the served link: Open/Close, detail and usage never spawn `lf`.
                #expect(await spawns.count == 0)

                let route = try await store.setAgent("codex", for: "agent", in: work)
                #expect(route.value == .string("codex"))
                #expect(route.layers.contains { $0.source == .workSetting(workId: work) })
            }
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }
}

private actor SpawnCounter {
    private(set) var count = 0
    func record() { count += 1 }
}
#endif
