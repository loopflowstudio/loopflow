import SwiftUI

/// Tactile keyboard shortcut badge (e.g. `1`, `⌘K`, `⌥Tab`, `↩`).
public struct Keycap: View {
    let label: String
    @Environment(\.palette) private var palette

    public init(_ label: String) { self.label = label }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        Text(verbatim: label)
            .font(Typography.metaMono)
            .foregroundStyle(palette.text)
            .lineLimit(1)
            .padding(.horizontal, Spacing.xs)
            .frame(minWidth: 18, minHeight: 17)
            .background(palette.codeWell)
            .overlay(shape.strokeBorder(palette.borderStrong, lineWidth: Mark.hairline))
            .keycapBase(palette.borderStrong)
            .clipShape(shape)
    }
}

/// Clickable action paired with a leading `Keycap` (e.g. `[1] Continue` on Checkpoints and the command slip).
public struct KeycapButton: View {
    let key: String
    let label: String
    let action: () -> Void
    @Environment(\.palette) private var palette
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.isFocused) private var focused
    @State private var hovering = false

    public init(_ key: String, _ label: String, action: @escaping () -> Void) {
        self.key = key
        self.label = label
        self.action = action
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        Button(action: action) {
            HStack(spacing: Spacing.xs) {
                Keycap(key)
                Text(verbatim: label)
                    .font(Typography.meta)
                    .foregroundStyle(isEnabled ? palette.text : palette.textTertiary)
                    .lineLimit(1)
            }
            .padding(.leading, Spacing.xxs)
            .padding(.trailing, Spacing.sm)
            .frame(minHeight: HitTarget.minimum)
            .background(shape.fill(hovering && isEnabled ? palette.hoverFill : .clear))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .keyboardFocusRing(focused, cornerRadius: CornerRadius.control)
    }
}

/// Monochrome filter toggle with a border when selected.
public struct FilterChip: View {
    let title: String
    let count: Int?
    let countColor: Color?
    let selected: Bool
    let action: () -> Void
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @Environment(\.isFocused) private var focused
    @State private var hovering = false

    public init(_ title: String, count: Int? = nil, countColor: Color? = nil, selected: Bool,
                action: @escaping () -> Void) {
        self.title = title
        self.count = count
        self.countColor = countColor
        self.selected = selected
        self.action = action
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        Button(action: action) {
            HStack(spacing: Spacing.xs) {
                Text(verbatim: title)
                if let count, count > 0 {
                    Text(verbatim: "\(count)")
                        .font(Typography.meta.monospacedDigit())
                        .foregroundStyle(countColor ?? (selected ? palette.text : palette.textSecondary))
                }
            }
            .font(Typography.meta)
            .foregroundStyle(selected || hovering ? palette.text : palette.textSecondary)
            .lineLimit(1)
            .padding(.horizontal, Spacing.sm)
            .frame(height: density.slipHeight)
            .background(selected ? palette.selectionFill : (hovering ? palette.hoverFill : .clear), in: shape)
            .overlay { if selected { shape.strokeBorder(palette.borderStrong, lineWidth: Mark.hairline) } }
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .accessibilityAddTraits(selected ? .isSelected : [])
        .keyboardFocusRing(focused, cornerRadius: CornerRadius.control)
    }
}

/// Monochrome menu button that avoids system-accent dropdown chrome.
public struct DropdownMenu<Content: View>: View {
    let title: String
    let active: Bool
    let truncates: Bool
    @ViewBuilder let content: () -> Content
    @Environment(\.palette) private var palette
    @Environment(\.paneHeaderControls) private var paneHeaderControls
    @Environment(\.interfaceDensity) private var density
    @State private var hovering = false

    public init(_ title: String, active: Bool = false, truncates: Bool = false, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.active = active
        self.truncates = truncates
        self.content = content
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        Menu {
            content()
        } label: {
            HStack(spacing: Spacing.xs) {
                Text(verbatim: title)
                    .lineLimit(1)
                Image(systemName: "chevron.down")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textTertiary)
            }
            .font(Typography.meta)
            .foregroundStyle(active || hovering ? palette.text : palette.textSecondary)
            .padding(.horizontal, Spacing.sm)
            .frame(height: paneHeaderControls ? HitTarget.paneControl : density.slipHeight)
            .background(active ? palette.selectionFill : (hovering ? palette.hoverFill : .clear))
            .clipShape(shape)
            .frame(minHeight: paneHeaderControls ? HitTarget.control : nil)
            .contentShape(shape)
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .fixedSize(horizontal: !truncates, vertical: true)
        .onHover { hovering = $0 }
    }
}

/// Inline segmented switch with a single crisp ring and bottom selection spine (e.g. `Chat │ TUI`).
public struct SegmentedSwitch<Option: Hashable>: View {
    public struct Item: Identifiable {
        public let value: Option
        public let title: String
        public var id: Option { value }

        public init(_ value: Option, _ title: String) {
            self.value = value
            self.title = title
        }
    }

    let items: [Item]
    let selection: Option
    let compact: Bool
    let select: (Option) -> Void
    @Environment(\.palette) private var palette
    @Environment(\.paneHeaderControls) private var paneHeaderControls
    @State private var hovered: Option?

    public init(items: [Item], selection: Option, compact: Bool = false, select: @escaping (Option) -> Void) {
        self.items = items
        self.selection = selection
        self.compact = compact
        self.select = select
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        let height = paneHeaderControls ? HitTarget.paneControl : (compact ? 18 : 22)
        HStack(spacing: 0) {
            ForEach(items) { item in
                let isSelected = item.value == selection
                Button { select(item.value) } label: {
                    Text(verbatim: item.title)
                        .font(Typography.meta)
                        .foregroundStyle(isSelected || hovered == item.value ? palette.text : palette.textSecondary)
                        .lineLimit(1)
                        .padding(.horizontal, compact ? Spacing.xs : Spacing.sm)
                        .frame(height: height)
                        .background(isSelected ? palette.selectionFill : (hovered == item.value ? palette.hoverFill : .clear))
                        .overlay(alignment: .bottom) {
                            if isSelected { Rectangle().fill(palette.selectionEdge).frame(height: Mark.spine) }
                        }
                        .contentShape(Rectangle().scale(x: 1, y: paneHeaderControls ? HitTarget.control / height : 1))
                }
                .buttonStyle(.plain)
                .onHover { hovering in hovered = hovering ? item.value : (hovered == item.value ? nil : hovered) }
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .overlay(shape.strokeBorder(palette.borderStrong, lineWidth: Mark.hairline))
        .keycapBase(palette.border)
        .clipShape(shape)
        .fixedSize()
    }
}

extension SegmentedSwitch.Item: Equatable {}
extension SegmentedSwitch.Item: Sendable where Option: Sendable {}

/// Single-line input styled with the design system's well and hairline border (never a stock bezel).
public struct InputField: View {
    let placeholder: String
    @Binding var text: String
    let leadingIcon: String?
    let trailingHint: String?
    let onSubmit: (() -> Void)?
    let focus: FocusState<Bool>.Binding?
    @Environment(\.palette) private var palette
    @FocusState private var isFocused: Bool

    public init(_ placeholder: String, text: Binding<String>, leadingIcon: String? = nil,
                trailingHint: String? = nil, focus: FocusState<Bool>.Binding? = nil,
                onSubmit: (() -> Void)? = nil) {
        self.placeholder = placeholder
        self._text = text
        self.leadingIcon = leadingIcon
        self.trailingHint = trailingHint
        self.focus = focus
        self.onSubmit = onSubmit
    }

    public var body: some View {
        HStack(spacing: Spacing.xs) {
            if let leadingIcon {
                Image(systemName: leadingIcon)
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .accessibilityHidden(true)
            }
            TextField(placeholder, text: $text)
                .textFieldStyle(.plain)
                .font(Typography.text)
                .foregroundStyle(palette.text)
                .focused(focus ?? $isFocused)
                .onSubmit { onSubmit?() }
            if let trailingHint, text.isEmpty { Keycap(trailingHint) }
        }
        .modifier(InputWell(focused: focus?.wrappedValue ?? isFocused))
    }

    public static func trigger(_ title: String, leadingIcon: String, shortcut: String,
                               action: @escaping () -> Void) -> some View {
        InputTrigger(title: title, leadingIcon: leadingIcon, shortcut: shortcut, action: action)
    }
}

private struct InputTrigger: View {
    let title: String
    let leadingIcon: String
    let shortcut: String
    let action: () -> Void
    @Environment(\.palette) private var palette
    @FocusState private var focused: Bool

    var body: some View {
        Button(action: action) {
            HStack(spacing: Spacing.xs) {
                Image(systemName: leadingIcon).accessibilityHidden(true)
                Text(verbatim: title)
                Spacer(minLength: 0)
                Keycap(shortcut)
            }
            .font(Typography.meta)
            .foregroundStyle(palette.textSecondary)
            .modifier(InputWell(focused: focused))
        }
        .buttonStyle(.plain)
        .focused($focused)
        .help("\(title) (\(shortcut))")
    }
}

private struct InputWell: ViewModifier {
    let focused: Bool
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        content
            .padding(.horizontal, Spacing.sm)
            .frame(height: density.controlHeight)
            .background(palette.codeWell, in: shape)
            .overlay { shape.strokeBorder(focused ? palette.keyboardFocus : palette.border, lineWidth: Mark.hairline) }
            .contentShape(shape)
    }
}

/// Unified sidebar list row: selection is a rounded fill and crisp ink, never an edge bar.
public struct SidebarRow<Leading: View, Trailing: View, Actions: View>: View {
    let title: String
    let subtitle: String?
    let selected: Bool
    let indent: CGFloat
    let action: () -> Void
    @ViewBuilder let leading: () -> Leading
    @ViewBuilder let trailing: () -> Trailing
    @ViewBuilder let actions: () -> Actions
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var hovering = false

    public init(
        title: String,
        subtitle: String? = nil,
        selected: Bool = false,
        indent: CGFloat = 0,
        action: @escaping () -> Void,
        @ViewBuilder leading: @escaping () -> Leading = { EmptyView() },
        @ViewBuilder trailing: @escaping () -> Trailing = { EmptyView() },
        @ViewBuilder actions: @escaping () -> Actions = { EmptyView() }
    ) {
        self.title = title
        self.subtitle = subtitle
        self.selected = selected
        self.indent = indent
        self.action = action
        self.leading = leading
        self.trailing = trailing
        self.actions = actions
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.row)
        HStack(spacing: 0) {
            Button(action: action) {
                HStack(spacing: Spacing.xs) {
                    leading()
                    VStack(alignment: .leading, spacing: 0) {
                        Text(verbatim: title)
                            .font(Typography.text)
                            .foregroundStyle(palette.text)
                            .lineLimit(1)
                        if let subtitle, !subtitle.isEmpty {
                            Text(verbatim: subtitle)
                                .font(Typography.meta)
                                .foregroundStyle(palette.textSecondary)
                                .lineLimit(1)
                        }
                    }
                    Spacer(minLength: 0)
                    trailing()
                }
                .padding(.leading, Spacing.sm + indent)
                .padding(.trailing, Spacing.sm)
                .frame(minHeight: density.rowHeight)
                .padding(.vertical, subtitle == nil ? 0 : Spacing.xs)
                .contentShape(shape)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(title, isEnabled: subtitle != nil)
            .accessibilityValue(subtitle ?? "", isEnabled: subtitle != nil)
            .accessibilityAddTraits(selected ? .isSelected : [])
            actions()
        }
        .background(selected ? palette.selectionFill : (hovering ? palette.hoverFill : .clear))
        .clipShape(shape)
        .contentShape(shape)
        .onHover { hovering = $0 }
    }
}

/// Quiet section heading inside detail, companion, and review views.
public struct SectionHeading: View {
    let title: String
    let detail: String?
    @Environment(\.palette) private var palette

    public init(_ title: String, detail: String? = nil) {
        self.title = title
        self.detail = detail
    }

    public var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
            Text(verbatim: title)
                .font(Typography.textStrong)
                .foregroundStyle(palette.text)
            if let detail, !detail.isEmpty {
                Text(verbatim: detail)
                    .font(Typography.meta)
                    .monospacedDigit()
                    .foregroundStyle(palette.textTertiary)
            }
            Spacer(minLength: 0)
        }
    }
}
