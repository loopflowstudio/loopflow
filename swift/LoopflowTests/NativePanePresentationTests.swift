#if os(macOS)
import AppKit
import SwiftUI
import Testing
import WebKit
@testable import Loopflow
@testable import LoopflowMac

@Suite(.serialized)
@MainActor
struct NativePanePresentationTests {
    @Test(arguments: [false, true])
    func narrowFilesDrawerKeepsTheSameEditor(reduceMotion: Bool) async throws {
        _ = NSApplication.shared
        let store = TaskFilesStore(issue: "task", cwd: "/fixture", query: RegistryQuery { _, _ in
            throw RegistryQueryError("Fixture checkout unavailable")
        })
        store.selectFile("notes.txt")
        store.mode = .edit
        let document = store.document("notes.txt")
        await document.reconcile(TaskFileSnapshot(recoveries: [], issueIdentifier: "task", taskId: "task",
            path: document.path, content: "Working notes", data: nil, state: .text,
            revision: "base", readOnlyReason: nil, sizeBytes: 13))
        let window = VisibilityWindow(contentRect: CGRect(x: 100, y: 120, width: 420, height: 440),
                                      styleMask: .titled, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let host = NSHostingView(rootView: TaskFilesView(store: store, checkoutBase: nil, docked: false, isFocused: false)
            .environment(\._accessibilityReduceMotion, reduceMotion))
        window.contentView = host
        window.orderFront(nil)
        func tree(in view: NSView) -> NSScrollView? {
            if let scroll = view as? NSScrollView, scroll !== document.scroll { return scroll }
            return view.subviews.lazy.compactMap { tree(in: $0) }.first
        }
        try await eventually("narrow Files editor mounted", timeout: .seconds(3)) {
            _ = window.measureFrame {}
            return document.scroll.window === window
        }
        #expect(tree(in: host) == nil)
        let width = document.scroll.frame.width
        store.browser.showsRail = true
        try await eventually("Files drawer mounted over the editor", timeout: .seconds(3)) {
            _ = window.measureFrame {}
            return tree(in: host) != nil
        }
        #expect(document.scroll.window === window && document.scroll.frame.width == width)
        store.browser.showsRail = false
        try await eventually("Files drawer removed", timeout: .seconds(3)) {
            _ = window.measureFrame {}
            return tree(in: host) == nil
        }
        #expect(document.scroll.window === window && document.scroll.frame.width == width)
    }

    @Test(arguments: [false, true])
    func sidePanelsKeepTheChatReaderMountedAndCommitWidthOnce(reduceMotion: Bool) async throws {
        _ = NSApplication.shared
        let navigation = WorkNavigation()
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
                                          title: "Task", location: nil, localMachineId: nil)
        let store = workspace.multiplexer
        store.showBrowser(.files, focus: false)
        let browser = try #require(store.browserPane)
        let browserView = NSView()
        let sidebar = NSView()
        let chat = SessionChatModel()
        let items = (0..<80).map { row in
            ChatItem(key: .init(sourceGen: "motion", recordLocator: String(row), partOrdinal: 0),
                     content: .message(body: ChatText("Transcript row \(row)")))
        }
        let turn = ChatTurn(key: items.first?.key, conversation: .init(harness: "codex", agentSessionID: "thread"),
                            state: .ended, items: items)
        chat.apply(.available(ChatTranscript(source: .read, turns: [turn])))
        chat.setFollowingLatest(false)
        let window = VisibilityWindow(contentRect: CGRect(x: 100, y: 120, width: 1060, height: 480),
                                      styleMask: .titled, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let host = NSHostingView(rootView: GeometryReader { geometry in
            HStack(spacing: 0) {
                SidebarColumn(navigation: navigation, availableWidth: geometry.size.width) {
                    HostedView(view: sidebar)
                }
                WorkspacePaneLayout(panes: workspace.panes, isFocused: true, show: { _ in }) { pane, _ in
                    if pane.kind == .browser {
                        HostedView(view: browserView)
                    } else {
                        SessionChatView(model: chat, actions: .init(steer: { _, _, _ in throw CancellationError() },
                            loadEarlier: {}, loadMore: { _ in }, retry: {}, openReference: { _ in }))
                    }
                } recovery: {}
            }
        }.environment(\._accessibilityReduceMotion, reduceMotion))
        window.contentView = host
        window.orderFront(nil)
        func timeline(in view: NSView) -> NSScrollView? {
            if let scroll = view as? NSScrollView, (scroll.documentView?.frame.height ?? 0) > 700 { return scroll }
            return view.subviews.lazy.compactMap { timeline(in: $0) }.first
        }
        try await eventually("Chat, Sidebar and Browser mounted", timeout: .seconds(3)) {
            host.layoutSubtreeIfNeeded()
            return timeline(in: host) != nil && browserView.window === window && sidebar.window === window
        }
        let scroll = try #require(timeline(in: host))
        scroll.contentView.scroll(to: CGPoint(x: 0, y: 360))
        let offset = scroll.contentView.bounds.minY
        try #require(offset > 0)

        func toggleAndCheckWidth(_ action: () -> Void, grows: Bool, panel: NSView) async throws {
            let oldWidth = scroll.frame.width
            action()
            var widths: Set<CGFloat> = []
            var exitOverlappedNewWidth = false
            let start = ContinuousClock.now
            // Follow the painted transition until the panel reaches its new presence.
            // The initial sample can still be from before SwiftUI sees the toggle.
            while true {
                _ = window.measureFrame {}
                let width = scroll.frame.width
                if width != oldWidth {
                    widths.insert(width)
                    if grows, panel.window === window { exitOverlappedNewWidth = true }
                }
                #expect(timeline(in: host) === scroll)
                #expect(abs(scroll.contentView.bounds.minY - offset) < 1)
                let reachedPresence = (panel.window === window) == !grows
                if reachedPresence, width != oldWidth, ContinuousClock.now - start >= .milliseconds(240) { break }
                try #require(ContinuousClock.now - start < .seconds(3), "Panel did not settle")
                try await Task.sleep(for: .milliseconds(8))
            }
            #expect(widths == [scroll.frame.width])
            #expect(grows ? scroll.frame.width > oldWidth : scroll.frame.width < oldWidth)
            #expect(!chat.isFollowingLatest)
            if grows { #expect(exitOverlappedNewWidth == !reduceMotion) }
        }

        try await toggleAndCheckWidth({ store.setCollapsed(paneId: browser.id, collapsed: true) },
                                      grows: true, panel: browserView)
        try await toggleAndCheckWidth({ navigation.toggleNavigator() }, grows: true, panel: sidebar)
        try await toggleAndCheckWidth({ navigation.toggleNavigator() }, grows: false, panel: sidebar)
        try await toggleAndCheckWidth({ store.setCollapsed(paneId: browser.id, collapsed: false) },
                                      grows: false, panel: browserView)
    }

    @Test func toastAttachesOverWebKitAndLeavesTheRestOfTheWindowClickable() async throws {
        _ = NSApplication.shared
        NSApp.accessibilitySetValue(true, forAttribute: NSAccessibility.Attribute(rawValue: "AXEnhancedUserInterface"))
        let center = NoticeCenter()
        var acted = false
        center.post(Notice("A local announcement", action: .init("Undo") { acted = true }))
        let window = NSWindow(contentRect: NSRect(x: 100, y: 120, width: 480, height: 240),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let web = WKWebView()
        let host = NSHostingView(rootView: HostedView(view: web).overlay { NoticeView(center: center) })
        window.contentView = host
        window.orderFront(nil)
        try await eventually("notice child ordered on its WebKit parent", timeout: .seconds(3)) {
            host.layoutSubtreeIfNeeded()
            return web.window === window && window.childWindows?.first?.isVisible == true
        }
        let pill = try #require(window.childWindows?.first)
        #expect(window.childWindows?.count == 1)
        #expect(pill.parent === window)
        #expect(!pill.canBecomeKey)
        #expect(!pill.canBecomeMain)
        #expect(!pill.ignoresMouseEvents)
        try #require((100..<window.frame.width / 2).contains(pill.frame.width), "Pill frame is \(pill.frame)")
        try #require((20..<80).contains(pill.frame.height), "Pill frame is \(pill.frame)")
        #expect(abs(pill.frame.midX - window.frame.midX) < 1)
        let webPoint = NSPoint(x: host.bounds.midX, y: host.bounds.midY)
        #expect(!pill.frame.contains(window.convertPoint(toScreen: webPoint)))
        let hit = host.hitTest(webPoint)
        #expect(hit === web || hit?.isDescendant(of: web) == true)

        window.setContentSize(NSSize(width: 600, height: 280))
        try await eventually("toast stays centered after resize", timeout: .seconds(3)) {
            abs(pill.frame.midX - window.frame.midX) < 1
        }
        let before = window.firstResponder
        let content = try #require(pill.contentView)
        content.layoutSubtreeIfNeeded()
        let button = try #require(accessibilityButton(in: content))
        let press = NSSelectorFromString("accessibilityPerformPress")
        try #require(button.responds(to: press))
        button.perform(press)
        try await eventually("toast action invoked and child detached", timeout: .seconds(3)) {
            acted && window.childWindows?.isEmpty != false
        }
        #expect(window.firstResponder === before)

        center.post(Notice("Dismantle the host"))
        try await eventually("second notice attached", timeout: .seconds(3)) { window.childWindows?.count == 1 }
        window.contentView = NSView()
        try await eventually("no orphan notice window", timeout: .seconds(3)) { window.childWindows?.isEmpty != false }
    }

    @Test func windowProbeReportsCoverAndRevealOnlyForItsOwnWindow() async throws {
        _ = NSApplication.shared
        var visible = false
        let window = VisibilityWindow(contentRect: NSRect(x: 100, y: 120, width: 160, height: 120),
                                      styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        window.contentView = NSHostingView(rootView: PaneWindowVisibility(
            visible: Binding(get: { visible }, set: { visible = $0 })
        ))
        window.contentView?.layoutSubtreeIfNeeded()
        try await eventually("initial window visibility", timeout: .seconds(3)) { visible }

        window.covered = true
        NotificationCenter.default.post(name: NSWindow.didChangeOcclusionStateNotification, object: NSWindow())
        #expect(visible)
        NotificationCenter.default.post(name: NSWindow.didChangeOcclusionStateNotification, object: window)
        try await eventually("covered window", timeout: .seconds(3)) { !visible }

        window.covered = false
        window.minimized = true
        NotificationCenter.default.post(name: NSWindow.didMiniaturizeNotification, object: window)
        #expect(!visible)
        window.minimized = false
        NotificationCenter.default.post(name: NSWindow.didDeminiaturizeNotification, object: window)
        try await eventually("revealed window", timeout: .seconds(3)) { visible }
    }

    private func accessibilityButton(in root: NSObject) -> NSObject? {
        if root.responds(to: NSSelectorFromString("accessibilityLabel")),
           root.value(forKey: "accessibilityLabel") as? String == "Undo" { return root }
        guard root.responds(to: NSSelectorFromString("accessibilityChildren")),
              let children = root.value(forKey: "accessibilityChildren") as? [NSObject] else { return nil }
        return children.lazy.compactMap { accessibilityButton(in: $0) }.first
    }

    private struct HostedView: NSViewRepresentable {
        let view: NSView
        func makeNSView(context: Context) -> NSView { view }
        func updateNSView(_ view: NSView, context: Context) {}
    }

    private final class VisibilityWindow: NSWindow {
        var covered = false
        var minimized = false
        override var occlusionState: NSWindow.OcclusionState { covered ? [] : .visible }
        override var isMiniaturized: Bool { minimized }
    }
}
#endif
