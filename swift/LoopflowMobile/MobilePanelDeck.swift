import Foundation
import Observation

/// The resting panel and the position of the same track while a drag is underway.
@MainActor
@Observable
public final class MobilePanelDeck {
    public enum Panel: Int {
        case list = -1, chat = 0, checkout = 1
    }

    public private(set) var resting: Panel = .list
    public private(set) var position: CGFloat = -1
    public private(set) var isDragging = false
    public private(set) var task: MobileTask?
    public var showingOverview = false

    public init() {}

    public func select(_ task: MobileTask) {
        self.task = task
        showingOverview = false
        rest(on: task.primarySession == nil ? .checkout : .chat)
    }

    public func rest(on panel: Panel) {
        resting = task == nil ? .list : panel
        position = CGFloat(resting.rawValue)
        isDragging = false
    }

    private func step(_ direction: Int) {
        rest(on: Panel(rawValue: resting.rawValue + direction) ?? resting)
    }

    public func allowsHitTesting(_ panel: Panel) -> Bool {
        panel == resting && !isDragging
    }

    public static func admitsSwipe(from panel: Panel, startX: CGFloat, width: CGFloat, x: CGFloat, y: CGFloat) -> Bool {
        guard abs(x) > abs(y) * 1.35 else { return false }
        switch panel {
        case .list: return x < 0 && startX >= width - 24
        case .chat: return true
        case .checkout: return x > 0
        }
    }

    /// Positive finger travel reveals panels to the left. Integrate each delta
    /// at its current width so a viewport change never re-scales prior travel.
    public func drag(deltaX: CGFloat, width: CGFloat) {
        guard task != nil, width > 0 else { return }
        isDragging = true
        position = min(1, max(-1, position - deltaX / width))
    }

    public func endDrag(predictedRemainingX: CGFloat, width: CGFloat) {
        guard isDragging, width > 0 else { rest(on: resting); return }
        let origin = CGFloat(resting.rawValue)
        let landing = position - predictedRemainingX / width
        let travel = landing - origin
        guard abs(travel) >= 0.35 else { rest(on: resting); return }
        // One gesture advances at most one panel.
        step(travel > 0 ? 1 : -1)
    }
}
