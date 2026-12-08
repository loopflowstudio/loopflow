#if os(macOS)
import AppKit
import os
import SwiftUI
import Testing
@testable import Loopflow
@testable import LoopflowMac

/// Invoked by atlas_latency.py with a private cache, socket and owned Work.
@Suite(.requiresDisplay, .serialized)
@MainActor
struct AtlasLatencyMeasurement {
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

    @Test(.enabled(if: ProcessInfo.processInfo.environment["LF_ATLAS_MEASUREMENT"] != nil))
    func mountedAtlas() async throws {
        let path = try #require(ProcessInfo.processInfo.environment["LF_ATLAS_MEASUREMENT"])
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        let trial = try JSONDecoder().decode(Trial.self, from: Data(contentsOf: directory.appending(path: "trial.json")))
        ProcessInfo.processInfo.processName = trial.processName
        var result = Result()
        do {
            _ = NSApplication.shared
            result.display = !NSScreen.screens.isEmpty
            if result.display {
                try await measure(trial, in: directory, result: &result)
            }
        } catch {
            try save(result, in: directory)
            throw error
        }
        try save(result, in: directory)
    }

    private func measure(_ trial: Trial, in directory: URL, result: inout Result) async throws {
        let connections = OSAllocatedUnfairLock(initialState: 0)
        let location = ServerLocation(startsServer: false) { _ in
            connections.withLock { $0 += 1 }
            let status = ["socket": JSONValue.string(trial.socket), "ready": .bool(true)]
            return String(decoding: try JSONEncoder().encode(status), as: UTF8.self)
        }
        let transport = LiveAtlasTransport(location: location) { _, _ in
            Issue.record("Unexpected Atlas subprocess")
            throw CancellationError()
        }
        let cacheURL = AtlasSnapshotCache.url(in: directory)
        let seeded = try #require(cacheModified(at: cacheURL))
        let started = ProcessInfo.processInfo.systemUptime
        let snapshot = AtlasSnapshotCache.load(from: directory)
        let decoded = ProcessInfo.processInfo.systemUptime
        let store = AtlasStore(transport: transport, directory: directory, snapshot: snapshot)
        let projected = ProcessInfo.processInfo.systemUptime
        let deck = AtlasTerminalDeckStore()
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 1150, height: 740),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let windowCreated = ProcessInfo.processInfo.systemUptime
        defer { window.contentView = nil; window.close() }
        var hosted = windowCreated
        var attached = windowCreated
        var ordered = windowCreated
        _ = window.measureFrame {
            let host = NSHostingView(rootView: AtlasView(store: store, deck: deck)
                .transaction { $0.disablesAnimations = true })
            hosted = ProcessInfo.processInfo.systemUptime
            window.contentView = host
            attached = ProcessInfo.processInfo.systemUptime
            window.orderFront(nil)
            ordered = ProcessInfo.processInfo.systemUptime
        }
        let drawn = ProcessInfo.processInfo.systemUptime
        let cached = store.projection.entries(.all).count
        try #require(cached == trial.cachedWorks && cached > 0)
        try #require(window.contentView?.tallestScrollView?.documentView != nil)
        try #require(connections.withLock { $0 } == 0)
        result.measurements["cached_snapshot_decode"] = (decoded - started) * 1000
        result.measurements["cached_store_projection"] = (projected - decoded) * 1000
        result.measurements["cached_window_setup"] = (windowCreated - projected) * 1000
        result.measurements["cached_first_layout"] = (drawn - windowCreated) * 1000
        result.measurements["cached_host_init"] = (hosted - windowCreated) * 1000
        result.measurements["cached_host_attach"] = (attached - hosted) * 1000
        result.measurements["cached_window_order"] = (ordered - attached) * 1000
        result.measurements["cached_layout_drain"] = (drawn - ordered) * 1000
        result.measurements["cached_tree_draw"] = (drawn - started) * 1000
        let observation = Task { await store.observe() }
        defer { observation.cancel() }
        if let captured = await InteractionFrame.capture(window: window) {
            result.measurements["first_compositor_capture"] = (captured - started) * 1000
        }

        try await wait(for: "live Work and Machine readings") {
            store.projection.work(trial.work) != nil && store.canSetOpen(trial.work)
        }

        // Time the same action that the Open button and Close command run.
        // The fixture Work has no real Session, checkout or checkpoint.
        for open in [true, false] {
            let metric = open ? "open_echo" : "close_echo"
            let target: AtlasCanvas = if open { .page(.work(trial.work)) }
                else if let parent = store.openAncestor(of: trial.work) { .page(.work(parent.id)) }
                else { .allWork }
            var write: Task<Bool, Never>?
            var echoed = false
            var action = 0.0
            let elapsed = window.measureFrame {
                let started = DispatchTime.now().uptimeNanoseconds
                write = open ? store.open(trial.work) : store.close(trial.work)
                echoed = store.isOpen(trial.work) == open && store.canvas == target
                action = Double(DispatchTime.now().uptimeNanoseconds - started) / 1_000_000
            }
            try #require(echoed)
            let receipt = try #require(write)
            try #require(await receipt.value)
            try await wait(for: "committed Open/Close in the Machine reading") {
                (store.projection.openOwners[trial.work] != nil) == open
            }
            let saved = DesktopPreferencesStore(directory: directory).load().visits.current
            try #require(saved.canvas == target)
            if open {
                try await wait(for: "persisted Atlas cache") {
                    cacheModified(at: cacheURL).map { $0 > seeded } == true
                }
                let returned = window.measureFrame { store.show(.allWork) }
                try #require(store.canvas == .allWork && store.isOpen(trial.work))
                let navigation = window.measureFrame { store.show(target) }
                try #require(store.canvas == target)
                result.measurements["outliner_return_draw"] = returned
                result.measurements["work_page_switch_draw"] = navigation
            }
            result.measurements["\(metric)_action"] = action
            result.measurements["\(metric)_layout_drain"] = elapsed - action
            result.measurements["\(metric)_draw"] = elapsed
        }

        _ = window.measureFrame { store.show(.allWork) }
        let scroll = try #require(window.contentView?.tallestScrollView)
        let document = try #require(scroll.documentView)
        let previousY = scroll.contentView.bounds.minY
        let nextY = previousY + scroll.contentView.bounds.height
        let beforeScroll = store.runReadCounts
        let scrollStarted = ProcessInfo.processInfo.systemUptime
        let scrollFrame = window.measureFramePhases {
            scroll.contentView.scroll(to: CGPoint(x: 0, y: nextY))
            scroll.reflectScrolledClipView(scroll.contentView)
        }
        let afterScroll = store.runReadCounts
        try #require(scroll.documentView === document && scroll.contentView.bounds.minY > previousY)
        result.measurements["outliner_scroll_draw"] = scrollFrame.total
        result.measurements["outliner_scroll_action"] = scrollFrame.action
        result.measurements["outliner_scroll_layout_display"] = scrollFrame.layoutAndDisplay
        result.measurements["outliner_scroll_content_layout"] = scrollFrame.contentLayout
        result.measurements["outliner_scroll_window_layout"] = scrollFrame.windowLayout
        result.measurements["outliner_scroll_window_display"] = scrollFrame.windowDisplay
        result.measurements["outliner_scroll_run_loop"] = scrollFrame.runLoop
        result.measurements["outliner_scroll_run_requests"] = Double(afterScroll.requests - beforeScroll.requests)
        result.measurements["outliner_scroll_run_cache_hits"] = Double(afterScroll.cacheHits - beforeScroll.cacheHits)
        result.measurements["outliner_scroll_run_in_flight_joins"] = Double(afterScroll.inFlightJoins - beforeScroll.inFlightJoins)
        if let captured = await InteractionFrame.capture(window: window) {
            result.measurements["outliner_compositor_capture"] = (captured - scrollStarted) * 1000
        }

        let search = try #require(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: "k",
            charactersIgnoringModifiers: "k", isARepeat: false, keyCode: 40))
        window.makeKey()
        // Route the event through the same coordinator as the app's local
        // monitor without depending on the sandboxed helper being active.
        try #require(AtlasKeyMonitor(store: store).makeCoordinator().handle(search, in: window))
        try await wait(for: "focused Atlas filter") { window.firstResponder is NSTextView }
        let editor = try #require(window.firstResponder as? NSTextView)
        let height = document.frame.height
        let filterDraw = window.measureFrame {
            editor.insertText(trial.work.rawValue, replacementRange: NSRange(location: 0, length: 0))
        }
        try #require(document.frame.height < height)
        result.measurements["outliner_filter_draw"] = filterDraw

        let selection = AtlasSelection.work(trial.work)
        let machine = trial.machine
        try #require(store.isLive(machine))
        _ = window.measureFrame { store.show(.page(selection)) }
        let steer = store.composer(for: selection)
        steer.edit("Atlas benchmark steer", to: .steer(.session(sessionId: trial.session),
            title: "Atlas benchmark Session", machine: machine))
        try await measureReply("steer", composer: steer, store: store, window: window, result: &result)
        try #require(steer.savedSteer?.steerID.isEmpty == false)

        try await wait(for: "owned waiting checkpoint") {
            store.projection.checkpoint(for: trial.checkpointWork)?.machine == machine
        }
        let stop = try #require(store.projection.checkpoint(for: trial.checkpointWork)?.value)
        let checkpointSelection = AtlasSelection.work(trial.checkpointWork)
        _ = window.measureFrame { store.show(.page(checkpointSelection)) }
        let checkpoint = store.composer(for: checkpointSelection)
        checkpoint.edit("continue", to: .checkpoint(work: trial.checkpointWork, machine: machine, stop: stop))
        try await measureReply("checkpoint", composer: checkpoint, store: store, window: window, result: &result)
        guard case .checkpoint(.accepted(let answer)) = checkpoint.receipt else {
            Issue.record("Expected an accepted checkpoint receipt. \(store.notices.current?.text ?? "")")
            throw CancellationError()
        }
        try #require(answer.answeredValue == "continue")

        #if canImport(GhosttyKit)
        try await measureStreamingSwitch(trial, in: directory, store: store, window: window, result: &result)
        try await measureToggle(trial, in: directory, machine: machine, result: &result)
        #endif
    }

    private func measureReply(_ name: String, composer: AtlasComposer, store: AtlasStore, window: NSWindow,
                              result: inout Result) async throws {
        let started = ProcessInfo.processInfo.systemUptime
        let submission = Task {
            await composer.submit(to: store)
            return (ProcessInfo.processInfo.systemUptime - started) * 1000
        }
        defer { submission.cancel() }
        await Task.yield()
        try #require(composer.busy)
        let sending = if case .sending = composer.receipt { true } else { false }
        try #require(sending)
        _ = window.measureFrame {}
        result.measurements["\(name)_echo_draw"] = (ProcessInfo.processInfo.systemUptime - started) * 1000
        let receipt = await submission.value
        if case .saved = composer.receipt {
            result.measurements["\(name)_ack"] = receipt
        } else if case .checkpoint(.accepted) = composer.receipt {
            result.measurements["\(name)_ack"] = receipt
        }
    }

    #if canImport(GhosttyKit)
    private var outputCommand: [String] {
        ["/bin/zsh", "-f", "-c", #"""
        zmodload zsh/zselect || exit 1
        for ((n=0; n<1500; ++n)); do
            printf 'atlas-output-%05d\n' "$n"
            zselect -t 4
        done
        """#]
    }

    private func measureStreamingSwitch(_ trial: Trial, in directory: URL, store: AtlasStore,
                                        window: NSWindow, result: inout Result) async throws {
        let manager = GhosttyManager.shared
        manager.initialize()
        let streams = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 720, height: 500),
                               styleMask: .titled, backing: .buffered, defer: false)
        streams.isReleasedWhenClosed = false
        let views = (0..<trial.terminalCount).map { index in
            GhosttyMetalView(terminal: .shell("atlas-\(index)", machineId: trial.machine),
                frame: CGRect(x: index % 2 * 360, y: index / 2 * 160, width: 360, height: 160))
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
                view.onSurfaceFailed = { Issue.record("Owned PTY: \($0)") }
                view.createSurface(manager: manager)
            }
        }
        try #require(views.allSatisfy { $0.surface != nil && $0.window === streams })
        try await wait(for: "all owned PTYs to render output") {
            GhosttyManager.shared.tick()
            return views.allSatisfy { $0.window === streams && terminalViewport($0).contains("atlas-output-") }
        }

        _ = window.measureFrame { store.show(.allWork) }
        let before = views.map(terminalViewport)
        let target = AtlasCanvas.page(.work(trial.work))
        let elapsed = window.measureFrame { store.show(target) }
        try #require(store.canvas == target)
        try await wait(for: "all owned PTYs to advance during the navigation trial") {
            GhosttyManager.shared.tick()
            return zip(views, before).allSatisfy { view, prior in
                let current = terminalViewport(view)
                return current != prior && current.contains("atlas-output-")
            }
        }
        result.measurements["streaming_work_switch_draw"] = elapsed
    }

    private func measureToggle(_ trial: Trial, in directory: URL, machine: String, result: inout Result) async throws {
        let location = WorkspaceIdentity(machineId: machine, worktree: directory.path)
        let workspaces = SessionsWorkspaceRegistry(localMachineId: machine, opensUnvisitedWork: false)
        let key = WorkWorkspaceKey(repository: "atlas-benchmark", kind: .task, id: trial.work.rawValue)
        let workspace = workspaces.workspace(for: key, title: "Atlas benchmark", location: location)
        let query = RegistryQuery(subscribeRead: { _ in
            let (lines, continuation) = AsyncThrowingStream<Data, any Error>.makeStream()
            return LineSubscription(lines: lines, checkpoint: { _ in }, cancel: { continuation.finish() }, unreadable: { nil })
        }) { _, _ in
            Issue.record("Unexpected CLI invocation during the mode toggle")
            throw CancellationError()
        }
        let model = WorkModel(query: query)
        model.bindWorkspaces(workspaces, repository: key.repository)
        let sessions = workspaces.sessionStore(repository: key.repository, repoPath: directory.path, query: query)
        var wire = try loadFixture("session.json")
        wire["id"] = trial.session
        wire["workspace"] = ["machine_id": machine, "worktree": location.worktree,
                             "task_id": trial.work.rawValue, "unavailable": NSNull()]
        wire["open_argv"] = outputCommand
        let record = try JSONDecoder().decode(SessionRecord.self, from: JSONSerialization.data(withJSONObject: wire))
        let layout = workspace.multiplexer
        layout.load(sessionId: record.id, location: location)
        let pane = try #require(layout.sessionPane)
        let id = try #require(pane.terminal)
        let terminal = workspace.surfaces.view(for: id)
        let transcriptKey = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let transcripts = SessionTranscriptRegistry.shared
        let manager = GhosttyManager.shared
        // Ghostty owns this local child directly. There is no external relay or provider.
        terminal.surface = manager.createSurface(workingDirectory: directory.path,
            command: buildGhosttyShellCommand(argv: outputCommand, env: [:]), view: terminal)
        let surface = try #require(terminal.surface)
        sessions.reconcile([record])
        let transcript = await transcripts.open(transcriptKey, in: sessions)
        transcripts.setMode(.tui, for: transcriptKey)

        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 920, height: 640),
                              styleMask: .titled, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer {
            window.contentView = nil
            window.close()
            terminal.destroySurface()
        }
        let monitor = DesktopActionMonitor(context: {
            DesktopActionContext(model: model, workspaces: workspaces, workspace: workspace, pane: pane)
        }, failed: { Issue.record($0) }).makeCoordinator()
        _ = window.measureFrame {
            window.contentView = NSHostingView(rootView: SessionPaneView(pane: pane, isFocused: true,
                sessions: sessions, workspace: workspace, context: model.paneContext(in: workspace, sessions: sessions),
                onFocus: { _, _ in }).transaction { $0.disablesAnimations = true })
            window.makeKeyAndOrderFront(nil)
        }
        try await wait(for: "mounted TUI output") {
            GhosttyManager.shared.tick()
            return terminal.window === window && terminalViewport(terminal).contains("atlas-output-")
        }
        let size = terminal.frame.size
        let resizes = terminal.surfaceResizeCount
        let keyEvent = try terminalKeyEvent("G", 5, [.command, .shift], windowNumber: window.windowNumber)
        func hasComposer(_ view: NSView) -> Bool {
            SessionChatModel.isComposerResponder(view) || view.subviews.contains(where: hasComposer)
        }
        func roundTrip(loaded: Bool) throws {
            let prefix = loaded ? "loaded_" : ""
            for (mode, metric) in [(SessionChatStateStore.Mode.chat, "tui_to_chat"), (.tui, "chat_to_tui")] {
                var handled = false
                let timing = window.measureFramePhases { handled = monitor.handle(keyEvent, in: window) }
                try #require(handled)
                try #require(sessions.sessionMode(transcriptKey, in: pane) == mode)
                try #require((terminal.window === window) == (mode == .tui))
                if mode == .chat {
                    let content = try #require(window.contentView)
                    try #require(hasComposer(content))
                    result.measurements["\(prefix)\(metric)_content_layout"] = timing.contentLayout
                    if loaded {
                        let scroll = try #require(content.tallestScrollView)
                        let document = try #require(scroll.documentView)
                        try #require(document.frame.height > scroll.contentView.bounds.height)
                        let latest = try #require(transcript.model.latestKey)
                        try #require(transcript.model.lastVisibleKey == latest)
                    }
                }
                try #require(terminal.surface == surface)
                try #require(terminal.frame.size == size)
                result.measurements["\(prefix)\(metric)_action"] = timing.action
                result.measurements["\(prefix)\(metric)_layout_display"] = timing.layoutAndDisplay
                result.measurements["\(prefix)\(metric)_run_loop"] = timing.runLoop
                result.measurements["\(prefix)\(metric)_draw"] = timing.total
            }
        }
        try roundTrip(loaded: false)

        // Seed a loaded Chat while TUI is still visible. The original toggle
        // above remains comparable with earlier waiting-transcript trials.
        let items = (0..<80).map { index in
            ChatItem(key: .init(sourceGen: "atlas-benchmark", recordLocator: "\(index)", partOrdinal: 0),
                     content: .message(body: ChatText("Transcript row \(index)")))
        }
        let turn = ChatTurn(key: items.first?.key, conversation: .init(harness: "codex", agentSessionID: record.id),
                            state: .ended, items: items)
        transcript.model.apply(.available(ChatTranscript(source: .read, turns: [turn])))
        _ = window.measureFrame {}
        try roundTrip(loaded: true)
        try #require(terminal.surfaceResizeCount == resizes, "toggling at unchanged geometry must not resize the PTY")
        result.measurements["toggle_pty_resizes"] = Double(terminal.surfaceResizeCount - resizes)
    }
    #endif

    private func cacheModified(at url: URL) -> Date? {
        try? FileManager.default.attributesOfItem(atPath: url.path)[.modificationDate] as? Date
    }

    private func wait(for endpoint: String, until ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(12)
        while !ready() && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(ready(), "Did not reach \(endpoint)")
    }

    private func save(_ result: Result, in directory: URL) throws {
        try JSONEncoder().encode(result).write(to: directory.appending(path: "result.json"))
    }
}
#endif
