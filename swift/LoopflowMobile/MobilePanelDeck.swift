import Foundation

/// The resting panel and the position of the same track while a drag is underway.
public struct MobilePanelDeck: Equatable {
    public enum Panel: Int, CaseIterable, Equatable, Identifiable {
        case list = -1, chat = 0, checkout = 1
        public var id: Self { self }
    }

    public private(set) var resting: Panel = .list
    public private(set) var position: CGFloat = -1
    public private(set) var isDragging = false
    private var hasTask = false

    public init() {}

    public mutating func selectTask(hasConversation: Bool) {
        hasTask = true
        rest(on: hasConversation ? .chat : .checkout)
    }

    public mutating func clearTask() {
        hasTask = false
        rest(on: .list)
    }

    public mutating func rest(on panel: Panel) {
        resting = hasTask ? panel : .list
        position = CGFloat(resting.rawValue)
        isDragging = false
    }

    public mutating func step(_ direction: Int) {
        rest(on: Panel(rawValue: resting.rawValue + direction) ?? resting)
    }

    public func allowsHitTesting(_ panel: Panel) -> Bool {
        panel == resting && !isDragging
    }

    public func isVisible(_ panel: Panel) -> Bool {
        abs(CGFloat(panel.rawValue) - position) < 1
    }

    public static func isHorizontal(x: CGFloat, y: CGFloat) -> Bool {
        abs(x) > abs(y) * 1.35
    }

    public static func admitsSwipe(from panel: Panel, startX: CGFloat, width: CGFloat, x: CGFloat, y: CGFloat) -> Bool {
        guard isHorizontal(x: x, y: y) else { return false }
        switch panel {
        case .list: return x < 0 && startX >= width - 24
        case .chat: return true
        case .checkout: return x > 0
        }
    }

    /// Positive finger travel reveals panels to the left. Integrate each delta
    /// at its current width so a viewport change never re-scales prior travel.
    public mutating func drag(deltaX: CGFloat, width: CGFloat) {
        guard hasTask, width > 0 else { return }
        isDragging = true
        position = min(1, max(-1, position - deltaX / width))
    }

    public mutating func endDrag(predictedRemainingX: CGFloat, width: CGFloat) {
        guard isDragging, width > 0 else { rest(on: resting); return }
        let origin = CGFloat(resting.rawValue)
        let landing = position - predictedRemainingX / width
        let travel = landing - origin
        guard abs(travel) >= 0.35 else { rest(on: resting); return }
        // One gesture advances at most one panel.
        step(travel > 0 ? 1 : -1)
    }
}
