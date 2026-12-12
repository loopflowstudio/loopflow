import Observation
import SwiftUI

/// Only the revealed leaves read this flag. The region reporting pointer
/// changes can retain its content and layout.
@MainActor
@Observable
public final class HoverFlag {
    public var isHovered = false

    public init() {}
}

public extension View {
    @MainActor func hoverSource(_ flag: HoverFlag) -> some View {
        onHover { inside in if flag.isHovered != inside { flag.isHovered = inside } }
    }
}

/// Keep the slot in layout while hiding it from hits and accessibility.
public struct HoverRevealed<Content: View>: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private let isShown: () -> Bool
    private let animate: Bool
    private let content: Content

    public init(flag: HoverFlag, whileHovered: Bool = true, @ViewBuilder content: () -> Content) {
        self.init(when: { flag.isHovered == whileHovered }, animate: true, content: content)
    }

    public init(when isShown: @escaping () -> Bool, animate: Bool = false, @ViewBuilder content: () -> Content) {
        self.isShown = isShown
        self.animate = animate
        self.content = content()
    }

    public var body: some View {
        let shown = isShown()
        content.opacity(shown ? 1 : 0)
            .animation(DesignAnimation.fast(reduceMotion || !animate), value: shown)
            .allowsHitTesting(shown)
            .accessibilityHidden(!shown)
    }
}
