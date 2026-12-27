import SwiftUI

/// Both slots are part of the primary button. Put independent controls in RowChrome instead.
public struct RowLabel<Leading: View, Trailing: View>: View {
    let title: String
    let subtitle: String?
    let leading: Leading
    let trailing: Trailing
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    public init(_ title: String, subtitle: String? = nil,
                @ViewBuilder leading: () -> Leading = { EmptyView() },
                @ViewBuilder trailing: () -> Trailing = { EmptyView() }) {
        self.title = title
        self.subtitle = subtitle.flatMap { $0.isEmpty ? nil : $0 }
        self.leading = leading()
        self.trailing = trailing()
    }

    public var body: some View {
        HStack(spacing: Spacing.xs) {
            leading
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: title)
                    .font(Typography.text)
                    .foregroundStyle(palette.text)
                    .lineLimit(1)
                if let subtitle {
                    Text(verbatim: subtitle)
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 0)
            trailing
        }
        .padding(.horizontal, Spacing.xs)
        .frame(minHeight: density.rowHeight)
        .padding(.vertical, subtitle == nil ? 0 : Spacing.xs)
        .accessibilityElement(children: subtitle == nil ? .combine : .ignore)
        .accessibilityLabel(title, isEnabled: subtitle != nil)
        .accessibilityValue(subtitle ?? "", isEnabled: subtitle != nil)
    }
}
