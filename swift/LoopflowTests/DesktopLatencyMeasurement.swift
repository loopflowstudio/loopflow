#if os(macOS)
import AppKit
import os
import SwiftUI
import Testing
@testable import Loopflow
@testable import LoopflowMac

/// Invoked by desktop_latency.py with a private cache, socket and owned Work.
@Suite(.requiresDisplay, .serialized)
@MainActor
final class DesktopLatencyMeasurement {
    private struct Trial: Decodable {
        let socket: String
        let machine: String
        let work: WorkId
        let session: String
        let checkpointWork: WorkId
        let terminalCount: Int
        let cachedWorks: Int
        let processName: String
    }

    private struct Result: Encodable {
        var display = false
        var measurements: [String: Double] = [:]
    }

    private var result = Result()

    @Test(.enabled(if: ProcessInfo.processInfo.environment["LF_DESKTOP_MEASUREMENT"] != nil))
    func mountedWork() async throws {
        let path = try #require(ProcessInfo.processInfo.environment["LF_DESKTOP_MEASUREMENT"])
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        let trial = try JSONDecoder().decode(Trial.self, from: Data(contentsOf: directory.appending(path: "trial.json")))
        ProcessInfo.processInfo.processName = trial.processName
        _ = NSApplication.shared
        result.display = !NSScreen.screens.isEmpty
        // Keep completed journeys even when a later assertion stops the trial.
        defer {
            #expect(throws: Never.self) {
                try JSONEncoder().encode(result).write(to: directory.appending(path: "result.json"))
            }
        }
        if result.display {
            try await measure(trial, in: directory)
        }
    }

    private func makeWindow() -> NSWindow {
        // Expose only this test process's controls for the dock and header checks.
        NSApp.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 1150, height: 740),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        return window
    }

    private func deck(in directory: URL) -> WorkSessionDeckStore {
        let query = RegistryQuery(subscribeRead: { _ in
            let (lines, continuation) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
            return ServerWatch(updates: lines, checkpoint: { _ in }, cancel: { continuation.finish() })
        }) { _, _ in
            Issue.record("Unexpected Desktop subprocess")
            throw CancellationError()
        }
        return WorkSessionDeckStore(query: query, transcripts: SessionTranscriptRegistry(directory: directory))
    }

    private func measure(_ trial: Trial, in directory: URL) async throws {
        let connections = OSAllocatedUnfairLock(initialState: 0)
        let location = ServerLocation(startsServer: false) { _ in
            connections.withLock { $0 += 1 }
            let status = ["socket": JSONValue.string(trial.socket), "ready": .bool(true)]
            return String(decoding: try JSONEncoder().encode(status), as: UTF8.self)
        }
        let transport = LiveWorkTransport(location: location) { _, _ in
            Issue.record("Unexpected Desktop subprocess")
            throw CancellationError()
        }
        let cacheURL = DesktopSnapshotCache.url(in: directory)
        let seeded = try #require(cacheModified(at: cacheURL))
        let start = ProcessInfo.processInfo.systemUptime
        let snapshot = DesktopSnapshotCache.load(from: directory)
        let workWindow = WorkStore(transport: transport, directory: directory, snapshot: snapshot).window(deck: deck(in: directory))
        let window = makeWindow()
        defer { window.contentView = nil; window.close() }
        _ = window.measureFrame {
            window.contentView = NSHostingView(rootView: WorkWindowView(window: workWindow)
                .transaction { $0.disablesAnimations = true })
            window.orderFront(nil)
        }
        let drawn = ProcessInfo.processInfo.systemUptime
        let cached = workWindow.store.projection.catalog.count
        try #require(cached == trial.cachedWorks && cached > 0)
        try #require(window.contentView?.tallestScrollView?.documentView != nil)
        try #require(connections.withLock { $0 } == 0)
        result.measurements["cached_tree_draw"] = (drawn - start) * 1000

        let observation = Task { await workWindow.store.observe() }
        defer { observation.cancel() }
        try await wait(for: "live Work and Machine readings") {
            workWindow.store.isLive(trial.machine) && workWindow.store.canSetAttended(trial.work)
                && workWindow.store.projection.work(trial.work) != nil
        }
        window.makeKey()
        try await attendance(trial.work, workWindow: workWindow, window: window, directory: directory)
        try await wait(for: "updated Desktop cache") {
            cacheModified(at: cacheURL).map { $0 > seeded } == true
        }
        try await outliner(trial.work, workWindow: workWindow, window: window)
        try await replies(trial, workWindow: workWindow, window: window)

        #if canImport(GhosttyKit)
        try await measureStreamingSwitch(trial, in: directory, workWindow: workWindow, window: window)
        try await measureToggle(in: directory.appending(path: "toggle"))
        #endif
    }

    private func attendance(_ work: WorkId, workWindow: WorkWindow, window: NSWindow, directory: URL) async throws {
        let target = ViewAddress.Place.work(work)
        workWindow.navigate(to: .init(place: target))
        for attend in [true, false] {
            let metric = attend ? "open_echo" : "close_echo"
            var write: Task<Bool, Never>?
            var echoed = false
            let timing = window.measureFramePhases {
                write = workWindow.store.setAttended(attend, for: work, notices: workWindow.notices)
                echoed = workWindow.store.isAttended(work) == attend && workWindow.canvas == target
            }
            try #require(echoed)
            result.measurements["\(metric)_action"] = timing.action
            result.measurements["\(metric)_draw"] = timing.total
            try #require(await write?.value == true)
            try await wait(for: "committed attendance") {
                (workWindow.store.projection.attendedOwners[work] != nil) == attend && workWindow.store.canSetAttended(work)
            }
            await workWindow.store.preferences.flush()
            try #require(DesktopPreferencesStore.load(from: directory).windows.first?.visits.current.canvas == target)
            if attend {
                let returned = window.measureFrame { workWindow.navigate(to: .init(place: .portfolio)) }
                try #require(workWindow.canvas == .portfolio && workWindow.store.isAttended(work))
                result.measurements["outliner_return_draw"] = returned
                let switched = window.measureFrame { workWindow.navigate(to: .init(place: target)) }
                try #require(workWindow.canvas == target && window.contentView?.firstView(PaneWindowVisibility.Probe.self) != nil)
                result.measurements["work_page_switch_draw"] = switched
            }
        }
    }

    private func outliner(_ work: WorkId, workWindow: WorkWindow, window: NSWindow) async throws {
        _ = window.measureFrame { workWindow.navigate(to: .init(place: .portfolio)) }
        let content = try #require(window.contentView)
        let scroll = try #require(content.tallestScrollView)
        let document = try #require(scroll.documentView)
        let previousY = scroll.contentView.bounds.minY
        let nextY = previousY + scroll.contentView.bounds.height
        let elapsed = window.measureFrame {
            scroll.contentView.scroll(to: CGPoint(x: 0, y: nextY))
            scroll.reflectScrolledClipView(scroll.contentView)
        }
        try #require(scroll.documentView === document && scroll.contentView.bounds.minY > previousY)
        result.measurements["outliner_scroll_draw"] = elapsed

        let filter = try #require(content.firstView(NSTextField.self) {
            $0.isEditable && !$0.isHiddenOrHasHiddenAncestor &&
                ($0.accessibilityIdentifier() == "work-tree-filter" || $0.placeholderString == WorkSearchIndex.placeholder)
        })
        try #require(window.makeFirstResponder(filter))
        let editor = try #require(filter.currentEditor() as? NSTextView)
        let height = document.frame.height
        let filtered = window.measureFrame {
            editor.insertText(work.rawValue, replacementRange: NSRange(location: 0, length: 0))
        }
        try #require(document.frame.height < height && filter.stringValue == work.rawValue)
        result.measurements["outliner_filter_draw"] = filtered
        _ = window.measureFrame {
            editor.selectAll(nil)
            editor.deleteBackward(nil)
            window.makeFirstResponder(nil)
        }

        let monitor = WorkKeyMonitor.Coordinator(workWindow: workWindow)
        let search = try terminalKeyEvent("k", 40, .command, windowNumber: window.windowNumber)
        try #require(monitor.handle(search, in: window))
        try await wait(for: "focused command palette") {
            workWindow.switcher.mode == .search && window.firstResponder is NSTextView && filter.currentEditor() == nil
        }
        let field = try #require(window.firstResponder as? NSTextView)
        let count = workWindow.switcher.results.count
        let query = window.measureFrame {
            field.insertText(work.rawValue, replacementRange: NSRange(location: 0, length: 0))
        }
        try #require(workWindow.switcher.results.count < count && workWindow.switcher.highlighted == .work(work))
        result.measurements["palette_query_draw"] = query
        let escape = try terminalKeyEvent("\u{1b}", 53, windowNumber: window.windowNumber)
        try #require(monitor.handle(escape, in: window))
        try #require(workWindow.switcher.mode == nil)
    }

    private func replies(_ trial: Trial, workWindow: WorkWindow, window: NSWindow) async throws {
        let selection = ViewAddress.Place.work(trial.work)
        let composer = workWindow.composer(for: selection)
        try #require(workWindow.store.projection.chatSessions(for: selection).isEmpty)
        let target = WorkSteerTarget(.session(sessionId: trial.session), title: "Desktop benchmark Session", machine: trial.machine)
        _ = window.measureFrame {
            workWindow.navigate(to: .init(place: selection), focus: .composer)
            composer.edit("Desktop benchmark steer", to: target)
        }
        try await measureReply("steer", window: window) {
            await composer.submit(to: workWindow, target: target)
        } sending: {
            composer.busy
        } accepted: {
            composer.steerID?.isEmpty == false
        }

        try await wait(for: "waiting checkpoint") {
            workWindow.store.projection.answeringCheckpoint(for: trial.checkpointWork)?.machine == trial.machine
        }
        let stop = try #require(workWindow.store.projection.answeringCheckpoint(for: trial.checkpointWork))
        _ = window.measureFrame { workWindow.focusCheckpoint(stop) }
        try #require(workWindow.checkpointTarget(for: stop.work)?.id == stop.id)
        try #require(window.contentView?.axElement(stop.checkpoint.question) != nil)
        try await measureReply("checkpoint", window: window) {
            await workWindow.store.answerCheckpoint("continue", at: stop, notices: workWindow.notices)
        } sending: {
            workWindow.store.checkpointReply(for: stop)?.state == .sending("continue")
        } accepted: {
            guard case .submitted(.accepted(let answer)) = workWindow.store.checkpointReply(for: stop)?.state else { return false }
            return answer.answeredValue == "continue"
        }
    }

    private func measureReply(_ name: String, window: NSWindow,
                              submit: @escaping @MainActor () async -> Void,
                              sending: () -> Bool, accepted: () -> Bool) async throws {
        // Run the synchronous prefix through the first suspension, so neither
        // scheduling a new task nor waiting for its receipt counts as UI echo.
        let start = ProcessInfo.processInfo.systemUptime
        let submission = Task.immediate {
            await submit()
            return (ProcessInfo.processInfo.systemUptime - start) * 1000
        }
        defer { submission.cancel() }
        let echoed = sending()
        let action = (ProcessInfo.processInfo.systemUptime - start) * 1000
        try #require(echoed)
        result.measurements["\(name)_echo_action"] = action
        _ = window.measureFrame {}
        result.measurements["\(name)_echo_draw"] = (ProcessInfo.processInfo.systemUptime - start) * 1000
        let receipt = await submission.value
        try #require(accepted())
        result.measurements["\(name)_ack"] = receipt
    }

    #if canImport(GhosttyKit)
    private var outputCommand: [String] {
        ["/bin/zsh", "-f", "-c", #"""
        zmodload zsh/zselect || exit 1
        for ((n=0; n<1500; ++n)); do
            printf 'desktop-output-%05d\n' "$n"
            zselect -t 4
        done
        """#]
    }

    private func measureStreamingSwitch(_ trial: Trial, in directory: URL, workWindow: WorkWindow,
                                        window: NSWindow) async throws {
        try #require(trial.terminalCount == 6)
        let manager = GhosttyManager.shared
        manager.initialize()
        let streams = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 720, height: 500),
                               styleMask: .titled, backing: .buffered, defer: false)
        streams.isReleasedWhenClosed = false
        let views = (0..<trial.terminalCount).map { index in
            let id = TerminalIdentity.shell("desktop-\(index)", workspaceId: .init(rawValue: "ws_fixture"), machineId: trial.machine)
            let frame = CGRect(x: index % 2 * 360, y: index / 2 * 160, width: 360, height: 160)
            return GhosttyMetalView(terminal: id, frame: frame)
        }
        defer {
            streams.contentView = nil
            streams.close()
            for view in views { view.destroySurface() }
        }
        _ = streams.measureFrame {
            streams.orderFront(nil)
            for view in views {
                streams.contentView?.addSubview(view)
                view.workingDirectory = directory.path
                view.command = buildGhosttyShellCommand(argv: outputCommand, env: [:])
                view.onSurfaceFailed = { _ in Issue.record("Owned PTY failed") }
                view.createSurface(manager: manager)
            }
        }
        try #require(views.allSatisfy { $0.surface != nil && $0.window === streams })
        try await wait(for: "all owned PTYs to render output") {
            GhosttyManager.shared.tick()
            return views.allSatisfy { $0.window === streams && terminalViewport($0).contains("desktop-output-") }
        }

        let attendance = workWindow.store.attendedWork
        workWindow.setScope(workWindow.store.projection.scopeParent(of: trial.work))
        workWindow.reveal(trial.work)
        workWindow.reveal(trial.checkpointWork)
        let ordered = workWindow.sidebarEntries.map(\.id)
        try #require(ordered.contains(trial.work) && ordered.contains(trial.checkpointWork))
        _ = window.measureFrame { workWindow.navigate(to: .init(place: .work(trial.checkpointWork))) }
        let before = views.map(terminalViewport)
        let elapsed = window.measureFrame {
            workWindow.selectSidebarWork(trial.work, ordered: ordered, extending: false, toggling: false)
        }
        try #require(workWindow.canvas == .work(trial.work) && window.contentView?.firstView(PaneWindowVisibility.Probe.self) != nil)
        try await wait(for: "all owned PTYs to advance during the navigation trial") {
            GhosttyManager.shared.tick()
            return zip(views, before).allSatisfy { view, prior in
                let current = terminalViewport(view)
                return current != prior && current.contains("desktop-output-")
            }
        }
        result.measurements["streaming_work_switch_draw"] = elapsed
        try #require(workWindow.store.attendedWork == attendance)
    }

    private func measureToggle(in directory: URL) async throws {
        // The fixture supplies an interactive Session and an owned shell running
        // cat. No viewer attaches to a Session from the source Machine.
        let fixture = try WorkFixtureTransport()
        let workWindow = WorkStore(transport: fixture, directory: directory, snapshot: await fixture.snapshot()).window(deck: deck(in: directory))
        let observation = Task { await workWindow.store.observe() }
        defer { observation.cancel() }
        try await wait(for: "live fixture Session") {
            workWindow.store.projection.retainedSessions.contains { $0.id == "session_work_fixture" && workWindow.store.isLive($0.machine) }
        }
        let address = try #require(workWindow.store.projection.retainedSessions.first { $0.id == "session_work_fixture" })
        let work = try #require(workWindow.store.projection.work(for: address))
        let deck = workWindow.deck
        let key = try #require(deck.presentation(for: address, reading: nil, in: workWindow.store.projection)?.key)
        let transcript = await deck.transcripts.open(key, query: deck.query)
        deck.setMode(.tui, for: address, model: transcript.model)
        workWindow.navigate(to: .init(place: .work(work)), focus: .terminal(address))
        let id = TerminalIdentity.session(address.id, machineId: address.machine)
        let window = makeWindow()
        defer {
            window.contentView = nil
            window.close()
            deck.surfaces.release(id)
        }
        _ = window.measureFrame {
            window.contentView = NSHostingView(rootView: WorkWindowView(window: workWindow)
                .transaction { $0.disablesAnimations = true })
            window.makeKeyAndOrderFront(nil)
        }
        try await wait(for: "mounted TUI output") {
            GhosttyManager.shared.tick()
            guard deck.surfaces.hasSurface(id) else { return false }
            let terminal = deck.surfaces.view(for: id)
            return terminal.window === window && terminalViewport(terminal).contains("Work fixture terminal")
        }
        let size = deck.surfaces.view(for: id).frame.size
        let content = try #require(window.contentView)
        func pressMode(_ label: String) async throws -> Double {
            let button = try await content.waitForAX(label)
            let press = NSSelectorFromString("accessibilityPerformPress")
            try #require(button.responds(to: press))
            return window.measureFrame { _ = button.perform(press) }
        }
        var redundant = 0
        for loaded in [false, true] {
            if loaded {
                let items = (0..<80).map { index in
                    ChatItem(key: .init(sourceGen: "desktop-benchmark", recordLocator: "\(index)", partOrdinal: 0),
                             content: .message(body: ChatText("Transcript row \(index)")))
                }
                let turn = ChatTurn(key: items.first?.key, conversation: .init(harness: "codex", agentSessionID: address.id),
                                    state: .ended, items: items)
                transcript.model.apply(.available(ChatTranscript(source: .read, turns: [turn])))
                _ = window.measureFrame {}
            }
            let prefix = loaded ? "loaded_" : ""
            let chat = try await pressMode("Chat")
            try #require(deck.mode(for: address) == .chat)
            try #require(!deck.surfaces.hasSurface(id))
            try #require(content.firstView(NSTextView.self, matching: SessionChatModel.isComposerResponder) != nil)
            if loaded {
                let latest = try #require(transcript.model.latestKey)
                try #require(transcript.model.lastVisibleKey == latest)
            }
            result.measurements["\(prefix)tui_to_chat_draw"] = chat

            let tui = try await pressMode("TUI")
            try #require(deck.mode(for: address) == .tui)
            try #require(deck.surfaces.hasSurface(id))
            let terminal = deck.surfaces.view(for: id)
            try #require(terminal.window === window && terminal.frame.size == size)
            result.measurements["\(prefix)chat_to_tui_draw"] = tui
            // Each return creates a fresh surface, which needs one initial size.
            try #require(terminal.surfaceResizeCount > 0)
            redundant += terminal.surfaceResizeCount - 1
        }
        result.measurements["toggle_pty_resizes"] = Double(redundant)
        await deck.surfaces.release(id)?.value
    }
    #endif

    private func cacheModified(at url: URL) -> Date? {
        try? FileManager.default.attributesOfItem(atPath: url.path)[.modificationDate] as? Date
    }

    private func wait(for endpoint: String, until ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(12)
        while !ready() {
            try #require(ContinuousClock.now < deadline, "Did not reach \(endpoint)")
            try await Task.sleep(for: .milliseconds(10))
        }
    }
}

private extension NSView {
    func firstView<T: NSView>(_ type: T.Type, matching: (T) -> Bool = { _ in true }) -> T? {
        if let view = self as? T, matching(view) { return view }
        for child in subviews {
            if let match = child.firstView(type, matching: matching) { return match }
        }
        return nil
    }
}
#endif
