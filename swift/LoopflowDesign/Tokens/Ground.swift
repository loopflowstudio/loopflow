import SwiftUI

extension EnvironmentValues {
    @Entry fileprivate var paintedGround: ThemeRGB?

    /// The opaque color underneath the content, including any intervening wells.
    public internal(set) var ground: ThemeRGB {
        get { paintedGround ?? palette.definition.stage }
        set { paintedGround = newValue }
    }
}

public extension View {
    /// A nil token leaves the surface clear and inherits the enclosing ground.
    func ground(_ token: KeyPath<PaletteDefinition, ThemeRGB>?) -> some View {
        modifier(SurfaceGround<Rectangle>(token: token, shape: nil))
    }

    func ground(_ token: KeyPath<PaletteDefinition, ThemeRGB>?, in shape: some Shape) -> some View {
        modifier(SurfaceGround(token: token, shape: shape))
    }

    /// Paint the list's ground across the row, optionally overriding it for the row and its content.
    func listRowGround(_ token: KeyPath<PaletteDefinition, ThemeRGB>? = nil) -> some View {
        modifier(ListRowGround(token: token))
    }

    func codeWell(in shape: some Shape = RoundedRectangle(cornerRadius: CornerRadius.row)) -> some View {
        modifier(CodeWell(shape: shape))
    }

    // Keep content mounted across toggles and leave the stage fallback palette-relative.
    fileprivate func publishingGround(_ ground: ThemeRGB?) -> some View {
        transformEnvironment(\.paintedGround) { inherited in
            if let ground { inherited = ground }
        }
    }
}

private struct SurfaceGround<S: Shape>: ViewModifier {
    let token: KeyPath<PaletteDefinition, ThemeRGB>?
    let shape: S?
    @Environment(\.palette) private var palette

    func body(content: Content) -> some View {
        let ground = token.map { palette.definition[keyPath: $0] }
        let fill = ground?.color ?? .clear
        let surface = content.publishingGround(ground)
        if let shape {
            surface.background(fill, in: shape)
        } else {
            // Preserve the default safe-area extension of an unshaped background.
            surface.background(fill)
        }
    }
}

private struct ListRowGround: ViewModifier {
    let token: KeyPath<PaletteDefinition, ThemeRGB>?
    @Environment(\.palette) private var palette
    @Environment(\.ground) private var ground

    func body(content: Content) -> some View {
        let row = token.map { palette.definition[keyPath: $0] }
        content.publishingGround(row)
            .listRowBackground((row ?? ground).color)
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
