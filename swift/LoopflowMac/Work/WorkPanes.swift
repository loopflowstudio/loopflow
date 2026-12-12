import LoopflowDesign
import AppKit
import Loopflow
import SwiftUI

/// The panes of one Work and the native terminals they retain.
@MainActor
@Observable
final class WorkPanes {
    let multiplexer: MultiplexerStore
    let surfaces: GhosttySurfacePool
    let performanceOwner = UUID()

    init(multiplexer: MultiplexerStore, surfaces: GhosttySurfacePool) {
        self.multiplexer = multiplexer
        self.surfaces = surfaces
    }

    func toggleFocus(_ paneId: String) {
        Perf.begin(Perf.retainedWorkspaceAction, multiplexer.zoomedPaneId == nil ? "focus" : "restore", id: "workspace", owner: performanceOwner)
        multiplexer.toggleZoom(paneId)
    }

    func setCollapsed(paneId: String, collapsed: Bool) {
        Perf.begin(Perf.retainedWorkspaceAction, collapsed ? "collapse" : "expand", id: "workspace", owner: performanceOwner)
        multiplexer.setCollapsed(paneId: paneId, collapsed: collapsed)
    }
}

/// The split tree, focus, and geometry are shared. The caller draws each leaf.
struct WorkspacePaneLayout<Pane: View>: View {
    @Environment(\.palette) private var palette
    @State private var windowVisible = true
    let panes: WorkPanes
    let isFocused: Bool
    @ViewBuilder let paneContent: (String, Bool) -> Pane

    var body: some View {
        let store = panes.multiplexer
        Group {
            if let layout = store.zoomedPaneId.map(LayoutNode.leaf) ?? store.visibleLayout {
                MultiplexerPaneViews(layout: layout,
                    focusedPaneId: isFocused ? store.focusedPaneId : "",
                    store: store, paneContent: paneContent)
                    .accessibilityIdentifier("sessions-multiplexer")
            } else {
                EmptyState(title: "Panes collapsed", sentence: "Your panes are kept. Show a pane to continue.") {
                    Button("Show pane") { store.setFocusedPane(store.focusedPaneId) }
                }
            }
        }
        .environment(\.paneWindowVisible, windowVisible)
        .background(palette.desk)
        .background { PaneWindowVisibility(visible: $windowVisible) }
        .onChange(of: store.zoomedPaneId) { _, _ in endWorkspaceAction() }
        .onChange(of: store.collapsedPaneIds) { _, _ in endWorkspaceAction() }
    }

    private func endWorkspaceAction() {
        Perf.stateObserved(Perf.retainedWorkspaceAction, id: "workspace", owner: panes.performanceOwner)
    }
}

/// Opening keeps available history readable until the terminal takes its place.
/// An empty pane delays its centered spinner briefly so fast opens never flash;
/// retained output stays clear of overlays while the pane strip shows progress.
struct SessionOpeningView: View {
    @Environment(\.paneWindowVisible) private var windowVisible
    let screen: String?
    var spinnerDelay: Duration = .milliseconds(180)
    @Environment(\.palette) private var palette
    @State private var showsSpinner: Bool

    init(screen: String?, spinnerDelay: Duration = .milliseconds(180)) {
        self.screen = screen
        self.spinnerDelay = spinnerDelay
        _showsSpinner = State(initialValue: spinnerDelay <= .zero)
    }

    var body: some View {
        Group {
            if let screen {
                ScrollView {
                    Text(screen).font(Typography.mono)
                        .foregroundStyle(palette.text)
                        .opacity(0.6)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            } else {
                ZStack {
                    if showsSpinner && windowVisible {
                        ProgressView()
                            .accessibilityLabel("Opening session")
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .task(id: spinnerDelay) {
                    guard !showsSpinner else { return }
                    try? await Task.sleep(for: spinnerDelay)
                    guard !Task.isCancelled else { return }
                    showsSpinner = true
                }
            }
        }
    }
}

private struct MultiplexerPaneViews<Pane: View>: View {
    let layout: LayoutNode
    let focusedPaneId: String
    let store: MultiplexerStore
    @ViewBuilder let paneContent: (String, Bool) -> Pane

    var body: some View {
        GeometryReader { geometry in
            let frames = SplitFrames(layout, size: geometry.size)
            ZStack {
                // Pane identity stays flat when a split is pruned.
                ForEach(frames.panes, id: \.id) { entry in
                    paneContent(entry.id, entry.id == focusedPaneId)
                        .frame(width: entry.frame.width, height: entry.frame.height)
                        .clipped()
                        .position(x: entry.frame.midX, y: entry.frame.midY)
                        .transaction { $0.animation = nil }
                        .transition(.identity)
                }
                ForEach(frames.dividers) { divider in
                    SplitDivider(axis: divider.axis, ratio: divider.ratio, sizing: divider.sizing,
                        update: { store.updateRatio(between: divider.id.first, and: divider.id.second, ratio: $0) })
                        .frame(width: divider.frame.width, height: divider.frame.height)
                        .position(x: divider.frame.midX, y: divider.frame.midY)
                        .transition(.identity)
                        .transaction { $0.animation = nil }
                }
            }
            .clipped()
        }
    }
}

private struct SplitFrames {
    struct Divider: Identifiable {
        struct ID: Hashable {
            let first: String
            let second: String
        }
        let id: ID
        let axis: SplitAxis
        let ratio: Double
        let sizing: SplitSizing
        let frame: CGRect
    }

    private(set) var panes: [(id: String, frame: CGRect)] = []
    private(set) var dividers: [Divider] = []

    init(_ layout: LayoutNode, size: CGSize) {
        place(layout, in: CGRect(origin: .zero, size: size))
    }

    private mutating func place(_ node: LayoutNode, in bounds: CGRect) {
        switch node {
        case .leaf(let id):
            panes.append((id, bounds))
        case .split(let axis, let first, let second, let ratio):
            let vertical = axis == .vertical
            let extent = vertical ? bounds.width : bounds.height
            let firstSize = first.minimumPaneSize
            let secondSize = second.minimumPaneSize
            let sizing = SplitSizing(extent: extent,
                firstMinimum: vertical ? firstSize.width : firstSize.height,
                secondMinimum: vertical ? secondSize.width : secondSize.height)
            let displayedRatio = sizing.constrain(ratio)
            let firstExtent = max(0, extent * displayedRatio - sizing.divider / 2)
            let edge: CGRectEdge = vertical ? .minXEdge : .minYEdge
            let (firstFrame, rest) = bounds.divided(atDistance: firstExtent, from: edge)
            let (divider, secondFrame) = rest.divided(atDistance: sizing.divider, from: edge)
            dividers.append(Divider(id: .init(first: first.paneIds[0], second: second.paneIds[0]),
                axis: axis, ratio: displayedRatio, sizing: sizing, frame: divider))
            place(first, in: firstFrame)
            place(second, in: secondFrame)
        }
    }
}

/// Minimums follow the visible split tree; short windows shrink them together.
extension LayoutNode {
    var minimumPaneSize: CGSize {
        switch self {
        case .leaf: return CGSize(width: 240, height: 140)
        case .split(let axis, let first, let second, _):
            let a = first.minimumPaneSize, b = second.minimumPaneSize
            if axis == .vertical {
                return CGSize(width: a.width + b.width + Spacing.gutter, height: max(a.height, b.height))
            } else {
                return CGSize(width: max(a.width, b.width), height: a.height + b.height + Spacing.gutter)
            }
        }
    }
}

/// Report the window's drawability once for the pane tree, without changing
/// which panes are mounted or which native view has focus.
struct PaneWindowVisibility: NSViewRepresentable {
    @Binding var visible: Bool

    func makeNSView(context: Context) -> Probe { Probe() }

    func updateNSView(_ view: Probe, context: Context) {
        view.visible = $visible
        view.refresh()
    }

    static func dismantleNSView(_ view: Probe, coordinator: ()) {
        view.stop()
    }

    final class Probe: NSView {
        var visible: Binding<Bool>?

        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            let center = NotificationCenter.default
            center.removeObserver(self)
            if let window {
                for name in [NSWindow.didChangeOcclusionStateNotification, NSWindow.didMiniaturizeNotification,
                             NSWindow.didDeminiaturizeNotification] {
                    center.addObserver(self, selector: #selector(refresh), name: name, object: window)
                }
                for name in [NSApplication.didHideNotification, NSApplication.didUnhideNotification] {
                    center.addObserver(self, selector: #selector(refresh), name: name, object: NSApp)
                }
            }
            refresh()
        }

        private var drawable: Bool {
            guard let window else { return true }
            return window.occlusionState.contains(.visible) && !window.isMiniaturized && !NSApp.isHidden
        }

        @objc func refresh() {
            guard visible?.wrappedValue != drawable else { return }
            // Mount and reparent happen during SwiftUI layout. Read the current
            // window again on delivery so an old window can't cover a new one.
            Task { @MainActor [weak self] in
                guard let self, let visible, visible.wrappedValue != drawable else { return }
                visible.wrappedValue = drawable
            }
        }

        func stop() {
            visible = nil
            NotificationCenter.default.removeObserver(self)
        }
    }
}

/// A search input drawn as a field, so it never reads as another header row.
struct SearchBox<Content: View>: View {
    @ViewBuilder let content: Content
    @Environment(\.palette) private var palette

    var body: some View {
        HStack(spacing: Spacing.xs) {
            Image(systemName: "magnifyingglass").foregroundStyle(palette.textSecondary)
            content
        }
        .padding(.horizontal, Spacing.sm).padding(.vertical, Spacing.xs)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.control))
        .overlay(RoundedRectangle(cornerRadius: CornerRadius.control).strokeBorder(palette.borderStrong))
    }
}
