import SwiftUI

public struct WorkSummaryRow<Status: View>: View {
    let title: String
    let facts: [MetaLine.Fact]
    let status: Status
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    public init(_ title: String, facts: [MetaLine.Fact], @ViewBuilder status: () -> Status) {
        self.title = title
        self.facts = facts
        self.status = status()
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Spacing.sm) {
                status
                Text(verbatim: title)
                    .font(Typography.textStrong)
                    .foregroundStyle(palette.text)
                    .lineLimit(1)
            }
            if !facts.isEmpty {
                MetaLine(facts).padding(.leading, Spacing.lg)
            }
        }
        .padding(.leading, Spacing.sm)
        .padding(.vertical, density == .compact ? Spacing.xs : Spacing.sm)
    }
}

public struct SidebarSeparator: View {
    let inset: Bool
    @Environment(\.palette) private var palette

    public init(inset: Bool) { self.inset = inset }

    public var body: some View {
        palette.border.frame(height: Mark.hairline)
            .padding(.leading, inset ? Spacing.xs + Spacing.sm + Spacing.lg : 0)
    }
}
