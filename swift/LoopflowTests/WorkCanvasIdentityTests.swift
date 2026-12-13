#if os(macOS)
import AppKit
import SwiftUI
import Testing
@testable import LoopflowDesign
@testable import LoopflowMac

@MainActor
struct WorkCanvasIdentityTests {
    private func layout(width: CGFloat, focused: CanvasLayout.Slot = .conversation, zoomed: Bool = false,
                        sessions: Int = 1, ratio: Double? = nil, dock: Bool = false) -> CanvasLayout {
        CanvasLayout(size: CGSize(width: width, height: 700), density: .compact,
                     focused: focused, zoomed: zoomed, sessionCount: sessions,
                     primarySplitRatio: ratio, sessionSplitRatio: 0.5, shellHeightRatio: dock ? 0.35 : nil)
    }

    @Test func breakpointMeasureAndMinimums() throws {
        let narrow = layout(width: 839, focused: .companion, sessions: 2)
        #expect(narrow.frames == [.companion: CGRect(x: 0, y: 0, width: 839, height: 700)])
        #expect(narrow.dividers.isEmpty && !narrow.canOpenBeside)
        for width: CGFloat in [840, 841, 1200, 1800] {
            let wide = layout(width: width)
            #expect(wide.frames.count == 2 && wide.canOpenBeside)
            let seam = try #require(wide.dividers[.primary])
            let target = min(0.62, 752 / Double(width))
            #expect(seam.ratio == target)
            #expect(seam.sizing.snapTarget(for: target + 5 / width) == target)
            #expect(seam.sizing.snapTarget(for: 0.5) == 0.5)
        }
        let squeezed = layout(width: 840, sessions: 2, ratio: 0.4)
        #expect(!squeezed.canOpenBeside && squeezed.frames[.beside] == nil)
        let docked = layout(width: 1200, sessions: 2, dock: true)
        let dock = try #require(docked.frames[.shell])
        #expect(dock.width == 1200 && dock.maxY == 700)
        #expect(docked.frames[.beside]?.maxY == dock.minY - Spacing.gutter)
        #expect(layout(width: 839, focused: .shell, dock: true).frames[.shell]?.height == 700)
    }

    #if canImport(GhosttyKit)
    @Test(.requiresDisplay)
    func parkedGhosttyKeepsItsMountAndOwnSizeButRefusesInput() throws {
        _ = NSApplication.shared
        let pool = GhosttySurfacePool()
        let id = TerminalIdentity.shell("tab", workspaceId: .init(rawValue: "ws_a"), machineId: "machine")
        let other = TerminalIdentity.shell("tab", workspaceId: .init(rawValue: "ws_b"), machineId: "machine")
        let terminal = pool.view(for: id)
        func canvas(_ layout: CanvasLayout) -> some View {
            WorkCanvasHost(mountedPanes: [id], frames: layout.frames[.shell].map { [id: $0] } ?? [:],
                           dividers: layout.dividers, resize: { _, _ in }) { _, visible in
                GhosttyTerminalView(workingDirectory: NSTemporaryDirectory(), argv: ["/bin/cat"],
                                    terminal: id, surfacePool: pool, isFocused: visible)
            }
        }
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 841, height: 700),
                              styleMask: [.titled], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: canvas(layout(width: 841, dock: true)))
        window.contentView = host
        defer { window.contentView = nil; pool.release(id) }
        host.layoutSubtreeIfNeeded()
        let mount = try #require(terminal.superview)
        let surface = try #require(terminal.surface)
        for step in [layout(width: 840, dock: true), layout(width: 839, dock: true),
                     layout(width: 839, focused: .shell, dock: true), layout(width: 841),
                     layout(width: 841, zoomed: true, dock: true), layout(width: 841, dock: true)] {
            let previous = terminal.frame.size
            host.rootView = canvas(step)
            host.layoutSubtreeIfNeeded()
            #expect(terminal.superview === mount && terminal.surface == surface)
            #expect(terminal.acceptsFirstResponder == (step.frames[.shell] != nil))
            if step.frames[.shell] == nil { #expect(terminal.frame.size == previous) }
        }
        let sibling = pool.view(for: other)
        #expect(sibling !== terminal && sibling.surface == nil)
        pool.release(other)
    }
    #endif

    @Test func resizingZoomAndDockNeverRecreateANativeView() throws {
        _ = NSApplication.shared
        let counts = MountCounts()
        func canvas(_ layout: CanvasLayout) -> some View {
            let mounts = [CanvasLayout.Slot.conversation, .companion] + (layout.frames[.shell] == nil ? [] : [.shell])
            return WorkCanvasHost(mountedPanes: mounts,
                           frames: layout.frames, dividers: layout.dividers, resize: { _, _ in }) { slot, visible in
                Pane(isFocused: visible, isVisible: visible) {
                    if slot == .conversation { MountProbe(counts: counts) }
                    else { Color.clear }
                }
            }
        }

        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 841, height: 700),
                              styleMask: [.titled], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: canvas(layout(width: 841)))
        window.contentView = host
        defer { window.contentView = nil }
        host.layoutSubtreeIfNeeded()
        let original = try #require(counts.view)
        for step in [layout(width: 840), layout(width: 839), layout(width: 839, focused: .companion),
                     layout(width: 840, zoomed: true), layout(width: 841, focused: .companion, zoomed: true),
                     layout(width: 841, dock: true), layout(width: 841)] {
            let before = original.frame.size
            host.rootView = canvas(step)
            host.layoutSubtreeIfNeeded()
            #expect(counts.makes == 1 && counts.dismantles == 0)
            #expect(original.window === window)
            #expect(counts.enabled == (step.frames[.conversation] != nil))
            let expected = step.frames[.conversation]?.size ?? before
            #expect(abs(original.frame.width - expected.width) <= 1)
            #expect(abs(original.frame.height - expected.height) <= 1)
        }
    }
}

@MainActor
private final class MountCounts {
    var makes = 0
    var dismantles = 0
    var enabled = false
    weak var view: NSView?
}

private struct MountProbe: NSViewRepresentable {
    let counts: MountCounts
    @Environment(\.isEnabled) private var enabled

    func makeCoordinator() -> MountCounts { counts }
    func makeNSView(context: Context) -> NSView {
        counts.makes += 1
        let view = NSView()
        counts.view = view
        return view
    }

    func updateNSView(_ view: NSView, context: Context) { counts.enabled = enabled }

    static func dismantleNSView(_ view: NSView, coordinator: MountCounts) {
        coordinator.dismantles += 1
    }
}
#endif
