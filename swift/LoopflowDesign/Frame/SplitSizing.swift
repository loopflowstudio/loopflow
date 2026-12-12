import CoreGraphics

/// Divider orientation. A vertical divider places the second pane to the right.
public enum SplitAxis: Sendable, Equatable {
    case horizontal
    case vertical
}

public struct SplitSizing {
    public static let goldenRatio = 0.618

    public let extent: CGFloat
    let firstMinimum: CGFloat
    let secondMinimum: CGFloat
    public var divider: CGFloat { min(Spacing.gutter, max(0, extent)) }

    public init(extent: CGFloat, firstMinimum: CGFloat, secondMinimum: CGFloat) {
        self.extent = extent
        self.firstMinimum = firstMinimum
        self.secondMinimum = secondMinimum
    }

    public func constrain(_ ratio: Double) -> Double {
        guard extent > 0 else { return 0.5 }
        let available = max(0, extent - divider)
        let scale = min(1, available / max(1, firstMinimum + secondMinimum))
        let lower = (firstMinimum * scale + divider / 2) / extent
        let upper = 1 - (secondMinimum * scale + divider / 2) / extent
        return min(max(ratio, lower), max(lower, upper))
    }

    public func snapped(_ ratio: Double) -> Double {
        let bounded = constrain(ratio)
        return snapTarget(for: bounded) ?? bounded
    }

    func snapTarget(for ratio: Double) -> Double? {
        [1 - Self.goldenRatio, Self.goldenRatio].first { target in
            abs(ratio - target) * extent <= 10 && abs(constrain(target) - target) < 0.000001
        }
    }
}
