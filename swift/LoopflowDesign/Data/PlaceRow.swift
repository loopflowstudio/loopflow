import SwiftUI

public struct PlaceRow: View {
    let title: String
    let facts: [MetaLine.Fact]
    @Environment(\.palette) private var palette

    public init(_ title: String, facts: [MetaLine.Fact]) {
        self.title = title
        self.facts = facts
    }

    public var body: some View {
        HStack(alignment: .top, spacing: Spacing.sm) {
            MonogramTile(title.prefix(1).uppercased())
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: title)
                    .serif(.place)
                    .foregroundStyle(palette.text)
                    .lineLimit(1)
                MetaLine(facts)
            }
        }
        .padding(.leading, Spacing.xs)
        .padding(.vertical, Spacing.paneInset)
    }
}
