#if os(macOS)
import AppKit
import Loopflow
import os
import SwiftUI
import Testing
@testable import LoopflowMac

/// Invoked by atlas_latency.py with a private cache, socket and owned Work.
@Suite(.requiresDisplay, .serialized)
@MainActor
struct AtlasLatencyMeasurement {
    private struct Trial: Decodable {
        let socket: String
        let work: WorkId
        let cachedWorks: Int
        let processName: String
    }

    private struct Result: Encodable {
        var display = false
        var milliseconds: [String: Double] = [:]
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
        let snapshot = AtlasSnapshotCache(directory: directory)
        let seeded = try #require(cacheModified(at: snapshot.url))
        let started = ProcessInfo.processInfo.systemUptime
        let store = AtlasStore(transport: transport, directory: directory)
        let deck = AtlasTerminalDeckStore()
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 1150, height: 740),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.contentView = nil; window.close() }
        let cached = store.projection.entries(.all).count
        try #require(cached == trial.cachedWorks && cached > 0)
        _ = window.measureFrame {
            window.contentView = NSHostingView(rootView: AtlasView(store: store, deck: deck)
                .transaction { $0.disablesAnimations = true })
            window.orderFront(nil)
        }
        let firstDraw = (ProcessInfo.processInfo.systemUptime - started) * 1000
        try #require(window.contentView?.tallestScrollView?.documentView != nil)
        try #require(connections.withLock { $0 } == 0)
        result.milliseconds["cached_tree_draw"] = firstDraw

        try await wait(for: "live Work and Machine readings") {
            store.projection.work(trial.work) != nil && store.canSetOpen(trial.work)
        }

        // Time the same action that the Open button and Close command run.
        // The fixture Work has no real Session, checkout or checkpoint.
        for open in [true, false] {
            var write: Task<Void, Never>?
            var echoed = false
            let elapsed = window.measureFrame {
                write = open ? store.open(trial.work) : store.close(trial.work)
                echoed = store.isOpen(trial.work) == open
            }
            try #require(echoed)
            await (try #require(write)).value
            try await wait(for: "committed Open/Close in the Machine reading") {
                (store.projection.openOwners[trial.work] != nil) == open
            }
            if open {
                try #require(DesktopPreferencesStore(directory: directory).load().selection == .work(trial.work))
                try await wait(for: "persisted Atlas cache") {
                    cacheModified(at: snapshot.url).map { $0 > seeded } == true
                }
                _ = window.measureFrame { store.show(.allWork) }
                let target = AtlasCanvas.page(.work(trial.work))
                let navigation = window.measureFrame { store.show(target) }
                try #require(store.canvas == target)
                result.milliseconds["work_page_switch_draw"] = navigation
            }
            result.milliseconds[open ? "open_echo_draw" : "close_echo_draw"] = elapsed
        }

        _ = window.measureFrame { store.show(.allWork) }
        let scroll = try #require(window.contentView?.tallestScrollView)
        let document = try #require(scroll.documentView)
        let previousY = scroll.contentView.bounds.minY
        let nextY = previousY + scroll.contentView.bounds.height
        let scrollDraw = window.measureFrame {
            scroll.contentView.scroll(to: CGPoint(x: 0, y: nextY))
            scroll.reflectScrolledClipView(scroll.contentView)
        }
        try #require(scroll.documentView === document && scroll.contentView.bounds.minY > previousY)
        result.milliseconds["outliner_scroll_draw"] = scrollDraw

        let search = try #require(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: "k",
            charactersIgnoringModifiers: "k", isARepeat: false, keyCode: 40))
        window.makeKey()
        try #require(window.performKeyEquivalent(with: search))
        try await wait(for: "focused Atlas filter") { window.firstResponder is NSTextView }
        let editor = try #require(window.firstResponder as? NSTextView)
        let height = document.frame.height
        let filterDraw = window.measureFrame {
            editor.insertText(trial.work.rawValue, replacementRange: NSRange(location: 0, length: 0))
        }
        try #require(document.frame.height < height)
        result.milliseconds["outliner_filter_draw"] = filterDraw
    }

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
