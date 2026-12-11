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

/// The split tree, focus, and geometry are shared. Each surface owns its leaf
/// content and recovery actions.
struct WorkspacePaneLayout<Pane: View, Recovery: View>: View {
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var windowVisible = true
    let panes: WorkPanes
    let isFocused: Bool
    var face: PaneState? = nil
    /// Desk margin around the panes; the Work window sets none because its stage insets itself.
    var inset: CGFloat = PaneGeometry.spacing
    let show: (PaneState) -> Void
    @ViewBuilder let paneContent: (PaneState, Bool) -> Pane
    @ViewBuilder let recovery: () -> Recovery

    var body: some View {
        let store = panes.multiplexer
        let solo = face ?? store.zoomedPaneId.flatMap { store.layout.pane(for: $0) }
        Group {
            if let layout = solo.map(LayoutNode.leaf) ?? store.visibleLayout {
                panes(layout, animateBrowser: solo == nil)
            } else {
                EmptyState(title: "Panes collapsed", sentence: "Your panes are kept. Show a pane to continue.") {
                    recovery()
                    Button("Show pane") { show(store.focusedPane) }
                }
            }
        }
        .environment(\.paneWindowVisible, windowVisible)
        .background(palette.desk)
        .background { PaneWindowVisibility(visible: $windowVisible) }
        .onChange(of: store.zoomedPaneId) { _, _ in endWorkspaceAction() }
        .onChange(of: store.collapsedPaneIds) { _, _ in endWorkspaceAction() }
    }

    private func panes(_ layout: LayoutNode, animateBrowser: Bool) -> some View {
        MultiplexerPaneViews(layout: layout,
            focusedPaneId: isFocused ? panes.multiplexer.focusedPaneId : "",
            browserAnimation: DesignAnimation.panel(!animateBrowser || reduceMotion || !windowVisible),
            store: panes.multiplexer, paneContent: paneContent)
            .padding(inset)
            .accessibilityIdentifier("sessions-multiplexer")
    }

    private func endWorkspaceAction() {
        Perf.stateObserved(Perf.retainedWorkspaceAction, id: "workspace", owner: panes.performanceOwner)
    }
}

extension View {
    func paneStage(focused: Bool) -> some View {
        modifier(PaneStage(focused: focused))
    }
}

private struct PaneStage: ViewModifier {
    let focused: Bool
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.paneWindowVisible) private var windowVisible

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.pane)
        let animation = DesignAnimation.standard(reduceMotion || !windowVisible)
        // Animate the frame separately from the retained terminal's layout.
        content
            .background {
                shape.fill(focused ? palette.stage : palette.desk)
                    .animation(animation, value: focused)
            }
            .clipShape(shape)
            .overlay {
                shape.strokeBorder(focused ? palette.stageEdge : .clear, lineWidth: Mark.hairline)
                    .animation(animation, value: focused)
                    .allowsHitTesting(false)
            }
            .onChange(of: focused) { _, focused in
                if focused && windowVisible { MacHaptics.paneStageFocused.play(reduceMotion: reduceMotion) }
            }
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

enum PaneGeometry {
    // Keep pane outlines inside the native window's larger lower corners.
    static let windowInset: CGFloat = 10
    static let spacing: CGFloat = 6
    static let cornerRadius = CornerRadius.pane
    /// Pane chrome and content keep clear of the corner arc on every edge.
    static let inset = cornerRadius
    // Nested curves share a center at the workspace's lower corners.
    static let workspaceCornerRadius = cornerRadius + spacing
    /// Square across the titlebar; rounded where the workspace nests in the window.
    static let workspaceShape = UnevenRoundedRectangle(
        topLeadingRadius: 0, bottomLeadingRadius: workspaceCornerRadius,
        bottomTrailingRadius: workspaceCornerRadius, topTrailingRadius: 0)
}

private struct MultiplexerPaneViews<Pane: View>: View {
    let layout: LayoutNode
    let focusedPaneId: String
    let browserAnimation: Animation?
    let store: MultiplexerStore
    @ViewBuilder let paneContent: (PaneState, Bool) -> Pane

    var body: some View {
        GeometryReader { geometry in
            let frames = SplitFrames(layout, size: geometry.size)
            let browserID = frames.panes.first { $0.pane.kind == .browser }?.pane.id
            ZStack {
                // Pane identity stays flat when a split is pruned.
                ForEach(frames.panes, id: \.pane.id) { entry in
                    let isBrowser = entry.pane.kind == .browser
                    paneContent(entry.pane, entry.pane.id == focusedPaneId)
                        .frame(width: entry.frame.width, height: entry.frame.height)
                        .clipped()
                        .position(x: entry.frame.midX, y: entry.frame.midY)
                        .transaction { $0.animation = nil }
                        .transition(isBrowser ? .panelSlide(from: .trailing) : .identity)
                        .zIndex(isBrowser ? 1 : 0)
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
            .animation(browserAnimation, value: browserID)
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

    private(set) var panes: [(pane: PaneState, frame: CGRect)] = []
    private(set) var dividers: [Divider] = []

    init(_ layout: LayoutNode, size: CGSize) {
        place(layout, in: CGRect(origin: .zero, size: size))
    }

    private mutating func place(_ node: LayoutNode, in bounds: CGRect) {
        switch node {
        case .leaf(let pane):
            panes.append((pane, bounds))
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
            dividers.append(Divider(id: .init(first: first.firstPane.id, second: second.firstPane.id),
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
                return CGSize(width: a.width + b.width + PaneGeometry.spacing, height: max(a.height, b.height))
            } else {
                return CGSize(width: max(a.width, b.width), height: a.height + b.height + PaneGeometry.spacing)
            }
        }
    }
}

struct SplitSizing {
    let extent: CGFloat
    let firstMinimum: CGFloat
    let secondMinimum: CGFloat
    var divider: CGFloat { min(PaneGeometry.spacing, max(0, extent)) }

    func constrain(_ ratio: Double) -> Double {
        guard extent > 0 else { return 0.5 }
        let available = max(0, extent - divider)
        let scale = min(1, available / max(1, firstMinimum + secondMinimum))
        let lower = (firstMinimum * scale + divider / 2) / extent
        let upper = 1 - (secondMinimum * scale + divider / 2) / extent
        return min(max(ratio, lower), max(lower, upper))
    }

    func snapped(_ ratio: Double) -> Double {
        let bounded = constrain(ratio)
        for target in [1 - LayoutNode.goldenRatio, LayoutNode.goldenRatio] {
            if abs(bounded - target) * extent <= 10, abs(constrain(target) - target) < 0.000001 {
                return target
            }
        }
        return bounded
    }
}

struct SplitDivider: View {
    let axis: SplitAxis
    let ratio: Double
    let sizing: SplitSizing
    let update: (Double) -> Void
    var commit: ((Double) -> Void)? = nil
    @Environment(\.palette) private var palette
    @State private var dragStart: Double?
    @State private var hovering = false

    var body: some View {
        Rectangle()
            .fill(hovering || dragStart != nil ? palette.borderActive : .clear)
            .frame(width: axis == .vertical ? sizing.divider : nil,
                   height: axis == .horizontal ? sizing.divider : nil)
            .overlay { DeskSeamTicks(vertical: axis == .vertical) }
            .contentShape(Rectangle())
            .onHover { inside in
                guard hovering != inside else { return }
                hovering = inside
                if inside { (axis == .vertical ? NSCursor.resizeLeftRight : NSCursor.resizeUpDown).push() }
                else { NSCursor.pop() }
            }
            .onDisappear { if hovering { NSCursor.pop(); hovering = false } }
            .gesture(
                DragGesture(minimumDistance: 0, coordinateSpace: .global)
                    .onChanged { value in
                        let start = dragStart ?? ratio
                        if dragStart == nil { dragStart = ratio }
                        let delta = axis == .vertical ? value.translation.width : value.translation.height
                        guard sizing.extent > 0 else { return }
                        update(sizing.snapped(start + Double(delta / sizing.extent)))
                    }
                    .onEnded { value in
                        let delta = axis == .vertical ? value.translation.width : value.translation.height
                        if sizing.extent > 0 { commit?(sizing.snapped((dragStart ?? ratio) + Double(delta / sizing.extent))) }
                        dragStart = nil
                    }
            )
            .accessibilityLabel(axis == .vertical ? "Resize panes horizontally" : "Resize panes vertically")
            .accessibilityValue("\(Int(ratio * 100)) percent")
            .accessibilityAdjustableAction { direction in
                let value = sizing.constrain(ratio + (direction == .increment ? 0.02 : -0.02))
                update(value)
                commit?(value)
            }
    }
}

/// Two register ticks at the ends of a Desk seam, centered across it.
struct DeskSeamTicks: View {
    let vertical: Bool
    @Environment(\.palette) private var palette

    var body: some View {
        let stack = vertical ? AnyLayout(VStackLayout(spacing: 0)) : AnyLayout(HStackLayout(spacing: 0))
        stack {
            tick
            Spacer(minLength: 0)
            tick
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private var tick: some View {
        Rectangle()
            .fill(palette.registerTick)
            .frame(width: vertical ? Mark.tick.width : Mark.tick.height,
                   height: vertical ? Mark.tick.height : Mark.tick.width)
            .padding(vertical ? .vertical : .horizontal, Spacing.xxs)
    }
}

/// Two views split by a divider that drags, as Task pane dividers do.
/// `vertical` places them side by side; `ratio` is the first one's share.
struct RatioSplit<First: View, Second: View>: View {
    let axis: SplitAxis
    let ratio: Double
    let update: (Double) -> Void
    /// A Desk seam draws two register ticks instead of a rule.
    var showsHairline = true
    @ViewBuilder let first: First
    @ViewBuilder let second: Second
    @Environment(\.palette) private var palette

    var body: some View {
        GeometryReader { geometry in
            let vertical = axis == .vertical
            let extent = vertical ? geometry.size.width : geometry.size.height
            let minimum: CGFloat = vertical ? 240 : 140
            let sizing = SplitSizing(extent: extent, firstMinimum: minimum, secondMinimum: minimum)
            let shown = sizing.constrain(ratio)
            let firstExtent = max(0, extent * shown - sizing.divider / 2)
            let secondExtent = max(0, extent - firstExtent - sizing.divider)
            let stack = vertical ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
            stack {
                first.frame(width: vertical ? firstExtent : nil, height: vertical ? nil : firstExtent).clipped()
                SplitDivider(axis: axis, ratio: shown, sizing: sizing, update: update)
                    .background {
                        if showsHairline {
                            palette.border.frame(width: vertical ? 1 : nil, height: vertical ? nil : 1)
                        }
                    }
                    .accessibilityIdentifier("wave-divider-\(vertical ? "band" : "strip")")
                second.frame(width: vertical ? secondExtent : nil, height: vertical ? nil : secondExtent).clipped()
            }
        }
    }
}

extension EnvironmentValues {
    @Entry var paneWindowVisible = true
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
