import CoreGraphics

public struct SplitSizing {
    private let minimum: CGFloat
    private let snaps: [Double]
    var fitsBoth: Bool { extent >= 2 * minimum + divider }

    public let extent: CGFloat
    public var divider: CGFloat { min(Spacing.gutter, max(0, extent)) }

    public init(extent: CGFloat, minimum: CGFloat = 240, snaps: [Double] = [0.5]) {
        self.extent = extent
        self.minimum = minimum
        self.snaps = snaps
    }

    public func constrain(_ ratio: Double) -> Double {
        guard extent > 0 else { return 0.5 }
        let lower = min(0.5, (minimum + divider / 2) / extent)
        return min(max(ratio, lower), 1 - lower)
    }

    public func leadingWidth(at displayedRatio: Double) -> CGFloat {
        let edge = (extent * displayedRatio - divider / 2).rounded()
        return min(max(0, extent - divider), max(0, edge))
    }

    func snapTarget(for ratio: Double) -> Double? {
        snaps.first { target in
            abs(ratio - target) * extent <= 10 && abs(constrain(target) - target) < 0.000001
        }
    }
}
