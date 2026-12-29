import LoopflowDesign
import SwiftUI

/// A plain List pins section headers. Keep the heading in the scrolling rows.
struct MobileListHeading: View {
    let title: String
    let detail: String?
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            MetaText(title)
            if let detail { MetaText(detail) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
        .listRowSeparator(.hidden)
        .listRowBackground(palette.stage)
    }
}

struct MobileListSearch: ViewModifier {
    let prompt: String
    @Binding var text: String
    @Environment(\.ground) private var ground

    func body(content: Content) -> some View {
        content
            .safeAreaInset(edge: .top, spacing: 0) {
                InputField.search(prompt, text: $text)
                    .padding(.horizontal, Spacing.lg)
                    .padding(.vertical, Spacing.sm)
                    .background(ground.color)
            }
            .scrollDismissesKeyboard(.interactively)
    }
}
