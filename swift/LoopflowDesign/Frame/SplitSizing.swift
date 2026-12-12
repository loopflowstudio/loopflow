import CoreGraphics

public struct SplitSizing {
    public static let goldenRatio = 0.618
    private static let minimumWidth: CGFloat = 240

    public let extent: CGFloat
    public var divider: CGFloat { min(Spacing.gutter, max(0, extent)) }

    public init(extent: CGFloat) { self.extent = extent }

    public func constrain(_ ratio: Double) -> Double {
        guard extent > 0 else { return 0.5 }
        let lower = min(0.5, (Self.minimumWidth + divider / 2) / extent)
        return min(max(ratio, lower), 1 - lower)
    }

    public func leadingWidth(at displayedRatio: Double) -> CGFloat {
        max(0, extent * displayedRatio - divider / 2)
    }

    func snapTarget(for ratio: Double) -> Double? {
        [1 - Self.goldenRatio, Self.goldenRatio].first { target in
            abs(ratio - target) * extent <= 10 && abs(constrain(target) - target) < 0.000001
        }
    }
}
