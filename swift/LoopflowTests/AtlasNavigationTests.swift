import AppKit
import Foundation
import WebKit
import Testing

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct AtlasNavigationTests {
    @Test func needsMeUsesLiveFleetEvidenceAndRollsUpCollapsedBranches() async throws {
        let fixture = try AtlasFixtureTransport()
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
        execution["status"] = "idle"
        var interrupted = execution
        run["state"] = "interrupted"
        interrupted["primary_run"] = run
        interrupted["work_id"] = works[5].id.rawValue
        interrupted["sentence"] = "Implement was interrupted."
        body["works"] = [execution, interrupted]
        remote = try decode(body)
        machines[studio]?.state = remote

        // This Ready machine report contains a blocked landing and an incident.
        var local = try loadFixture("contract_machine_state.json")
        var rows = try #require(local["works"] as? [[String: Any]])
        rows[0]["checkpoints"] = []
        rows[0]["primary_run"] = NSNull()
        rows[0]["sentence"] = "Required checks did not pass."
        local["works"] = rows
        machines[laptop]?.state = try decode(local)

        let projection = AtlasTreeProjection(works: works, machines: machines)
        #expect(projection.attention[reply.workId]?.map(\.value) == [
            .reply(sentence: "Required checks did not pass."), .stopped(sentence: "Failing checks · contract fixtures"),
        ])
        #expect(projection.attention[failed.workId]?.first?.value == .stopped(sentence: "Implement exited with status 1."))
        #expect(projection.attention[works[5].id]?.first?.value == .stopped(sentence: "Implement was interrupted."))
        let expected: Set<WorkId> = [reply.workId, failed.workId, works[5].id]
        let needsMe = AtlasSidebarFilter(needsMe: true)
        let expanded = projection.sidebarTree(open: [], filter: needsMe, collapsed: [], active: failed.workId)
        #expect(Set(expanded.filter { $0.attention != nil }.map(\.id)) == expected)
        #expect(projection.attention.count == expected.count)
        #expect(expanded.first { $0.id == parent }?.attention == nil)

        let collapsed = projection.sidebarTree(open: [], filter: needsMe, collapsed: [parent], active: failed.workId)
        let group = try #require(collapsed.last)
        #expect(group.id == parent)
        #expect(group.hidesActive)
        #expect(group.attention?.value == .stopped(sentence: "Failing checks · contract fixtures"))

        let stopped = AtlasSidebarFilter(run: .stopped, needsMe: true, machine: studio)
        let filtered = projection.sidebarTree(open: [], filter: stopped, collapsed: [], active: nil)
        #expect(filtered.filter { $0.attention != nil }.map(\.id) == [failed.workId, works[5].id])

        machines[studio]?.stateReach = .unreachable(lastSeenAt: remote.observedAt, reason: "offline")
        let cached = AtlasTreeProjection(works: works, machines: machines)
        #expect(Set(cached.attention.keys) == [reply.workId])
        #expect(cached.sidebarTree(open: [failed.workId], filter: .init(run: .stopped),
                                    collapsed: [], active: nil).isEmpty)
        #expect(cached.sidebarTree(open: [failed.workId], filter: .init(machine: studio),
                                    collapsed: [], active: nil).last?.id == failed.workId)
    }

    @Test(.timeLimit(.minutes(1)))
    func doneLoadsEndedWorkOnDemandAndRestoresSidebarPreferences() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedAtlasCache(await fixture.snapshot(), in: directory)
        let store = AtlasStore(transport: fixture, directory: directory)
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }

            try await awaitAtlasChange { store.projection.attention.count == 1 }
            let checkpoint = try #require(store.projection.attention.first)
            #expect(checkpoint.value.first?.value == .reply(sentence: "Waiting for review."))
            #expect(store.navigationTargets.isEmpty)
            store.preferences.sidebarFilter.needsMe = true
            #expect(store.navigationTargets.last == .work(checkpoint.key))
            let index = try #require(store.navigationTargets.firstIndex(of: .work(checkpoint.key)))
            #expect(AtlasAction.sidebar.perform(store))
            #expect(AtlasAction.numbered[index].perform(store))
            #expect(store.canvas == .page(.work(checkpoint.key)))
            store.preferences.sidebarFilter.needsMe = false
            store.preferences.sidebarFilter.run = .done
            try await awaitAtlasChange { store.sidebarEntries.last?.work.ended != nil }
            let ended = try #require(store.sidebarEntries.last)
            #expect(ended.work.title == "Retired fixture")
            #expect(!store.isOpen(ended.id))

            let parent = try #require(ended.work.parentId)
            store.toggleSidebarBranch(parent)
            #expect(store.navigationTargets.last == .work(parent))
            let relaunched = AtlasStore(transport: fixture, directory: directory)
            #expect(relaunched.preferences == store.preferences)

            store.preferences.sidebarFilter.run = .any
            try await awaitAtlasChange { store.projection.work(ended.id) == nil }
            #expect(store.navigationTargets.isEmpty)
            #expect(await fixture.workTreeScopes == [false, true, false])
        }
    }

    @Test func olderDesktopPreferencesKeepTheirSelection() throws {
        let old = try JSONDecoder().decode(DesktopPreferences.self, from: Data("""
            {"selection":{"work":{"_0":"task_old"}}}
            """.utf8))
        #expect(old.visits.current.canvas.selection == .work(WorkId("task_old")))
        #expect(old.sidebarFilter == AtlasSidebarFilter())
        #expect(old.collapsedWork.isEmpty)
    }

    @Test func historyRestoresPaneAndScrollAndKeepsRecentsOnANewBranch() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = AtlasStore(transport: fixture, directory: directory)
        let local = AtlasSelection.work(WorkId("task_local"))
        let remote = AtlasSelection.session(machineId: "studio", id: "session_remote")
        let checkout = AtlasSelection.workspace(machineId: "rental", id: WorkspaceId(rawValue: "ws_rental"))
        let pane = AtlasVisit.Focus.terminal(.init(machine: "studio", id: "session_remote"))

        store.noteScroll(74, on: .allWork)
        store.show(.page(local))
        store.noteFocus(.composer, on: .page(local))
        store.noteScroll(345, on: .page(local))
        store.show(.page(remote))
        store.noteFocus(pane, on: .page(remote))
        store.noteScroll(82, on: .page(remote))

        #expect(AtlasAction.back.perform(store))
        #expect(store.canvas == .page(local))
        #expect(store.restoringVisit.focus == .composer)
        #expect(store.restoringVisit.scrollOffsetY == 345)
        #expect(store.recent == [local, remote])

        store.step(.back)
        #expect(store.canvas == .allWork)
        #expect(store.restoringVisit.scrollOffsetY == 74)
        store.step(.forward)
        store.step(.forward)
        #expect(store.canvas == .page(remote))
        #expect(store.restoringVisit.focus == pane)
        #expect(store.restoringVisit.scrollOffsetY == 82)

        store.step(.back)
        store.show(.page(checkout))
        #expect(!store.canStep(.forward))
        #expect(store.recent == [checkout, local, remote])
        let relaunched = AtlasStore(transport: fixture, directory: directory)
        #expect(relaunched.canvas == .page(checkout))
        #expect(relaunched.recent == store.recent)
        relaunched.step(.back)
        #expect(relaunched.restoringVisit.scrollOffsetY == 345)
    }

    @Test func historyCapsVisitsAndDeduplicatesRecentTargets() throws {
        var log = AtlasVisitLog()
        for index in 1...80 { log.record(AtlasVisit(canvas: .page(.work(.init("task_\(index)"))))) }
        #expect(log.recent.count == 64)
        #expect(log.recent.last == .work(.init("task_17")))

        log.record(AtlasVisit(canvas: .page(.work(.init("task_75")))))
        #expect(log.recent.first == .work(.init("task_75")))
        #expect(log.recent.count == 63)
        #expect(try JSONDecoder().decode(AtlasVisitLog.self, from: JSONEncoder().encode(log)) == log)
    }

    @Test(arguments: [false, true])
    func modifierReleaseCommitsWithTerminalOrWebFocus(web: Bool) throws {
        bootstrapLoopflowApp()
        let fixture = try AtlasFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = AtlasStore(transport: fixture, directory: directory)
        let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 300, height: 200),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let responder: NSView = web ? NonStealingWKWebView(frame: .zero, configuration: WKWebViewConfiguration())
            : GhosttyMetalView(terminal: .session("fixture", machineId: "local"))
        (responder as? NonStealingWKWebView)?.allowsProgrammaticFocus = true
        window.contentView?.addSubview(responder)
        #expect(window.makeFirstResponder(responder))
        let monitor = AtlasKeyMonitor.Coordinator(store: store)
        monitor.install(for: responder)
        defer { monitor.uninstall(); window.close() }

        let first = AtlasSelection.work(WorkId("task_first"))
        let second = AtlasSelection.session(machineId: "studio", id: "session_second")
        let third = AtlasSelection.workspace(machineId: "rental", id: WorkspaceId(rawValue: "ws_third"))
        store.show(.page(first))
        store.show(.page(second))
        store.show(.page(third))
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
        #expect(store.canvas == .page(third))
        #expect(!monitor.handle(release, in: window))
        #expect(store.canvas == .page(first))
        #expect(store.switcher.mode == nil)

        #expect(monitor.handle(tab, in: window))
        #expect(monitor.handle(escape, in: window))
        #expect(!monitor.handle(release, in: window))
        #expect(store.canvas == .page(first))
        for boundary in [NSWindow.didResignKeyNotification, NSWindow.willBeginSheetNotification] {
            #expect(monitor.handle(tab, in: window))
            NotificationCenter.default.post(name: boundary, object: window)
            #expect(store.switcher.mode == nil)
            #expect(!monitor.handle(release, in: window))
            #expect(store.canvas == .page(first))
        }

        let ordinaryM = try event(.keyDown, flags: [], text: "m", code: 46)
        #expect(!monitor.handle(ordinaryM, in: window))
        #expect(store.canvas == .page(first))
    }

    @Test(.timeLimit(.minutes(1)))
    func needsMeJumpUsesLiveRepliesThenMountedPromptsThenStoppedWork() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedAtlasCache(await fixture.snapshot(), in: directory)
        let store = AtlasStore(transport: fixture, directory: directory)
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.projection.attentionOrder.count == 1 && store.machines.values.allSatisfy { $0.stateReach.isLive } }

            let reply = try #require(store.projection.attentionOrder.first)
            let studio = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
            let prompt = AtlasTreeProjection.SessionAddress(machine: studio, id: "session_atlas_fixture")
            let promptWork = try #require(store.projection.work(for: prompt))
            let stopped = try #require(store.projection.entries(.all).first { $0.work.shortName == "fixture-8" }?.id)

            var remote = try fields(#require(store.machines[studio]?.state))
            var executions = try #require(remote["works"] as? [[String: Any]])
            var failed = executions[0]
            failed["work_id"] = stopped.rawValue
            failed["status"] = "idle"
            failed["sessions"] = []
            var run = try #require(failed["primary_run"] as? [String: Any])
            run["state"] = "failed"
            failed["primary_run"] = run
            failed["sentence"] = "Implement exited with an error."
            executions.append(failed)
            remote["works"] = executions
            await fixture.publishState(.live(value: try decode(remote)), to: studio)
            try await awaitAtlasChange { store.projection.attention[stopped] != nil }
            await store.observeProgramStatuses([prompt: .blocked])

            #expect(store.projection.attentionOrder == [reply, promptWork, stopped])
            #expect(AtlasAction.sidebar.perform(store))
            #expect(store.preferences.sidebarCollapsed)
            store.show(.allWork)
            for (work, focus) in [(reply, AtlasVisit.Focus.composer), (promptWork, .terminal(prompt)), (stopped, .page), (reply, .composer)] {
                #expect(AtlasAction.needsMe.perform(store))
                #expect(store.canvas == .page(.work(work)))
                #expect(store.restoringVisit.focus == focus)
            }
            store.step(.back)
            #expect(store.canvas == .page(.work(stopped)))
            await store.observeProgramStatuses([prompt: .error])
            #expect(store.projection.attention[promptWork]?.first?.value ==
                    .stopped(sentence: "Terminal reported an error.", session: prompt))
            await fixture.disconnect(studio)
            try await awaitAtlasChange { store.projection.attentionOrder == [reply] }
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
