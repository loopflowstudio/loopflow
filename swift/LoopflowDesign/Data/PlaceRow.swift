import SwiftUI

public struct PlaceRow: View {
    let title: String
    let facts: [MetaLine.Fact]
    private let spark: UsageButterfly?
    @Environment(\.palette) private var palette

    public init(_ title: String, facts: [MetaLine.Fact], bars: [UsageButterfly.Bar?]) {
        self.title = title
        self.facts = facts
        let chart = UsageButterfly(bars: bars, size: .spark, label: "Token usage over the last 24 hours")
        spark = chart.peak > 0 ? chart : nil
    }

    public var body: some View {
        HStack(alignment: .top, spacing: Spacing.sm) {
            MonogramTile(title.prefix(1).uppercased())
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: Spacing.sm) {
                    Text(verbatim: title)
                        .serif(.place)
                        .foregroundStyle(palette.text)
                        .lineLimit(1)
                    if let spark {
                        Spacer(minLength: 0)
                        spark.frame(width: 64)
                    }
                }
                MetaLine(facts)
            }
        }
        .padding(.leading, Spacing.xs)
        .padding(.vertical, Spacing.paneInset)
    }
}
