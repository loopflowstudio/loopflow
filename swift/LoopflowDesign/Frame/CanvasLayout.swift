import CoreGraphics

/// Only the frames change when a pane is parked. Session slots are relative to
/// the current pair, never the identity used to mount a native view.
public struct CanvasLayout {
    public enum Slot: Hashable, Sendable { case conversation, beside, companion, shell }
    public enum Seam: Hashable { case primary, sessions, shell }

    public struct Divider {
        public let sizing: SplitSizing
        public let ratio: Double
        public let frame: CGRect
    }

    public static let splitWidth: CGFloat = 840
    public private(set) var frames: [Slot: CGRect] = [:]
    public private(set) var dividers: [Seam: Divider] = [:]
    public let narrow: Bool
    public private(set) var canOpenBeside = false

    public init(size: CGSize, density: InterfaceDensity, focused: Slot, zoomed: Bool,
                sessionCount: Int, primarySplitRatio: Double?, sessionSplitRatio: Double,
                shellHeightRatio: Double?) {
        let bounds = CGRect(origin: .zero, size: size)
        narrow = size.width < Self.splitWidth
        if narrow || zoomed {
            frames[focused] = bounds
            return
        }

        var top = bounds
        if let shellHeightRatio {
            let sizing = SplitSizing(extent: size.height, minimum: 160)
            let ratio = sizing.constrain(1 - shellHeightRatio)
            top.size.height = sizing.leadingWidth(at: ratio)
            let seam = CGRect(x: 0, y: top.maxY, width: size.width, height: sizing.divider)
            dividers[.shell] = Divider(sizing: sizing, ratio: ratio, frame: seam)
            frames[.shell] = CGRect(x: 0, y: seam.maxY, width: size.width, height: size.height - seam.maxY)
        }
        guard sessionCount > 0 else {
            frames[.companion] = top
            return
        }

        let measure = InterfaceDensity.columnMax + 2 * density.columnInset
        let target = min(0.62, measure / size.width)
        let sizing = SplitSizing(extent: size.width, snaps: [target, 0.5])
        let ratio = sizing.constrain(primarySplitRatio ?? target)
        let groupWidth = sizing.leadingWidth(at: ratio)
        let seam = CGRect(x: groupWidth, y: 0, width: sizing.divider, height: top.height)
        dividers[.primary] = Divider(sizing: sizing, ratio: ratio, frame: seam)
        frames[.companion] = CGRect(x: seam.maxX, y: 0, width: size.width - seam.maxX, height: top.height)

        let sessions = SplitSizing(extent: groupWidth)
        canOpenBeside = sessions.fitsBoth
        if sessionCount == 2 && canOpenBeside {
            let split = sessions.constrain(sessionSplitRatio)
            let width = sessions.leadingWidth(at: split)
            let inner = CGRect(x: width, y: 0, width: sessions.divider, height: top.height)
            dividers[.sessions] = Divider(sizing: sessions, ratio: split, frame: inner)
            frames[.conversation] = CGRect(x: 0, y: 0, width: width, height: top.height)
            frames[.beside] = CGRect(x: inner.maxX, y: 0, width: groupWidth - inner.maxX, height: top.height)
        } else {
            frames[.conversation] = CGRect(x: 0, y: 0, width: groupWidth, height: top.height)
        }
    }
}
