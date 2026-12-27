import SwiftUI

struct MonogramTile: View {
    let letter: String
    @Environment(\.palette) private var palette

    init(_ title: String) { letter = title.prefix(1).uppercased() }

    var body: some View {
        Text(verbatim: letter)
            .font(Typography.meta.bold())
            .foregroundStyle(palette.text)
            .frame(width: 18, height: 18)
            .background(palette.surfaceElement, in: RoundedRectangle(cornerRadius: CornerRadius.control))
            .accessibilityHidden(true)
    }
}
