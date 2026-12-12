import SwiftUI

public struct WindowMetrics: Equatable, Sendable {
    public let topInset: CGFloat
    public let leadingControlsMaxX: CGFloat
    public let bottomTrailingCornerRadius: CGFloat
    public let isMergedTitleBar: Bool

    public static let unattached = Self(topInset: 32, leadingControlsMaxX: 0,
        bottomTrailingCornerRadius: 16, isMergedTitleBar: false)

    public static let detachedFixture = Self(topInset: 32, leadingControlsMaxX: 69,
        bottomTrailingCornerRadius: 16, isMergedTitleBar: true)
}

public extension EnvironmentValues {
    @Entry var windowMetrics = WindowMetrics.unattached
}
