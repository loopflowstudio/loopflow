import SwiftUI

extension EnvironmentValues {
    @Entry private var paintedGround: ThemeRGB?

    /// The opaque color underneath the content, including any intervening wells.
    public internal(set) var ground: ThemeRGB {
        get { paintedGround ?? palette.definition.stage }
        set { paintedGround = newValue }
    }
}

public extension View {
    func ground(_ token: KeyPath<PaletteDefinition, ThemeRGB>) -> some View {
        modifier(SurfaceGround<Rectangle>(token: token, shape: nil))
    }

    func ground(_ token: KeyPath<PaletteDefinition, ThemeRGB>, in shape: some Shape) -> some View {
        modifier(SurfaceGround(token: token, shape: shape))
    }

    func codeWell(in shape: some Shape = RoundedRectangle(cornerRadius: CornerRadius.row)) -> some View {
        modifier(CodeWell(shape: shape))
    }
}

private struct SurfaceGround<S: Shape>: ViewModifier {
    let token: KeyPath<PaletteDefinition, ThemeRGB>
    let shape: S?
    @Environment(\.palette) private var palette

    func body(content: Content) -> some View {
        let ground = palette.definition[keyPath: token]
        let surface = content.environment(\.ground, ground)
        if let shape {
            surface.background(ground.color, in: shape)
        } else {
            // Preserve the default safe-area extension of an unshaped background.
            surface.background(ground.color)
        }
    }
}

private struct CodeWell<S: Shape>: ViewModifier {
    let shape: S
    @Environment(\.ground) private var ground
    @Environment(\.palette) private var palette

    func body(content: Content) -> some View {
        let well = palette.definition.codeWell
        content
            .environment(\.ground, well.over(ground))
            .background(well.color, in: shape)
    }
}
