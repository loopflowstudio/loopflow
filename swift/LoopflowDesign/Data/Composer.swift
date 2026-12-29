import SwiftUI

/// Shared surface for a pane's docked input and delivery controls.
public struct Composer<Content: View>: View {
    let focused: Bool
    let content: Content
    @Environment(\.ground) private var ground
    @Environment(\.palette) private var palette

    public init(focused: Bool = true, @ViewBuilder content: () -> Content) {
        self.focused = focused
        self.content = content()
    }

    public var body: some View {
        let well = palette.definition.codeWell
        content
            .environment(\.ground, focused ? well.over(ground) : ground)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(focused ? well.color : .clear)
            .overlay(alignment: .top) {
                if focused { palette.stageEdge.frame(height: Mark.hairline).allowsHitTesting(false) }
            }
    }
}
