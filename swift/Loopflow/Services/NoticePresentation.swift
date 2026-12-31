#if os(macOS)
import LoopflowDesign
import AppKit
import SwiftUI

struct NoticeHold: ViewModifier {
    let notice: Notice
    let center: NoticeCenter

    func body(content: Content) -> some View {
        content.onHover { hovering in
            if notice.machine != nil { center.setHeld(hovering, for: notice.id) }
        }
    }
}

struct NoticePresentation: ViewModifier {
    let pill: NoticePill?
    @State private var hasWindow = false

    func body(content: Content) -> some View {
        ZStack(alignment: .bottom) {
            if !hasWindow { content.padding(.horizontal, Spacing.xl) }
            NoticeWindowHost(pill: pill, hasWindow: $hasWindow)
                .allowsHitTesting(false)
        }
    }
}

/// A child window puts the pill above native WebKit and Metal surfaces. The
/// window is only as big as the pill, so other clicks go straight to the pane.
private struct NoticeWindowHost: NSViewRepresentable {
    let pill: NoticePill?
    @Binding var hasWindow: Bool

    func makeNSView(context: Context) -> Anchor { Anchor() }

    func updateNSView(_ view: Anchor, context: Context) {
        view.update(pill, attached: $hasWindow)
    }

    static func dismantleNSView(_ view: Anchor, coordinator: ()) {
        view.detach()
    }

    private final class Panel: NSPanel {
        override var canBecomeKey: Bool { false }
        override var canBecomeMain: Bool { false }
    }

    private final class PillHost: NSHostingView<NoticePill> {
        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    }

    final class Anchor: NSView {
        private weak var parent: NSWindow?
        private var panel: Panel?
        private var pill: NoticePill?
        private var attached: Binding<Bool>?

        func update(_ pill: NoticePill?, attached: Binding<Bool>) {
            self.pill = pill
            self.attached = attached
            position()
        }

        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            detach()
            parent = window
            if let parent {
                let center = NotificationCenter.default
                for name in [NSWindow.didMoveNotification, NSWindow.didResizeNotification,
                             NSWindow.didChangeOcclusionStateNotification, NSWindow.didMiniaturizeNotification,
                             NSWindow.didDeminiaturizeNotification, NSWindow.didEndSheetNotification] {
                    center.addObserver(self, selector: #selector(position), name: name, object: parent)
                }
                for name in [NSWindow.willMiniaturizeNotification, NSWindow.willBeginSheetNotification] {
                    center.addObserver(self, selector: #selector(hide), name: name, object: parent)
                }
                center.addObserver(self, selector: #selector(detach), name: NSWindow.willCloseNotification, object: parent)
            }
            position()
        }

        override func setFrameSize(_ newSize: NSSize) {
            super.setFrameSize(newSize)
            position()
        }

        override func setFrameOrigin(_ newOrigin: NSPoint) {
            super.setFrameOrigin(newOrigin)
            position()
        }

        // Keep the inline Notice until the parent can show a child window.
        private var hasVisibleParent: Bool { parent?.isVisible == true }

        // Attachment can change during a SwiftUI layout pass.
        private func reportAttachment() {
            guard attached?.wrappedValue != hasVisibleParent else { return }
            Task { @MainActor [weak self] in
                guard let self, let attached, attached.wrappedValue != hasVisibleParent else { return }
                attached.wrappedValue = hasVisibleParent
            }
        }

        @objc private func position() {
            reportAttachment()
            guard let parent, parent.isVisible, !parent.isMiniaturized, parent.attachedSheet == nil,
                  var pill, bounds.width > Spacing.xl * 2, bounds.height > 0 else {
                hide()
                return
            }
            pill.widthLimit = bounds.width - Spacing.xl * 2
            let panel = panel ?? makePanel(pill)
            guard let hosting = panel.contentView as? PillHost else { return }
            let previous = hosting.rootView
            if previous.notice.id != pill.notice.id || previous.widthLimit != pill.widthLimit
                || previous.palette.definition != pill.palette.definition {
                hosting.rootView = pill
            }
            let size = hosting.intrinsicContentSize
            let anchor = parent.convertToScreen(convert(bounds, to: nil))
            let frame = NSRect(x: anchor.midX - size.width / 2, y: anchor.minY + Spacing.xl,
                               width: size.width, height: size.height).integral
            if panel.frame != frame { panel.setFrame(frame, display: true) }
            if panel.parent == nil { parent.addChildWindow(panel, ordered: .above) }
        }

        private func makePanel(_ content: NoticePill) -> Panel {
            let panel = Panel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel],
                              backing: .buffered, defer: false)
            panel.backgroundColor = .clear
            panel.isOpaque = false
            panel.hasShadow = true
            panel.hidesOnDeactivate = false
            let hosting = PillHost(rootView: content)
            hosting.sizingOptions = [.intrinsicContentSize]
            panel.contentView = hosting
            self.panel = panel
            return panel
        }

        @objc private func hide() {
            guard let panel else { return }
            panel.parent?.removeChildWindow(panel)
            panel.orderOut(nil)
            self.panel = nil
        }

        @objc func detach() {
            NotificationCenter.default.removeObserver(self)
            hide()
            parent = nil
        }
    }
}
#else
import SwiftUI
import UIKit

struct NoticeHold: ViewModifier, UIGestureRecognizerRepresentable {
    let notice: Notice
    let center: NoticeCenter

    func body(content: Content) -> some View {
        if notice.machine != nil {
            content.gesture(self)
        } else {
            content
        }
    }

    func makeUIGestureRecognizer(context: Context) -> NoticeTouchHoldRecognizer {
        NoticeTouchHoldRecognizer()
    }

    func handleUIGestureRecognizerAction(_ press: NoticeTouchHoldRecognizer, context: Context) {
        changed(press.state)
    }

    func changed(_ state: UIGestureRecognizer.State) {
        switch state {
        case .began: center.setHeld(true, for: notice.id)
        case .ended, .cancelled, .failed: center.setHeld(false, for: notice.id)
        default: break
        }
    }
}

/// Observe touch-down through release or cancellation alongside Copy and the action button.
final class NoticeTouchHoldRecognizer: UILongPressGestureRecognizer, UIGestureRecognizerDelegate {
    init() {
        super.init(target: nil, action: nil)
        minimumPressDuration = 0
        allowableMovement = .greatestFiniteMagnitude
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
        delegate = self
    }

    func gestureRecognizer(_ gesture: UIGestureRecognizer,
                           shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }
}

struct NoticePresentation: ViewModifier {
    let pill: NoticePill?

    func body(content: Content) -> some View { content }
}
#endif
