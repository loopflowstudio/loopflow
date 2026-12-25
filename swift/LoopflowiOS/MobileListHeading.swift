import LoopflowDesign
import SwiftUI

/// A plain List pins section headers. Keep the heading in the scrolling rows.
struct MobileListHeading: View {
    let title: String
    @Environment(\.palette) private var palette

    var body: some View {
        MetaText(title)
            .accessibilityAddTraits(.isHeader)
            .listRowSeparator(.hidden)
            .listRowBackground(palette.stage)
    }
}
