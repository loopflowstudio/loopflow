import SwiftUI

public struct Pane<Content: View>: View {
    public static var inset: CGFloat { CornerRadius.pane }

    private let isFocused: Bool
    private let content: Content
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.paneWindowVisible) private var windowVisible

    public init(isFocused: Bool, @ViewBuilder content: () -> Content) {
        self.isFocused = isFocused
        self.content = content()
    }

    public var body: some View {
        Group {
            if #available(macOS 26, iOS 26, *) {
                let seam = Edge.Corner.Style.fixed(CornerRadius.pane)
                let outer = Edge.Corner.Style.concentric(minimum: seam)
                sheet(ConcentricRectangle(uniformTopCorners: seam, uniformBottomCorners: outer))
            } else {
                sheet(RoundedRectangle(cornerRadius: CornerRadius.pane))
            }
        }
        .frameAnchor(.stage)
    }

    private func sheet(_ shape: some Shape) -> some View {
        let animation = DesignAnimation.standard(reduceMotion || !windowVisible)
        return content
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background {
                shape.fill(isFocused ? palette.stage : palette.stageUnfocused)
                    .animation(animation, value: isFocused)
            }
            .overlay {
                shape.stroke(isFocused ? palette.paneFocusedBorder : palette.border, lineWidth: 2 * Mark.hairline)
                    .animation(animation, value: isFocused)
                    .allowsHitTesting(false)
            }
            .clipShape(shape)
    }
}

public extension EnvironmentValues {
    @Entry var paneWindowVisible = true
}
