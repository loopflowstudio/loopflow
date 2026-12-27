import Foundation
import Observation
import Loopflow

/// The resting panel and the position of the same track while a drag is underway.
@MainActor
@Observable
public final class MobilePanelDeck {
    public enum HomePage { case waiting, work }
    public var homePage = HomePage.waiting
    // The outer nil folds every level. The inner nil identifies the root.
    private var agentsLevel: WorkId??
    public private(set) var agentsJump = 0
    public private(set) var workNavigationRevision = 0

    public enum Panel: Int {
        case list = -1, chat = 0, companion = 1
    }

    public private(set) var resting: Panel = .list
    public private(set) var position: CGFloat = -1
    public private(set) var isDragging = false
    public private(set) var task: MobileTask?

    private var modes: [String: CompanionMode] = [:]

    public var mode: CompanionMode {
        get {
            guard let task, let saved = modes[task.id],
                  CompanionMode.modes(for: WorkId(task.id)).contains(saved) else { return .brief }
            return saved
        }
        set { if let task { modes[task.id] = newValue } }
    }

    public init() {}

    public func agentsExpanded(at level: WorkId?) -> Bool {
        agentsLevel == .some(level)
    }

    public func setAgentsExpanded(_ expanded: Bool, at level: WorkId?) {
        if expanded {
            agentsLevel = .some(level)
        } else if agentsExpanded(at: level) {
            agentsLevel = nil
        }
    }

    public func foldAgents(outside scope: WorkId?) {
        if !agentsExpanded(at: scope) { agentsLevel = nil }
    }

    public func jumpToAgents(replacingWorkNavigation: Bool = false) {
        agentsLevel = .some(nil)
        agentsJump += 1
        if replacingWorkNavigation { workNavigationRevision = agentsJump }
    }

    public func select(_ task: MobileTask) {
        agentsLevel = nil
        homePage = .work
        self.task = task
        rest(on: task.primarySession == nil ? .companion : .chat)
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
        case .companion: return x > 0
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
