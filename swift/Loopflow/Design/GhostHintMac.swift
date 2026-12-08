#if os(macOS)
import AppKit
import Observation
import SwiftUI

@MainActor
@Observable
final class GhostHintController {
    private(set) var visible: UUID?
    @ObservationIgnored private var target: UUID?
    @ObservationIgnored private var pointer: CGPoint?
    @ObservationIgnored private var dwell: Task<Void, Never>?
    @ObservationIgnored private var activityChanged: ((Bool) -> Void)?
    private let delay: Duration

    init(delay: Duration = .milliseconds(700)) { self.delay = delay }

    @discardableResult
    func hover(_ id: UUID, at location: CGPoint) -> Task<Void, Never>? {
        // Layout and scroll can report hover again while the pointer is still.
        guard location != pointer else { return nil }
        let entering = target == nil
        pointer = location
        target = id
        visible = nil
        dwell?.cancel()
        if entering { activityChanged?(true) }
        let task = Task { [weak self, delay] in
            do { try await Task.sleep(for: delay) } catch { return }
            guard !Task.isCancelled, let self else { return }
            visible = id
            dwell = nil
        }
        dwell = task
        return task
    }

    func exit(_ id: UUID) {
        guard target == id else { return }
        dismiss()
        pointer = nil
    }

    func dismiss() {
        guard target != nil else { return }
        dwell?.cancel()
        dwell = nil
        target = nil
        visible = nil
        activityChanged?(false)
    }

    func dismissOnAppEvents() {
        var monitor: Any?
        activityChanged = { [weak self] active in
            if active {
                monitor = NSEvent.addLocalMonitorForEvents(
                    matching: [.scrollWheel, .keyDown, .leftMouseDown, .rightMouseDown]
                ) { [weak self] event in
                    self?.dismiss()
                    return event
                }
            } else if let previous = monitor {
                NSEvent.removeMonitor(previous)
                monitor = nil
            }
        }
        activityChanged?(target != nil)
    }
}

extension EnvironmentValues {
    @Entry var ghostHints: GhostHintController? = nil
}

public extension View {
    func ghostHintSurface() -> some View { modifier(GhostHintSurface()) }
}

struct GhostHintTarget: ViewModifier {
    let label: String
    let shortcut: String
    @Environment(\.ghostHints) private var hints
    @Environment(\.isEnabled) private var enabled
    @Environment(\.appearsActive) private var appearsActive
    @State private var id = UUID()

    func body(content: Content) -> some View {
        let shown = hints?.visible == id
        content
            .onContinuousHover { phase in
                switch phase {
                case .active where enabled && appearsActive: hints?.hover(id, at: NSEvent.mouseLocation)
                case .active, .ended: hints?.exit(id)
                }
            }
            .onChange(of: enabled && appearsActive) { _, available in
                if !available { hints?.exit(id) }
            }
            .onDisappear { hints?.exit(id) }
            .anchorPreference(key: GhostHintPreference.self, value: .bounds) { anchor in
                shown ? GhostHintPreference.Hint(label: label, shortcut: shortcut, anchor: anchor) : nil
            }
    }
}

private struct GhostHintSurface: ViewModifier {
    @State private var hints: GhostHintController = {
        let hints = GhostHintController()
        hints.dismissOnAppEvents()
        return hints
    }()
    @Environment(\.palette) private var palette

    func body(content: Content) -> some View {
        content
            .environment(\.ghostHints, hints)
            .environment(\.dismissGhostHint, hints.dismiss)
            .overlayPreferenceValue(GhostHintPreference.self) { hint in
                if let hint {
                    GeometryReader { geometry in
                        let shape = RoundedRectangle(cornerRadius: CornerRadius.floating)
                        GhostHintPlacement(target: geometry[hint.anchor]) {
                            HStack(spacing: Spacing.sm) {
                                Text(verbatim: hint.label).foregroundStyle(palette.text)
                                Text(verbatim: hint.shortcut).foregroundStyle(palette.textSecondary)
                            }
                            .font(Typography.meta)
                            .lineLimit(1)
                            .padding(.horizontal, Spacing.sm)
                            .padding(.vertical, Spacing.xs)
                            .background(palette.surface, in: shape)
                            .overlay { shape.strokeBorder(palette.borderStrong, lineWidth: Mark.hairline) }
                        }
                    }
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
                }
            }
            .onDisappear { hints.dismiss() }
    }
}

private struct GhostHintPreference: PreferenceKey {
    struct Hint {
        let label: String
        let shortcut: String
        let anchor: Anchor<CGRect>
    }

    static var defaultValue: Hint? { nil }
    static func reduce(value: inout Hint?, nextValue: () -> Hint?) { value = value ?? nextValue() }
}

private struct GhostHintPlacement: Layout {
    let target: CGRect

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions()
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard let hint = subviews.first else { return }
        let inset = Spacing.xs
        let width = max(0, bounds.width - 2 * inset)
        let size = hint.sizeThatFits(ProposedViewSize(width: width, height: nil))
        let x = min(max(target.midX - size.width / 2, inset), bounds.width - inset - size.width)
        let below = target.maxY + inset
        let y = below + size.height <= bounds.height - inset ? below : max(inset, target.minY - inset - size.height)
        hint.place(at: CGPoint(x: bounds.minX + x, y: bounds.minY + y), anchor: .topLeading,
                   proposal: ProposedViewSize(size))
    }
}
#endif
