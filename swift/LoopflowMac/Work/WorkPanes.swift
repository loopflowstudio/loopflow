import LoopflowDesign
import AppKit
import Loopflow
import SwiftUI

/// A Work keeps its chosen Sessions and divider position across page visits.
@MainActor @Observable
final class WorkPanes {
    typealias Address = WorkTreeProjection.SessionAddress

    private(set) var open: [Address]
    private(set) var focused: Address
    private(set) var hidden: Address?
    private var focusBeforeZoom: Address?
    let performanceOwner = UUID()
    var ratio = 0.5

    init(_ primary: Address) {
        open = [primary]
        focused = primary
    }

    var zoomed: Bool { focusBeforeZoom != nil }
    var canHide: Bool { open.count == 2 && hidden == nil }
    var visible: [Address] { zoomed ? [focused] : open.filter { $0 != hidden } }

    func reconcile(_ available: [Address]) {
        guard let first = available.first else { return }
        let surviving = open.filter(available.contains)
        let next = surviving.isEmpty ? [first] : surviving
        guard next != open else { return }
        open = next
        hidden = nil
        focusBeforeZoom = nil
        focused = next[0]
    }

    func show(_ address: Address) {
        if !open.contains(address), let index = open.firstIndex(of: focused) {
            open[index] = address
        }
        focus(address)
    }

    func openBeside(_ address: Address, from primary: Address) {
        guard address != primary else { return }
        open = [primary, address]
        hidden = nil
        focusBeforeZoom = nil
        focused = address
        ratio = 0.5
    }

    func focus(_ address: Address) {
        guard open.contains(address) else { return }
        if hidden == address { hidden = nil }
        focused = address
    }

    func hide(_ address: Address) {
        guard canHide, open.contains(address), let other = open.first(where: { $0 != address }) else { return }
        Perf.begin(Perf.retainedWorkspaceAction, "collapse", id: "workspace", owner: performanceOwner)
        hidden = address
        focusBeforeZoom = nil
        focused = other
    }

    func toggleZoom(_ address: Address) {
        Perf.begin(Perf.retainedWorkspaceAction, zoomed ? "restore" : "focus", id: "workspace", owner: performanceOwner)
        if let previous = focusBeforeZoom, focused == address {
            focusBeforeZoom = nil
            if open.contains(previous) { focus(previous) }
        } else {
            focusBeforeZoom = focusBeforeZoom ?? focused
            focus(address)
        }
    }
}

/// Key each visible pane by its Session so a split or focus change keeps its native view.
struct WorkspacePaneLayout<Pane: View>: View {
    @Environment(\.palette) private var palette
    @State private var windowVisible = true
    let panes: WorkPanes
    let isFocused: Bool
    @ViewBuilder let paneContent: (WorkPanes.Address, Bool) -> Pane

    var body: some View {
        let visible = panes.visible
        GeometryReader { geometry in
            let sizing = SplitSizing(extent: geometry.size.width)
            let ratio = sizing.constrain(panes.ratio)
            HStack(spacing: 0) {
                ForEach(visible, id: \.self) { address in
                    let leading = visible.count == 2 && address == visible.first
                    paneContent(address, isFocused && address == panes.focused)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .frame(width: leading ? sizing.leadingWidth(at: ratio) : nil)
                        .clipped()
                    if leading {
                        SplitDivider(ratio: ratio, sizing: sizing) { panes.ratio = min(max($0, 0.1), 0.9) }
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .transaction { $0.animation = nil }
        }
        .accessibilityIdentifier("sessions-multiplexer")
        .environment(\.paneWindowVisible, windowVisible)
        .background(palette.desk)
        .background { PaneWindowVisibility(visible: $windowVisible) }
        .onChange(of: panes.zoomed) { _, _ in endWorkspaceAction() }
        .onChange(of: panes.hidden) { _, _ in endWorkspaceAction() }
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
