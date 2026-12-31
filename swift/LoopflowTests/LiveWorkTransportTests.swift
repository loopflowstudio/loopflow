#if os(macOS)
import Foundation
import Loopflow
import Testing
@testable import LoopflowMac

@MainActor
struct LiveWorkTransportTests {
    #if canImport(GhosttyKit)
    @Test(.timeLimit(.minutes(1)))
    func sessionAndChatResumeAfterServerReplacement() async throws {
        try await withPreparedSession(provider: "#!/bin/sh\necho 2.1.302\n") { lf, server, record in
            let location = server.location()
            let transport = LiveWorkTransport(location: location)
            let machine = try await ServerClient.machineID(location: location)
            var sessions = transport.observeSession(record.id, on: machine).makeAsyncIterator()
            #expect(try await sessions.next()?.status.id == record.id)
            let key = SessionTranscriptKey(machineId: nil, sessionId: record.id, task: nil)
            let chat = await SessionTranscriptRegistry(directory: lf.cwd).open(key, query: lf.query(server))
            let host = UUID()
            chat.activate(host)
            defer { chat.deactivate(host) }
            try await eventually("initial transcript", showing: { chat.model.reading.failure?.line ?? "" }) {
                chat.model.reading.current != nil
            }
            await server.stop()
            try await eventually("failed reopen after server stop", showing: { chat.model.reading.failure?.line ?? "" }) {
                chat.model.reading.failure == .sentence("Loopflow server socket is unavailable")
            }
            #expect(chat.model.reading.value != nil)
            chat.model.draft = "Keep this thought"
            _ = try await server.status()
            try await eventually("automatic transcript recovery", showing: { chat.model.reading.failure?.line ?? "" }) {
                chat.model.reading.current != nil
            }
            #expect(try await sessions.next()?.status.id == record.id)
            #expect(chat.model.draft == "Keep this thought")
        }
    }
    #endif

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
                let window = store.window()
                window.setScope(store.projection.scopeParent(of: work))
                window.reveal(work)
                window.selectSidebarWork(work, ordered: window.sidebarEntries.map(\.id), extending: false, toggling: true)
                await window.triage(.complete, works: window.sidebarSelection)
                try #require(window.canUndoTriage, "\(window.notices.current?.text ?? "Complete has no receipt")")
                #expect(try await store.detail(for: work).work.ended?.reason == .completed)
                await window.undoTriage()
                #expect(try await store.detail(for: work).work.ended == nil)
                #expect(!window.canUndoTriage)
            }
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }

    @Test(.timeLimit(.minutes(1)), arguments: [TaskChildPolicy.rehome, .abandon])
    func completeParentWithOpenChild(policy: TaskChildPolicy) async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        @MainActor func create(_ title: String, under parent: WorkId? = nil) async throws -> WorkId {
            let args = ["work", "create", "--title", title, "--json"] + (parent.map { ["--parent", $0.rawValue] } ?? [])
            let result = try await fixture.json(args)
            return WorkId(try #require((result["task"] as? [String: Any])?["id"] as? String))
        }
        let ancestor = try await create("Platform")
        let parent = try await create("Retry budget", under: ancestor)
        let child = try await create("Track attempts", under: parent)
        let server = LocalServerFixture(fixture.lf)
        let store = WorkStore(transport: LiveWorkTransport(location: server.location()), directory: fixture.root)
        do {
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                try await awaitWorkChange {
                    store.projection.work(child) != nil && store.localMachineId.map(store.isLive) == true
                }
                let window = store.window()
                await window.triage(.complete, works: [parent])
                let question = try #require(window.completing)
                #expect(question.moveButtonTitle == "Move Children to Platform")
                #expect(question.shown == [child])
                await window.answerCompleting(policy)
                let reopen = try #require(window.notices.current?.action, "\(window.notices.current?.text ?? "No notice")")
                #expect(reopen.title == "Reopen")
                #expect(!window.canUndoTriage)
                #expect(try await store.detail(for: parent).work.ended?.reason == .completed)
                let result = try await store.detail(for: child).work
                if policy == .rehome {
                    #expect(result.ended == nil)
                    #expect(result.parentId == ancestor)
                } else {
                    #expect(result.ended?.reason == .abandoned)
                }
                reopen.perform()
                try await awaitWorkChange { store.ended(parent) == false }
                #expect(try await store.detail(for: parent).work.ended == nil)
                #expect(try await store.detail(for: child).work == result)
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
        #expect(store.projection.catalog.count == 250)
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
                #expect(store.projection.catalog.count < 250)
                #expect(try await store.detail(for: work).work.id == work)

                let new = try await fixture.json(["work", "create", "--title", "Created while observing", "--json"])
                let created = WorkId(try #require((new["task"] as? [String: Any])?["id"] as? String))
                try await awaitWorkChange { store.projection.work(created)?.title == "Created while observing" }

                let opening = try #require(store.setAttended(true, for: work, notices: NoticeCenter()))
                #expect(store.attendedWork.contains(work))
                #expect(await opening.value)
                try await awaitWorkChange { store.projection.states[work]?.contains { $0.value.attended } == true }
                let closing = try #require(store.setAttended(false, for: work, notices: NoticeCenter()))
                #expect(!store.attendedWork.contains(work))
                #expect(await closing.value)
                try await awaitWorkChange { store.projection.states[work]?.contains { $0.value.attended } != true }
                _ = try await transport.attendWork(work, attended: true, requestID: UUID().uuidString)
                try await awaitWorkChange { store.attendedWork.contains(work) }

                let usage = try #require(try await transport.usage(for: work))
                #expect(usage.totalCostUsd == nil)
                let config = try await ServerClient.read(
                    .configExplain(destination: .object(["kind": .string("personal_global")]), key: "agent"),
                    location: location
                ).decode(ConfigExplain.self)
                #expect(!config.layers.isEmpty)

                // Core clicks ride the served link: Open/Close, detail and usage never spawn `lf`.
                #expect(await spawns.count == 0)

                let route = try await transport.setSetting("codex", for: "agent", in: work)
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
