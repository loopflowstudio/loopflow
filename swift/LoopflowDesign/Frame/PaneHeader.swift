import SwiftUI

public struct PaneHeader<Mode: Hashable & Sendable, Trailing: View>: View {
    public enum Leading: Equatable, Sendable {
        case label(String)
        case modes(title: String, items: [SegmentedSwitch<Mode>.Item], selection: Mode)
    }

    private let leading: Leading
    private let focused: Bool
    private let select: @MainActor (Mode) -> Void
    private let titleControl: AnyView?
    private let trailing: Trailing
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    public init(leading: Leading, focused: Bool, titleControl: AnyView? = nil, select: @escaping @MainActor (Mode) -> Void,
                @ViewBuilder trailing: () -> Trailing) {
        self.leading = leading
        self.focused = focused
        self.select = select
        self.titleControl = titleControl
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
        .padding(.horizontal, Spacing.paneInset)
        .frame(height: density.stripHeight)
        .contentShape(Rectangle())
        .overlay(alignment: .bottom) {
            if focused {
                palette.stageEdge.frame(height: Mark.hairline)
                    .accessibilityHidden(true)
                    .allowsHitTesting(false)
            }
        }
    }

    @ViewBuilder private func label(_ title: String) -> some View {
        if let titleControl { titleControl.help(title) }
        else {
            Text(verbatim: title)
                .foregroundStyle(focused ? palette.text : palette.textSecondary)
                .lineLimit(1)
                .help(title)
        }
    }
}

public extension PaneHeader where Mode == Never {
    init(label: String, focused: Bool, titleControl: AnyView? = nil, @ViewBuilder trailing: () -> Trailing) {
        self.init(leading: .label(label), focused: focused, titleControl: titleControl, select: { (_: Never) in }, trailing: trailing)
    }
}

public struct PaneOptionsMenu<Content: View>: View {
    private let title: String
    private let content: Content
    @Environment(\.palette) private var palette

    public init(_ title: String, @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    public var body: some View {
        Menu { content } label: {
            Image(systemName: "ellipsis")
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
                .frame(width: HitTarget.minimum)
                .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(LoopflowButtonStyle(.quiet))
        .menuIndicator(.hidden)
        .fixedSize()
        .accessibilityLabel(title)
    }
}

extension EnvironmentValues {
    @Entry var paneHeaderControls = false
}
