import SwiftUI

public struct MonogramTile: View {
    let letter: String
    @Environment(\.palette) private var palette

    public init(_ letter: String) { self.letter = letter }

    public var body: some View {
        Text(verbatim: letter)
            .font(Typography.meta.bold())
            .foregroundStyle(palette.text)
            .frame(width: 18, height: 18)
            .background(palette.surfaceElement, in: RoundedRectangle(cornerRadius: CornerRadius.control))
            .accessibilityHidden(true)
    }
}
