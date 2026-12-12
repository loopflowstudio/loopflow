import SwiftUI

public struct PaneHeader<Mode: Hashable & Sendable, Trailing: View>: View {
    public enum Leading: Equatable, Sendable {
        case label(String)
        case modes(title: String, items: [SegmentedSwitch<Mode>.Item], selection: Mode)
    }

    private let leading: Leading
    private let focused: Bool
    private let select: @MainActor (Mode) -> Void
    private let trailing: Trailing
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    public init(leading: Leading, focused: Bool, select: @escaping @MainActor (Mode) -> Void,
                @ViewBuilder trailing: () -> Trailing) {
        self.leading = leading
        self.focused = focused
        self.select = select
        self.trailing = trailing()
    }

    public var body: some View {
        HStack(spacing: Spacing.sm) {
            switch leading {
            case .label(let title):
                label(title)
            case .modes(let title, let items, let selection):
                label(title)
                SegmentedSwitch(items: items, selection: selection,
                                compact: true, select: select)
                    .fixedSize()
            }
            Spacer(minLength: 0)
            HStack(spacing: Spacing.xs) { trailing }
                .fixedSize(horizontal: true, vertical: false)
        }
        .environment(\.paneHeaderControls, true)
        .font(Typography.meta)
        .padding(.horizontal, Pane<EmptyView>.inset)
        .frame(height: density.stripHeight)
        .contentShape(Rectangle())
        .overlay(alignment: .bottom) {
            if focused { HairlineDivider(ink: palette.stageEdge).allowsHitTesting(false) }
        }
    }

    private func label(_ title: String) -> some View {
        Text(verbatim: title)
            .foregroundStyle(focused ? palette.text : palette.textSecondary)
            .lineLimit(1)
            .help(title)
    }
}

public extension PaneHeader where Mode == Never {
    init(label: String, focused: Bool, @ViewBuilder trailing: () -> Trailing) {
        self.init(leading: .label(label), focused: focused, select: { (_: Never) in }, trailing: trailing)
    }
}

extension EnvironmentValues {
    @Entry var paneHeaderControls = false
}
