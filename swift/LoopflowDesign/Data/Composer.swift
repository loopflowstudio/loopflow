import SwiftUI

/// Shared surface for a pane's docked input and delivery controls.
public struct Composer<Content: View>: View {
    let focused: Bool
    let content: Content
    @Environment(\.palette) private var palette

    public init(focused: Bool = true, @ViewBuilder content: () -> Content) {
        self.focused = focused
        self.content = content()
    }

    public var body: some View {
        content
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(focused ? palette.commandBarBase : .clear)
            .overlay(alignment: .top) {
                if focused { palette.stageEdge.frame(height: Mark.hairline).allowsHitTesting(false) }
            }
    }
}
