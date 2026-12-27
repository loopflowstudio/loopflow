import SwiftUI

public struct BorderedSurface: ViewModifier {
    @Environment(\.palette) private var palette

    public init() {}

    public func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.pane)
        content
            .background(palette.surface, in: shape)
            .overlay { shape.stroke(palette.border, lineWidth: Mark.hairline).allowsHitTesting(false) }
    }
}
