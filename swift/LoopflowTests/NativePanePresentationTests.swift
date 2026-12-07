#if os(macOS)
import AppKit
import SwiftUI
import Testing
import WebKit
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct NativePanePresentationTests {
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
        let host = NSHostingView(rootView: HostedWebView(view: web).overlay { NoticeView(center: center) })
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

    private struct HostedWebView: NSViewRepresentable {
        let view: WKWebView
        func makeNSView(context: Context) -> WKWebView { view }
        func updateNSView(_ view: WKWebView, context: Context) {}
    }

    private final class VisibilityWindow: NSWindow {
        var covered = false
        var minimized = false
        override var occlusionState: NSWindow.OcclusionState { covered ? [] : .visible }
        override var isMiniaturized: Bool { minimized }
    }
}
#endif
