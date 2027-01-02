import LoopflowDesign
import Foundation
import Observation
import SwiftUI

/// An event or standing condition with optional diagnostic text and at most one action.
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
    public let machine: String?
    public let action: Action?
    public let kind: Kind

    public init(_ text: String, machine: String? = nil, key: String? = nil, action: Action? = nil, kind: Kind = .event) {
        self.key = key ?? text
        self.text = text
        self.machine = machine
        self.action = action
        self.kind = kind
    }

    public init(_ lead: String, failure: FailureText?, key: String? = nil, action: Action? = nil) {
        self.init(FailureText.join(lead, failure?.sentence), machine: failure?.machine, key: key, action: action)
    }

    public static func write(_ subject: String, _ verb: String, unconfirmed: Bool, failure: FailureText?,
                             key: String? = nil, action: Action? = nil) -> Notice {
        let lead = unconfirmed ? "\(subject) may not have been \(verb)." : "\(subject) couldn't be \(verb)"
        return Notice(lead, failure: failure, key: key, action: action)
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
    @ObservationIgnored private var held = false
    /// Standing conditions, oldest first; one per key.
    public private(set) var conditions: [Notice] = []
    /// Restarts the six seconds when an event is posted or a hold ends.
    public private(set) var posted = 0

    public init() {}

    public var current: Notice? { event ?? conditions.last }

    /// A new event replaces the current one; a condition replaces the one with its key.
    public func post(_ notice: Notice) {
        switch notice.kind {
        case .event:
            event = notice
            held = false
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


    /// End the Notice keyed `key`: its condition is over, or its event no longer holds.
    public func clear(key: String) {
        conditions.removeAll { $0.key == key }
        if event?.key == key { event = nil }
    }

    /// Every reading an app shows reports here, by its failure. One turning into a
    /// failure posts one event keyed by its part, and its return clears it. A lost
    /// link posts nothing: the away condition says it once. A part whose failure
    /// was held back then posts its first failing reading once the link is back.
    public func read(_ part: String, _ what: String, from previous: FailureText?, to next: FailureText?,
                     link: PendingChanges.Link, action: Notice.Action? = nil) {
        let key = "read-\(part)"
        guard let reason = next else {
            heldFailures.remove(part)
            if previous != nil { clear(key: key) }
            return
        }
        guard previous == nil || heldFailures.contains(part) else { return }
        if link != .connected {
            heldFailures.insert(part)
            return
        }
        heldFailures.remove(part)
        post(Notice("\(what) couldn't be read", failure: reason, key: key, action: action))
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

    func setHeld(_ holding: Bool, for id: UUID) {
        guard event?.id == id, held != holding else { return }
        held = holding
        if !holding { posted += 1 }
    }

    /// What the overlay runs after showing an event for its lifetime.
    func expire(_ posted: Int) {
        guard posted == self.posted, !held else { return }
        event = nil
    }
}

/// A floating Notice anchored to the requested edge on iPhone and the bottom on Desktop.
public struct NoticeView: View {
    let center: NoticeCenter
    private let edge: VerticalEdge
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    public init(center: NoticeCenter, edge: VerticalEdge = .bottom) {
        self.center = center
        self.edge = edge
    }

    public var body: some View {
        let pill = center.current.map { NoticePill(notice: $0, center: center, palette: palette) }
        let atTop = edge == .top
        let inset = atTop ? Spacing.md : Spacing.xl
        ZStack {
            if let pill {
                pill
                    .compositingGroup()
                    .shadow(color: palette.shadow, radius: 8, y: 2)
                    .padding(atTop ? .top : .bottom, inset)
                    .transition(.offset(y: atTop ? -inset : inset).combined(with: .opacity))
            }
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: pill?.notice.id)
        .modifier(NoticePresentation(pill: pill))
        .frame(maxHeight: .infinity, alignment: atTop ? .top : .bottom)
        .task(id: center.posted) {
            let posted = center.posted
            try? await Task.sleep(for: NoticeCenter.eventLifetime)
            if !Task.isCancelled { center.expire(posted) }
        }
    }
}

struct NoticePill: View {
    let notice: Notice
    let center: NoticeCenter
    let palette: LoopflowPalette
    var widthLimit: CGFloat?
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        NoticeLayout(widthLimit: widthLimit) { content }
    }

    private var content: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.row)
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(spacing: Spacing.md) {
                Text(notice.text)
                    // Three lines of enlarged text can end before the sentence says what happened.
                    .lineLimit(textSize > .large ? nil : 3)
                    .accessibilityIdentifier("notice")
                if let action = notice.action {
                    Button(action.title) {
                        center.dismiss()
                        action.perform()
                    }
                    #if os(iOS)
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    #else
                    .buttonStyle(.plain)
                    .fontWeight(.semibold)
                    .foregroundStyle(palette.success)
                    #endif
                    .layoutPriority(1)
                    .help(action.help ?? action.title)
                    .accessibilityIdentifier("notice-action")
                }
            }
            if let machine = notice.machine {
                MachineDiagnostic(machine)
                    .lineLimit(3)
                    .accessibilityIdentifier("notice-machine")
                    #if os(macOS)
                    .contextMenu {
                        Button("Copy") { copyToPasteboard(machine) }
                    }
                    #else
                    .textSelection(.enabled)
                    #endif
            }
        }
        .font(Typography.text)
        .foregroundStyle(palette.text)
        .padding(.leading, Spacing.lg)
        .padding(.trailing, Spacing.md)
        .padding(.vertical, Spacing.sm)
        .ground(.surfaceElement, in: shape)
        .overlay(shape.strokeBorder(palette.border, lineWidth: 1))
        .environment(\.palette, palette) // The Desktop panel has its own hosting view.
        .modifier(NoticeHold(id: notice.id, center: center))
        .onDisappear { center.setHeld(false, for: notice.id) }
    }
}

/// The panel asks for intrinsic size without proposing a width. Offer the
/// available width so text wraps, but only claim what the Notice uses.
private struct NoticeLayout: Layout {
    let widthLimit: CGFloat?

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        subviews[0].sizeThatFits(ProposedViewSize(width: widthLimit ?? proposal.width, height: nil))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews[0].place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}
