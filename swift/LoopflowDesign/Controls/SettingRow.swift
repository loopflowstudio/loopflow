import SwiftUI

/// A setting's label and control, with room for provenance or recovery below.
public struct SettingRow<Control: View, Details: View>: View {
    let title: String
    let description: String?
    let control: Control
    let details: Details
    @Environment(\.palette) private var palette

    public init(_ title: String, description: String? = nil, @ViewBuilder control: () -> Control,
                @ViewBuilder details: () -> Details) {
        self.title = title
        self.description = description
        self.control = control()
        self.details = details()
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    Text(verbatim: title).font(Typography.text).foregroundStyle(palette.text)
                    if let description {
                        Text(verbatim: description).font(Typography.meta).foregroundStyle(palette.textSecondary)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: Spacing.xs)
                control
            }
            .frame(minHeight: HitTarget.control)
            details
        }
    }
}

public extension SettingRow where Details == EmptyView {
    init(_ title: String, description: String? = nil, @ViewBuilder control: () -> Control) {
        self.init(title, description: description, control: control) { EmptyView() }
    }
}

public struct LoopflowToggleStyle: ToggleStyle {
    @Environment(\.palette) private var palette
    @Environment(\.isEnabled) private var enabled
    @Environment(\.labelsVisibility) private var labelsVisibility
    @FocusState private var focused: Bool

    public init() {}

    public func makeBody(configuration: Configuration) -> some View {
        Button { configuration.isOn.toggle() } label: {
            HStack(spacing: Spacing.xs) {
                if labelsVisibility != .hidden {
                    configuration.label
                        .font(Typography.text)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                let track = RoundedRectangle(cornerRadius: CornerRadius.control)
                track.fill(configuration.isOn ? palette.selectionFill : palette.codeWell)
                    .overlay { track.strokeBorder(palette.borderStrong, lineWidth: Mark.hairline) }
                    .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                        RoundedRectangle(cornerRadius: CornerRadius.row)
                            .fill(configuration.isOn ? palette.text : palette.textSecondary)
                            .frame(width: 10, height: 10)
                            .padding(.horizontal, Spacing.xxs)
                    }
                    .frame(width: 28, height: 14)
                    .frame(minHeight: HitTarget.control)
                    .keyboardFocusRing(focused, cornerRadius: CornerRadius.control)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focused($focused)
        .foregroundStyle(palette.text)
        .opacity(enabled ? 1 : 0.5)
        .accessibilityRepresentation {
            Toggle(isOn: configuration.$isOn) { configuration.label }
                .toggleStyle(.switch)
        }
    }
}
