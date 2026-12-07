import Foundation
import Observation
import SwiftUI

#if os(macOS)
import AppKit
#endif

/// The one line that tells a person about something they did, or a read that
/// failed: at most one action, gone after six seconds unless it is a condition
/// (the Machine is away), which stays until it ends.
public struct Notice: Identifiable {
    public enum Kind: Sendable { case event, condition }

    public struct Action {
        public let title: String
        public let help: String?
        public let perform: @MainActor () -> Void

        public init(_ title: String, help: String? = nil, perform: @escaping @MainActor () -> Void) {
            self.title = title
            self.help = help
            self.perform = perform
        }
    }

    public let id = UUID()
    /// Posting a Notice with the key of the one shown refreshes it instead of
    /// replacing it: one Notice per failing part, not one per failure.
    public let key: String
    public let text: String
    public let action: Action?
    public let kind: Kind

    public init(_ text: String, key: String? = nil, action: Action? = nil, kind: Kind = .event) {
        self.key = key ?? text
        self.text = text
        self.action = action
        self.kind = kind
    }
}

/// One window's (Desktop) or app's (phone) Notice: at most one event over the
/// standing conditions. The event shows, else the newest condition; when the
/// event expires the condition shows again.
@MainActor
@Observable
public final class NoticeCenter {
    public static let eventLifetime = Duration.seconds(6)

    public private(set) var event: Notice?
    /// Standing conditions, oldest first; one per key.
    public private(set) var conditions: [Notice] = []
    /// Moves on every event posted, so a refreshed event restarts its six seconds.
    public private(set) var posted = 0

    public init() {}

    public var current: Notice? { event ?? conditions.last }

    /// A new event replaces the current one; a condition replaces the one with its key.
    public func post(_ notice: Notice) {
        switch notice.kind {
        case .event:
            event = notice
            posted += 1
        case .condition:
            if let index = conditions.firstIndex(where: { $0.key == notice.key }) {
                // The same condition read again stays as shown.
                if conditions[index].text != notice.text { conditions[index] = notice }
            } else {
                conditions.append(notice)
            }
        }
    }

    /// Keep the Machine's refusal visible while the affected lists reread.
    /// A later action or dismissal can still replace it.
    func reread(keeping notice: Notice, _ refresh: @MainActor () async -> Void) async {
        rereadingFor = notice.id
        defer { if rereadingFor == notice.id { rereadingFor = nil } }
        await refresh()
    }

    @ObservationIgnored private var rereadingFor: UUID?

    /// End the Notice keyed `key`: its condition is over, or its event no longer holds.
    public func clear(key: String) {
        conditions.removeAll { $0.key == key }
        if event?.key == key { event = nil }
    }

    /// Every reading an app shows reports here, by its failure. One turning into a
    /// failure posts one event keyed by its part, and its return clears it. A lost
    /// link posts nothing: the away condition says it once. A part whose failure
    /// was held back then posts its first failing reading once the link is back.
    public func read(_ part: String, _ what: String, from previous: String?, to next: String?,
                     link: PendingChanges.Link, action: Notice.Action? = nil) {
        let key = "read-\(part)"
        guard let reason = next else {
            heldFailures.remove(part)
            if previous != nil { clear(key: key) }
            return
        }
        guard previous == nil || heldFailures.contains(part) else { return }
        if link != .connected || (rereadingFor != nil && event?.id == rereadingFor) {
            heldFailures.insert(part)
            return
        }
        heldFailures.remove(part)
        post(Notice("\(what) couldn't be read: \(reason)", key: key, action: action))
    }

    /// Read failures held back while the Machine was away or explaining a refused write.
    @ObservationIgnored private var heldFailures: Set<String> = []

    /// Put away what is shown: the event, else the newest condition.
    public func dismiss() {
        if event != nil {
            event = nil
        } else if !conditions.isEmpty {
            conditions.removeLast()
        }
    }

    /// What the overlay runs after showing an event for its lifetime.
    func expire(_ posted: Int) {
        guard posted == self.posted else { return }
        event = nil
    }
}

/// The overlay at the bottom of a window: one line, at most one action.
public struct NoticeView: View {
    let center: NoticeCenter
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    #if os(macOS)
    @State private var hasWindow = false
    #endif

    public init(center: NoticeCenter) { self.center = center }

    public var body: some View {
        Group {
            #if os(macOS)
            ZStack(alignment: .bottom) {
                if !hasWindow { inline }
                NoticeWindowHost(pill: pill, hasWindow: $hasWindow)
                    .allowsHitTesting(false)
            }
            #else
            inline
            #endif
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
        .task(id: center.posted) {
            let posted = center.posted
            try? await Task.sleep(for: NoticeCenter.eventLifetime)
            if !Task.isCancelled { center.expire(posted) }
        }
    }

    private var pill: NoticePill? {
        center.current.map { NoticePill(notice: $0, center: center, palette: palette) }
    }

    private var inline: some View {
        ZStack {
            if let pill {
                pill
                    .shadow(color: palette.shadow, radius: 8, y: 2)
                    .padding(.bottom, Spacing.xl)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: center.current?.id)
    }
}

private struct NoticePill: View {
    let notice: Notice
    let center: NoticeCenter
    let palette: LoopflowPalette
    var widthLimit: CGFloat?

    var body: some View {
        HStack(spacing: Spacing.md) {
            Text(notice.text)
                .lineLimit(1)
                .accessibilityIdentifier("notice")
            if let action = notice.action {
                Button(action.title) {
                    center.dismiss()
                    action.perform()
                }
                .buttonStyle(.plain)
                .fontWeight(.semibold)
                .foregroundStyle(palette.success)
                .help(action.help ?? action.title)
                .accessibilityIdentifier("notice-action")
            }
        }
        .font(Typography.text)
        .foregroundStyle(palette.text)
        .padding(.leading, Spacing.lg)
        .padding(.trailing, Spacing.md)
        .padding(.vertical, Spacing.sm)
        .background(RoundedRectangle(cornerRadius: CornerRadius.row).fill(palette.surfaceElement))
        .overlay(RoundedRectangle(cornerRadius: CornerRadius.row).strokeBorder(palette.border, lineWidth: 1))
        .frame(maxWidth: widthLimit)
        .fixedSize(horizontal: widthLimit != nil, vertical: widthLimit != nil)
    }
}

#if os(macOS)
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
            reportAttachment()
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
            reportAttachment()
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

        // Attachment can change during a SwiftUI layout pass.
        private func reportAttachment() {
            guard attached?.wrappedValue != (parent != nil) else { return }
            Task { @MainActor [weak self] in
                guard let self, let attached, attached.wrappedValue != (parent != nil) else { return }
                attached.wrappedValue = parent != nil
            }
        }

        @objc private func position() {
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
#endif
