#if os(macOS)
import AppKit
import SwiftUI

struct ChatTurnHoverRegion: NSViewRepresentable {
    let enter: (Bool) -> Void
    let exit: () -> Void

    func makeNSView(context: Context) -> TrackingView { TrackingView() }

    func updateNSView(_ view: TrackingView, context: Context) {
        view.enter = enter
        view.exit = exit
    }

    final class TrackingView: NSView {
        var enter: ((Bool) -> Void)?
        var exit: (() -> Void)?
        private var tracking: NSTrackingArea?

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            guard tracking == nil else { return }
            let area = NSTrackingArea(rect: .zero, options: [
                .activeInKeyWindow, .inVisibleRect, .mouseEnteredAndExited, .mouseMoved,
            ], owner: self)
            addTrackingArea(area)
            tracking = area
        }

        override func mouseEntered(with event: NSEvent) { enter?(false) }
        override func mouseMoved(with event: NSEvent) { enter?(true) }
        override func mouseExited(with event: NSEvent) { exit?() }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
}
#endif
