#if os(macOS)
import AppKit
import SwiftUI

public extension View {
    func measuredWindowMetrics() -> some View { modifier(MeasuredWindowMetrics()) }
}

private struct MeasuredWindowMetrics: ViewModifier {
    @Environment(\.windowMetrics) private var inherited
    @State private var chrome: WindowChrome?
    @State private var cornerRadius: CGFloat = 0

    func body(content: Content) -> some View {
        let metrics = chrome.map {
            WindowMetrics(topInset: $0.topInset, leadingControlsMaxX: $0.leadingControlsMaxX,
                          bottomTrailingCornerRadius: cornerRadius, isMergedTitleBar: $0.isMergedTitleBar)
        } ?? inherited
        content
            .environment(\.windowMetrics, metrics)
            .onGeometryChange(for: CGFloat.self) { proxy in
                if #available(macOS 26, *) { return proxy.containerCornerInsets.bottomTrailing.width }
                return WindowMetrics.unattached.bottomTrailingCornerRadius
            } action: { cornerRadius = $0 }
            .background { WindowChromeReader(chrome: $chrome) }
    }
}

struct WindowChrome: Equatable {
    let topInset: CGFloat
    let leadingControlsMaxX: CGFloat
    let isMergedTitleBar: Bool

    @MainActor init(_ window: NSWindow) {
        let zoom = window.standardWindowButton(.zoomButton)
        self.init(styleMask: window.styleMask,
                  titlebarHeight: window.frame.height - window.contentLayoutRect.height,
                  zoomButtonMaxX: zoom.flatMap {
                      $0.isHiddenOrHasHiddenAncestor ? nil : $0.convert($0.bounds, to: nil).maxX
                  })
    }

    init(styleMask: NSWindow.StyleMask, titlebarHeight: CGFloat, zoomButtonMaxX: CGFloat?) {
        isMergedTitleBar = styleMask.contains(.fullSizeContentView)
        let fullScreen = styleMask.contains(.fullScreen)
        let minimum = WindowMetrics.unattached.topInset
        topInset = fullScreen ? minimum : max(minimum, titlebarHeight)
        leadingControlsMaxX = isMergedTitleBar && !fullScreen ? zoomButtonMaxX ?? 0 : 0
    }
}

private struct WindowChromeReader: NSViewRepresentable {
    @Binding var chrome: WindowChrome?

    func makeNSView(context: Context) -> Probe { Probe() }

    func updateNSView(_ view: Probe, context: Context) {
        view.chrome = $chrome
        view.scheduleRead()
    }

    static func dismantleNSView(_ view: Probe, coordinator: ()) { view.stop() }

    final class Probe: NSView {
        var chrome: Binding<WindowChrome?>?
        private var observations: [NSKeyValueObservation] = []
        private var pendingRead: Task<Void, Never>?

        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            stopObserving()
            if let window {
                for name in [NSWindow.didResizeNotification, NSWindow.didChangeScreenNotification,
                             NSWindow.didEnterFullScreenNotification, NSWindow.didExitFullScreenNotification] {
                    NotificationCenter.default.addObserver(self, selector: #selector(scheduleRead), name: name, object: window)
                }
                observations = [
                    window.observe(\.contentLayoutRect, options: [.new]) { [weak self] _, _ in
                        Task { @MainActor in self?.scheduleRead() }
                    },
                    window.observe(\.styleMask, options: [.new]) { [weak self] _, _ in
                        Task { @MainActor in self?.scheduleRead() }
                    },
                    window.observe(\.toolbar, options: [.new]) { [weak self] _, _ in
                        Task { @MainActor in self?.scheduleRead() }
                    },
                ]
            }
            scheduleRead()
        }

        override func layout() {
            super.layout()
            scheduleRead()
        }

        @objc func scheduleRead() {
            guard pendingRead == nil else { return }
            pendingRead = Task { @MainActor [weak self] in
                guard let self, !Task.isCancelled else { return }
                pendingRead = nil
                let reading = window.map(WindowChrome.init)
                if chrome?.wrappedValue != reading { chrome?.wrappedValue = reading }
            }
        }

        func stop() {
            stopObserving()
            pendingRead?.cancel()
            pendingRead = nil
            chrome = nil
        }

        private func stopObserving() {
            NotificationCenter.default.removeObserver(self)
            observations.removeAll()
        }
    }
}
#endif
