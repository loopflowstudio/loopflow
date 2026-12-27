#if os(macOS)
import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI
import Testing
@testable import LoopflowMac
#if canImport(GhosttyKit)
import GhosttyKit
#endif

@MainActor
@Suite(.requiresDisplay, .serialized)
struct WorkWindowBehaviorTests {
    private func window() -> NSWindow {
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 400, height: 300),
                              styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.animationBehavior = .none
        return window
    }

    private func mount(_ window: NSWindow, open: @escaping (WorkWindowID) -> Void) throws -> DesktopAppDelegate {
        let delegate = DesktopAppDelegate()
        let store = WorkStore(transport: try WorkFixtureTransport(workCount: 4),
                              directory: URL.temporaryDirectory.appending(path: UUID().uuidString))
        delegate.workStore = store
        let model = store.sceneAppeared(store.defaultWindowID, open: open)
        window.contentView = NSHostingView(rootView: WorkKeyMonitor(workWindow: model))
        window.contentView?.layoutSubtreeIfNeeded()
        return delegate
    }

    @Test func crossScopeNavigationBringsTheContainingWindowForward() async throws {
        _ = NSApplication.shared
        let sample = try PortfolioFixture(largeCatalog: false)
        try await withPalette(sample.snapshot) { all, _ in
            let scoped = all.store.window(for: WorkWindowID())
            scoped.setScope(sample.list.works[2].id)
            let first = window(), second = window()
            defer { first.close(); second.close() }
            first.contentView = NSHostingView(rootView: WorkKeyMonitor(workWindow: all))
            second.contentView = NSHostingView(rootView: WorkKeyMonitor(workWindow: scoped))
            first.contentView?.layoutSubtreeIfNeeded()
            second.contentView?.layoutSubtreeIfNeeded()
            try #require(all.nsWindow === first && scoped.nsWindow === second)
            first.makeKeyAndOrderFront(nil)
            second.makeKeyAndOrderFront(nil)
            try #require(second.orderedIndex < first.orderedIndex)
            let outside = ViewAddress.Place.work(sample.list.works[1].id)
            scoped.navigate(to: .init(place: outside))
            #expect(first.orderedIndex < second.orderedIndex)
            #expect(all.canvas == outside && scoped.canvas == .portfolio)
        }
    }

    @Test(arguments: [false, true])
    func dockReopenRestoresMinimizedWork(secondaryVisible: Bool) async throws {
        let app = NSApplication.shared
        let work = window(), settings = window()
        defer { settings.close(); work.close() }
        var opens = 0
        let delegate = try mount(work) { _ in opens += 1 }
        work.makeKeyAndOrderFront(nil)
        if secondaryVisible { settings.makeKeyAndOrderFront(nil) }
        work.miniaturize(nil)
        try await eventually { work.isMiniaturized }
        #expect(!delegate.applicationShouldHandleReopen(app, hasVisibleWindows: secondaryVisible))
        try await eventually { work.isVisible && !work.isMiniaturized }
        #expect(opens == 0)
    }

    @Test func dockReopenPreservesWindowOrderUnlessWorkIsClosed() async throws {
        let app = NSApplication.shared
        let work = window(), settings = window()
        defer { settings.close(); work.close() }
        var opens = 0
        let delegate = try mount(work) { _ in
            opens += 1
            work.makeKeyAndOrderFront(nil)
        }
        work.makeKeyAndOrderFront(nil)
        settings.makeKeyAndOrderFront(nil)
        #expect(delegate.applicationShouldHandleReopen(app, hasVisibleWindows: true))
        #expect(opens == 0)

        work.close()
        try #require(!work.isVisible)
        #expect(!delegate.applicationShouldHandleReopen(app, hasVisibleWindows: true))
        #expect(work.isVisible)
        #expect(opens == 1)

        app.hide(nil)
        defer { app.unhide(nil) }
        try await eventually { app.isHidden && !work.isVisible }
        #expect(delegate.applicationShouldHandleReopen(app, hasVisibleWindows: false))
        #expect(opens == 1)
    }

    #if canImport(GhosttyKit)
    @Test func windowAndDividerDragsKeepTerminalPixelsAligned() throws {
        _ = NSApplication.shared
        let pool = GhosttySurfacePool()
        let session = TerminalIdentity.session("resize", machineId: "fixture")
        let shell = TerminalIdentity.shell("resize", workspaceId: .init(rawValue: "ws_resize"), machineId: "fixture")
        let terminals: [CanvasLayout.Slot: TerminalIdentity] = [.conversation: session, .shell: shell]
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 841, height: 701),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        defer {
            window.contentView = nil
            for id in terminals.values { pool.release(id) }
        }
        func canvas(_ layout: CanvasLayout) -> some View {
            WorkCanvasHost(mountedPanes: [.conversation, .shell], frames: layout.frames,
                           dividers: layout.dividers, resize: { _, _ in }) { slot, _ in
                if let terminal = terminals[slot] {
                    GhosttyTerminalView(attachment: echoingAttachment,
                                        terminal: terminal, surfacePool: pool)
                }
            }
        }
        func layout(ratio: Double) -> CanvasLayout {
            CanvasLayout(size: window.contentLayoutRect.size, density: .compact, focused: .conversation,
                         zoomed: false, sessionCount: 1, primarySplitRatio: ratio,
                         sessionSplitRatio: 0.5, shellHeightRatio: 0.35)
        }
        let host = NSHostingView(rootView: canvas(layout(ratio: 0.62)))
        window.contentView = host
        func check(_ layout: CanvasLayout) throws {
            host.rootView = canvas(layout)
            host.layoutSubtreeIfNeeded()
            for (slot, id) in terminals {
                let view = pool.view(for: id)
                let frame = view.convert(view.bounds, to: nil)
                let pixels = window.convertToBacking(frame)
                let surface = try #require(view.surface)
                let size = ghostty_surface_size(surface)
                try #require(frame.size == layout.frames[slot]?.size)
                try #require(pixels == pixels.integral)
                try #require(CGFloat(size.width_px) == pixels.width && CGFloat(size.height_px) == pixels.height)
                try #require(view.layer?.contentsGravity == .topLeft)
                try #require(view.layer?.backgroundColor == GhosttyManager.shared.theme.terminal.background.nsColor.cgColor)
            }
        }
        for width in stride(from: 841, through: 1490, by: 11) {
            let size = CGSize(width: width, height: 701)
            window.setContentSize(size)
            try #require(window.contentLayoutRect.size == size)
            try check(layout(ratio: 0.62))
        }
        for step in 0..<60 {
            try check(layout(ratio: 0.35 + Double(step) / 137))
        }

        let view = pool.view(for: shell)
        let count = view.surfaceResizeCount
        let size = view.frame.size
        view.setFrameSize(CGSize(width: size.width - 0.1, height: size.height))
        #expect(view.surfaceResizeCount == count)
    }
    #endif
}
#endif
