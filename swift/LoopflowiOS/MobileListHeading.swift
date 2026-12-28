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

struct MobileListSearch: ViewModifier {
    let prompt: String
    @Binding var text: String
    var ground: KeyPath<PaletteDefinition, ThemeRGB> = \.stage
    @Environment(\.palette) private var palette

    func body(content: Content) -> some View {
        content
            .safeAreaInset(edge: .top, spacing: 0) {
                InputField.search(prompt, text: $text, on: ground)
                    .padding(.horizontal, Spacing.lg)
                    .padding(.vertical, Spacing.sm)
                    .background(palette.definition[keyPath: ground].color)
            }
            .scrollDismissesKeyboard(.interactively)
    }
}
