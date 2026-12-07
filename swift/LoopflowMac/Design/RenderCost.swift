import Loopflow
import Observation
import SwiftUI

/// Dev builds only: Debug › Flash Re-renders tints each instrumented view with
/// a new color whenever its body runs, so a steady color means no re-render.
@MainActor
@Observable
final class RenderFlash {
    static let shared = RenderFlash()
    static let available = Bundle.main.bundleIdentifier?.hasSuffix(".dev") == true
    private static let key = "RenderFlash"

    private(set) var enabled = available && UserDefaults.standard.bool(forKey: key)

    func setEnabled(_ enabled: Bool) {
        self.enabled = Self.available && enabled
        UserDefaults.standard.set(self.enabled, forKey: Self.key)
    }
}

extension View {
    /// Call inside the body being measured: the tint is chosen when that body runs.
    @MainActor func renderFlash() -> some View {
        overlay {
            if RenderFlash.shared.enabled {
                Rectangle()
                    .fill(Color(hue: .random(in: 0...1), saturation: 0.9, brightness: 0.95).opacity(0.22))
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
        }
    }
}

extension AnyTransition {
    static func panelSlide(from edge: HorizontalEdge) -> AnyTransition {
        .offset(x: edge == .leading ? -Spacing.xxxl : Spacing.xxxl).combined(with: .opacity)
    }
}
