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
            chat.activate(host, as: .init(window: UUID(), showing: .chat, visible: true))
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
        let work = try await fixture.createWork("Triaged Work")
        _ = try await fixture.run(["work", "checkout", work.rawValue, "--json"])
        try await withLiveWindow(fixture, showing: work) { window in
            window.setScope(window.store.projection.scopeParent(of: work))
            window.reveal(work)
            window.selectSidebarWork(work, ordered: window.sidebarEntries.map(\.id), extending: false, toggling: true)
            await window.triage(.complete, works: window.sidebarSelection)
            try #require(window.canUndoTriage, "\(window.notices.current?.text ?? "Complete has no receipt")")
            #expect(try await window.store.detail(for: work).work.ended?.reason == .completed)
            await window.undoTriage()
            #expect(try await window.store.detail(for: work).work.ended == nil)
            #expect(!window.canUndoTriage)
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func abandonLeafRequiresConfirmation(dirty: Bool) async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        let work = try await fixture.createWork("Drop this approach")
        var file: URL?
        if dirty {
            let checkout = try await fixture.json(["work", "checkout", work.rawValue, "--json"])
            let path = try #require(checkout["worktree"] as? String)
            let unsaved = URL(fileURLWithPath: path).appendingPathComponent("unsaved")
            try Data("keep".utf8).write(to: unsaved)
            file = unsaved
        }
        try await withLiveWindow(fixture, showing: work) { window in
            await window.triage(.abandon, works: [work])
            let question = try #require(window.asking)
            #expect(question.preview.parents.isEmpty)
            #expect(try await window.store.detail(for: work).work.ended == nil)
            await window.answer(question, with: nil)
            #expect(try await window.store.detail(for: work).work.ended?.reason == .abandoned)
            #expect(window.asking == nil)
            if let file {
                #expect(try Data(contentsOf: file) == Data("keep".utf8))
                let label = work.rawValue.replacingOccurrences(of: "task_", with: "").prefix(6)
                #expect(window.notices.event?.text == "\(label) is canceled. Checkout has uncommitted changes. Discard them: lf work abandon \(label) --force")
                let show = try #require(window.notices.event?.action)
                #expect(show.title == "Show")
                try await awaitWorkChange { window.store.projection.work(work) == nil }
                show.perform()
                let checkout = try #require(window.store.projection.workspace(window.canvas)?.value)
                #expect(checkout.workId == work)
                try await awaitWorkChange {
                    window.store.projection.workspace(window.canvas)?.value.retirement?.cause == .uncommittedChanges
                }
                #expect(!window.store.canOperateWorkspace(window.canvas))
                let address = try #require(window.store.projection.checkouts(for: window.canvas).first)
                let changes = try await window.deck.query.workspaceChanges(address)
                #expect(changes.files.contains { $0.path == "unsaved" && $0.untracked })
                #expect(try await window.deck.query.workspaceFile(address, path: "unsaved").content == "keep")
                let result = try await fixture.run(["work", "abandon", String(label), "--force"])
                try #require(result == "\(label): canceled\n")
                try await awaitWorkChange { window.store.projection.workspace(address.place) == nil }
                #expect(!FileManager.default.fileExists(atPath: checkout.path))
            } else {
                #expect(window.notices.current == nil)
            }
            #expect(!window.canUndoTriage)
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: [WorkEnding.complete, .abandon], [TaskChildPolicy.rehome, .abandon])
    func endParentWithOpenChild(ending: WorkEnding, policy: TaskChildPolicy) async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        let ancestor = try await fixture.createWork("Platform")
        let parent = try await fixture.createWork("Retry budget", under: ancestor)
        let child = try await fixture.createWork("Track attempts", under: parent)
        try await withLiveWindow(fixture, showing: child) { window in
            await window.triage(.end(ending), works: [parent])
            let question = try #require(window.asking)
            #expect(question.preview.moveTitle == "Move Children to Platform")
            #expect(question.preview.descendants == [child])
            await window.answer(question, with: policy)
            #expect(!window.canUndoTriage)
            let reason = try await window.store.detail(for: parent).work.ended?.reason
            #expect(reason == (ending == .complete ? .completed : .abandoned))
            let result = try await window.store.detail(for: child).work
            if policy == .rehome {
                #expect(result.ended == nil)
                #expect(result.parentId == ancestor)
            } else {
                #expect(result.ended?.reason == .abandoned)
            }
            if ending == .abandon {
                #expect(window.notices.current == nil)
                return
            }
            let reopen = try #require(window.notices.current?.action, "\(window.notices.current?.text ?? "No notice")")
            #expect(reopen.title == "Reopen")
            reopen.perform()
            try await awaitWorkChange { window.store.ended(parent) == false }
            #expect(try await window.store.detail(for: parent).work.ended == nil)
            #expect(try await window.store.detail(for: child).work == result)
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: [WorkEnding.complete, .abandon])
    func endParentRefreshesAStaleSheetWithoutSettlingAnyChildren(ending: WorkEnding) async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        let ancestor = try await fixture.createWork("Platform")
        let parent = try await fixture.createWork("Retry budget", under: ancestor)
        let first = try await fixture.createWork("Track attempts", under: parent)
        try await withLiveWindow(fixture, showing: first) { live in
            // Freeze one live reading so neither CLI addition reaches the window's tree.
            let transport = live.store.transport
            var feed = await transport.observeWorkTree(includeEnded: false).makeAsyncIterator()
            let list = try #require(try await feed.next()?.current)
            let snapshot = DesktopSnapshotCache.Snapshot(work: list, machines: live.store.machines)
            let store = WorkStore(transport: transport, directory: fixture.root.appending(path: "stale"),
                                  snapshot: snapshot, localMachineId: live.store.localMachineId)
            let window = store.window()
            let second = try await fixture.createWork("Limit retries", under: parent)
            #expect(store.projection.work(second) == nil)
            await window.triage(.end(ending), works: [parent])
            let original = try #require(window.asking)
            #expect(Set(original.preview.parents.flatMap(\.children).map(\.id)) == [first, second])
            let third = try await fixture.createWork("Report exhaustion", under: parent)
            await window.answer(original, with: .abandon)
            let refreshed = try #require(window.asking, "\(window.notices.current?.text ?? "No question")")
            #expect(refreshed.id != original.id)
            #expect(refreshed.ending == ending)
            #expect(Set(refreshed.preview.parents.flatMap(\.children).map(\.id)) == [first, second, third])
            #expect(window.notices.current == nil)
            for id in [parent, first, second, third] {
                #expect(try await store.detail(for: id).work.ended == nil)
            }
        }
    }

    private func withLiveWindow(_ fixture: WorkCLIFixture, showing work: WorkId,
                                _ test: @MainActor (WorkWindow) async throws -> Void) async throws {
        let server = LocalServerFixture(fixture.lf)
        let store = WorkStore(transport: LiveWorkTransport(location: server.location()), directory: fixture.root)
        do {
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                try await awaitWorkChange {
                    store.projection.work(work) != nil && store.localMachineId.map(store.isLive) == true
                }
                try await test(store.fixtureWindow(query: fixture.lf.query(server)))
            }
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }

    @Test(.timeLimit(.minutes(1)))
    func routingReplacesAWorkPinAndInheritsAgain() async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        try Data("agents: [claude]\nclaude: {model: fable}\n".utf8)
            .write(to: fixture.repo.appending(path: ".lf/config.yaml"))
        let work = try await fixture.createWork("Tune routes")
        try await withLiveWindow(fixture, showing: work) { window in
            let transport = window.store.transport
            let parent = try #require(window.store.projection.work(work)?.parentId)
            try await transport.preferAgent("pi", for: "implement", in: parent)
            let source = ConfigLayerSource.workSetting(workId: work)
            _ = try await transport.setSetting("pi", for: "skill.implement.agent", in: work)
            let pinned = try await transport.routing(for: work)
            #expect(pinned["implement"] == .resolved(agentOrder: AgentOrder(order: ["pi"], pinned: true), source: source))

            try await transport.preferAgent("codex", for: "implement", in: work)
            let preferred = try await transport.routing(for: work)
            let fallbacks = ["claude:fable", "claude:opus", "claude:sonnet", "claude:haiku"]
            #expect(preferred["implement"] == .resolved(
                agentOrder: AgentOrder(order: ["codex"] + fallbacks, pinned: false), source: source))
            let layers = try await transport.setting("skill.implement.agent", in: work)
            #expect(layers.layers.contains { $0.source == source && $0.value == .set(value: .string("codex")) })

            try await transport.preferAgent(nil, for: "implement", in: work)
            let inherited = try await transport.routing(for: work)
            #expect(inherited["implement"] == .resolved(
                agentOrder: AgentOrder(order: ["pi"] + fallbacks, pinned: false),
                source: .workSetting(workId: parent)))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func cachedPaintUpgradesToTheLiveTreeAndFollowsWorkOpen() async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        let work = try await fixture.createWork("Live Work")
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

                let created = try await fixture.createWork("Created while observing")
                try await awaitWorkChange { store.projection.work(created)?.title == "Created while observing" }

                let opening = try #require(store.setAttended(true, for: work, notices: NoticeCenter()))
                #expect(store.attendedWork.contains(work))
                let local = try #require(store.localMachineId)
                #expect(await opening.value == [local])
                try await awaitWorkChange { store.projection.states[work]?.contains { $0.value.attended } == true }
                let closing = try #require(store.setAttended(false, for: work, notices: NoticeCenter()))
                #expect(!store.attendedWork.contains(work))
                #expect(await closing.value == [local])
                try await awaitWorkChange { store.projection.states[work]?.contains { $0.value.attended } != true }
                _ = try await transport.attendWork(work, attended: true, on: local, requestID: UUID().uuidString)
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

private extension WorkCLIFixture {
    @MainActor func createWork(_ title: String, under parent: WorkId? = nil) async throws -> WorkId {
        let args = ["work", "create", "--title", title, "--json"] + (parent.map { ["--parent", $0.rawValue] } ?? [])
        let result = try await json(args)
        return WorkId(try #require((result["task"] as? [String: Any])?["id"] as? String))
    }
}

private actor SpawnCounter {
    private(set) var count = 0
    func record() { count += 1 }
}
#endif
