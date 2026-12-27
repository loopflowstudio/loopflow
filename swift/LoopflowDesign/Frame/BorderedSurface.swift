import SwiftUI

public struct BorderedSurface: ViewModifier {
    @Environment(\.palette) private var palette

    private let selected: Bool

    public init(selected: Bool = false) {
        self.selected = selected
    }

    public func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.pane)
        content
            .background(selected ? palette.selectionFill : .clear, in: shape)
            .background(palette.surface, in: shape)
            .overlay { shape.stroke(palette.border, lineWidth: Mark.hairline).allowsHitTesting(false) }
    }
}
