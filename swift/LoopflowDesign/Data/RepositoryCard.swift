import SwiftUI

public struct RepositoryCard: View {
    private let title: String
    private let status: [MetaLine.Fact]
    private let total: String
    private let bars: [UsageButterfly.Bar?]
    private let highlighted: Bool
    private let action: () -> Void
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var hovered = false
    @FocusState private var focused: Bool

    public init(title: String, status: [MetaLine.Fact], total: String,
                bars: [UsageButterfly.Bar?], highlighted: Bool = false, action: @escaping () -> Void) {
        self.title = title
        self.status = status
        self.total = total
        self.bars = bars
        self.highlighted = highlighted
        self.action = action
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.pane)
        Button(action: action) {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                    Text(verbatim: title)
                        .font(Typography.textStrong)
                        .foregroundStyle(palette.text)
                        .lineLimit(1)
                    Spacer(minLength: 0)
                    Text(verbatim: total)
                        .metadataStyle(palette)
                        .fixedSize()
                }
                if !status.isEmpty { MetaLine(status) }
                if !bars.isEmpty {
                    UsageButterfly(bars: bars, compact: true, label: total)
                        .accessibilityHidden(true)
                        .padding(.top, Spacing.xs)
                }
            }
            .monospacedDigit()
            .padding(density.textInset)
            .background(hovered ? palette.surfaceMuted : palette.stage, in: shape)
            .overlay(shape.strokeBorder(focused || highlighted ? palette.borderActive : palette.border, lineWidth: Mark.hairline))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .focused($focused)
        .onHover { hovered = $0 }
    }
}
