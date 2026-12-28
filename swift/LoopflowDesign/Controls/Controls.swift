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

public extension View {
    /// Scope the tint to the input so nearby buttons keep their action color.
    func textSelectionTint(on ground: KeyPath<PaletteDefinition, ThemeRGB>) -> some View {
        modifier(TextSelectionTint(ground: ground, style: .bare))
    }
}

private struct TextSelectionTint: ViewModifier {
    let ground: KeyPath<PaletteDefinition, ThemeRGB>
    let style: InputField.Style
    @Environment(\.palette) private var palette

    func body(content: Content) -> some View {
        #if os(iOS)
        let colors = palette.definition
        let base = colors[keyPath: ground]
        content.tint(colors.textSelectionTint(on: style == .well ? colors.well(on: base) : base).color)
        #else
        content
        #endif
    }
}

public struct InputField: View {
    public enum Lines: Equatable, Sendable {
        case one
        case growing(ClosedRange<Int>)
        case editor
    }

    public enum Style: Sendable {
        case well
        case bare
    }

    private enum Role { case plain, search, code }

    let placeholder: String
    @Binding var text: String
    let lines: Lines
    let style: Style
    let ground: KeyPath<PaletteDefinition, ThemeRGB>
    let onSubmit: (() -> Void)?
    let focus: FocusState<Bool>.Binding?
    private var role: Role = .plain
    @Environment(\.palette) private var palette
    @FocusState private var isFocused: Bool

    /// Name the ground behind the field, before the well's translucent fill.
    /// For an editor, the placeholder serves as its accessibility label.
    public init(_ placeholder: String, text: Binding<String>, lines: Lines = .one, style: Style = .well,
                on ground: KeyPath<PaletteDefinition, ThemeRGB> = \.stage,
                focus: FocusState<Bool>.Binding? = nil, onSubmit: (() -> Void)? = nil) {
        self.placeholder = placeholder
        self._text = text
        self.lines = lines
        self.style = style
        self.ground = ground
        self.focus = focus
        self.onSubmit = onSubmit
    }

    public var body: some View {
        switch style {
        case .bare:
            if let focus {
                input.focused(focus)
            } else {
                input
            }
        case .well:
            let focus = focus ?? $isFocused
            HStack(spacing: Spacing.xs) {
                if role == .search {
                    Image(systemName: "magnifyingglass")
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                        .accessibilityHidden(true)
                }
                input
                    .font(role == .code ? Typography.mono : Typography.text)
                    .foregroundStyle(palette.text)
                    .focused(focus)
                if role == .search && !text.isEmpty {
                    RexIconButton("xmark.circle.fill", "Clear") { text = "" }
                }
            }
            .modifier(InputWell(focused: focus.wrappedValue, multiline: lines != .one))
        }
    }

    @ViewBuilder private var input: some View {
        let field = control.modifier(TextSelectionTint(ground: ground, style: style))
        if let onSubmit, lines != .editor {
            field.onSubmit(onSubmit)
        } else {
            field
        }
    }

    @ViewBuilder private var control: some View {
        let prompt = Text(verbatim: placeholder).foregroundStyle(palette.textSecondary)
        switch lines {
        case .one:
            TextField(placeholder, text: $text, prompt: prompt).textFieldStyle(.plain)
        case .growing(let range):
            TextField(placeholder, text: $text, prompt: prompt, axis: .vertical)
                .textFieldStyle(.plain)
                .lineLimit(range)
        case .editor:
            TextEditor(text: $text)
                .scrollContentBackground(.hidden)
                .accessibilityLabel(placeholder, isEnabled: !placeholder.isEmpty)
        }
    }

    public static func search(_ prompt: String, text: Binding<String>,
                              on ground: KeyPath<PaletteDefinition, ThemeRGB> = \.stage,
                              focus: FocusState<Bool>.Binding? = nil, onSubmit: (() -> Void)? = nil) -> some View {
        var field = InputField(prompt, text: text, on: ground, focus: focus, onSubmit: onSubmit)
        field.role = .search
        #if os(iOS)
        return field.textInputAutocapitalization(.never).autocorrectionDisabled().submitLabel(.search)
        #else
        return field
        #endif
    }

    /// A monospaced editor with spelling correction off for structured text such as YAML.
    public static func code(_ label: String, text: Binding<String>,
                            on ground: KeyPath<PaletteDefinition, ThemeRGB> = \.stage) -> some View {
        var field = InputField(label, text: text, lines: .editor, on: ground)
        field.role = .code
        return field.autocorrectionDisabled()
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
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
    var multiline = false
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        let height = max(density.controlHeight, HitTarget.control)
        let flexible = multiline || height > density.controlHeight
        content
            .padding(.horizontal, Spacing.sm)
            .padding(.vertical, flexible ? Spacing.xs : 0)
            .frame(minHeight: height, maxHeight: flexible ? nil : height)
            .background(palette.codeWell, in: shape)
            .overlay { shape.strokeBorder(focused ? palette.keyboardFocus : palette.border, lineWidth: Mark.hairline) }
            .contentShape(shape)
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
