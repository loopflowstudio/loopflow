import SwiftUI

/// TextKit drops run backgrounds inside a selection. Keep them on a
/// non-selectable copy with the same fonts and line breaks as the ink.
public struct HighlightedText: View {
    private var ink: AttributedString
    private var wash: AttributedString?

    public init(_ text: AttributedString) {
        ink = text
        guard text.runs.contains(where: { $0.backgroundColor != nil }) else { return }

        ink.backgroundColor = nil

        var background = text
        background.foregroundColor = .clear
        // Linked text extends its backgrounds into the line spacing.
        background.link = nil
        background.underlineStyle = nil
        background.strikethroughStyle = nil
        wash = background
    }

    public var body: some View {
        Text(ink)
            .background(alignment: .topLeading) {
                if let wash {
                    Text(wash)
                        .textSelection(.disabled)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
    }
}
