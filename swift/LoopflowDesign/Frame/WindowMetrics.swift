import SwiftUI

public struct WindowMetrics: Equatable, Sendable {
    public let topInset: CGFloat
    public let leadingControlsMaxX: CGFloat
    public let bottomTrailingCornerRadius: CGFloat
    public let isMergedTitleBar: Bool

    public static let unattached = Self(topInset: 32, leadingControlsMaxX: 0,
        bottomTrailingCornerRadius: 16, isMergedTitleBar: false)

    public init(topInset: CGFloat, leadingControlsMaxX: CGFloat,
                bottomTrailingCornerRadius: CGFloat, isMergedTitleBar: Bool) {
        self.topInset = topInset
        self.leadingControlsMaxX = leadingControlsMaxX
        self.bottomTrailingCornerRadius = bottomTrailingCornerRadius
        self.isMergedTitleBar = isMergedTitleBar
    }
}

public extension EnvironmentValues {
    @Entry var windowMetrics = WindowMetrics.unattached
}
