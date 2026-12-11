import Foundation
import Observation

/// The divider orientation. Vertical places the second pane to the right;
/// horizontal places it below.
enum SplitAxis: Sendable, Equatable {
    case horizontal
    case vertical
}

/// Recursive binary split of pane IDs. The store owns this value; SwiftUI
/// renders immutable snapshots.
indirect enum LayoutNode: Sendable, Equatable {
    static let goldenRatio = 0.618

    case leaf(String)
    case split(SplitAxis, first: LayoutNode, second: LayoutNode, ratio: Double)

    var paneIds: [String] {
        switch self {
        case .leaf(let id): [id]
        case .split(_, let first, let second, _): first.paneIds + second.paneIds
        }
    }

    /// Prune leaves, preserving surviving splits and ratios; nil when none survive.
    func removing(_ ids: Set<String>) -> LayoutNode? {
        switch self {
        case .leaf(let id): return ids.contains(id) ? nil : self
        case .split(let axis, let first, let second, let ratio):
            switch (first.removing(ids), second.removing(ids)) {
            case let (left?, right?): return .split(axis, first: left, second: right, ratio: ratio)
            case let (left, right): return left ?? right
            }
        }
    }

    func splitting(_ paneId: String, axis: SplitAxis, adding newPane: String) -> LayoutNode {
        switch self {
        case .leaf(let id):
            id == paneId ? .split(axis, first: self, second: .leaf(newPane), ratio: 0.5) : self
        case .split(let current, let first, let second, let ratio):
            .split(current, first: first.splitting(paneId, axis: axis, adding: newPane),
                second: second.splitting(paneId, axis: axis, adding: newPane), ratio: ratio)
        }
    }

    /// Updates the one split whose opposing subtrees contain the two panes,
    /// named in layout order.
    func updatingRatio(between first: String, and second: String, ratio: Double) -> LayoutNode {
        guard case .split(let axis, let left, let right, let current) = self else { return self }
        if left.paneIds.contains(first), right.paneIds.contains(second) {
            return .split(axis, first: left, second: right, ratio: min(max(ratio, 0.1), 0.9))
        }
        return .split(axis, first: left.updatingRatio(between: first, and: second, ratio: ratio),
            second: right.updatingRatio(between: first, and: second, ratio: ratio), ratio: current)
    }
}

/// Owns the retained layout of one Work's session panes. Panes join and leave
/// with live Sessions; hiding one keeps its terminal.
@MainActor
@Observable
final class MultiplexerStore {
    private(set) var layout: LayoutNode
    private(set) var focusedPaneId: String
    private(set) var zoomedPaneId: String?
    private(set) var collapsedPaneIds: Set<String> = []
    private var focusBeforeZoom: String?

    init(paneId: String) {
        layout = .leaf(paneId)
        focusedPaneId = paneId
    }

    var visibleLayout: LayoutNode? { layout.removing(collapsedPaneIds) }

    /// The last visible pane stays.
    var canHide: Bool { (visibleLayout?.paneIds.count ?? 0) > 1 }

    /// Visibility of a retained pane within its workspace, independent of
    /// window focus or compositor visibility.
    func isVisible(_ paneId: String) -> Bool {
        layout.paneIds.contains(paneId) && !collapsedPaneIds.contains(paneId)
            && (zoomedPaneId == nil || zoomedPaneId == paneId)
    }

    /// Live Sessions join and leave independently of the layout. Keep surviving
    /// leaves, split ratios and focus when that inventory changes.
    func reconcile(_ paneIds: [String]) {
        guard let first = paneIds.first else { return }
        let ids = Set(paneIds)
        var next = layout.removing(Set(layout.paneIds).subtracting(ids)) ?? .leaf(first)
        for id in paneIds where !next.paneIds.contains(id) {
            let existing = next.paneIds
            let axis: SplitAxis = existing.count.isMultiple(of: 2) ? .vertical : .horizontal
            next = next.splitting(existing.last ?? first, axis: axis, adding: id)
        }
        if next != layout { layout = next }
        if let zoomedPaneId, !ids.contains(zoomedPaneId) { self.zoomedPaneId = nil }
        let collapsed = collapsedPaneIds.intersection(ids)
        if collapsed != collapsedPaneIds { collapsedPaneIds = collapsed }
        if !ids.contains(focusedPaneId) {
            setFocusedPane((visibleLayout ?? next).paneIds[0])
        }
    }

    func setCollapsed(paneId: String, collapsed: Bool) {
        guard layout.paneIds.contains(paneId) else { return }
        if collapsed { collapsedPaneIds.insert(paneId) }
        else { collapsedPaneIds.remove(paneId) }
        if collapsed && zoomedPaneId == paneId { zoomedPaneId = nil }
        if collapsed && focusedPaneId == paneId, let first = visibleLayout?.paneIds.first {
            focusedPaneId = first
        }
    }

    func setFocusedPane(_ paneId: String) {
        guard layout.paneIds.contains(paneId) else { return }
        guard focusedPaneId != paneId || collapsedPaneIds.contains(paneId)
            || (zoomedPaneId != nil && zoomedPaneId != paneId) else { return }
        collapsedPaneIds.remove(paneId)
        focusedPaneId = paneId
        if zoomedPaneId != nil { zoomedPaneId = paneId }
    }

    func toggleZoom(_ paneId: String) {
        guard layout.paneIds.contains(paneId) else { return }
        if zoomedPaneId == paneId {
            zoomedPaneId = nil
            if let previous = focusBeforeZoom, layout.paneIds.contains(previous) {
                focusedPaneId = previous
            }
            focusBeforeZoom = nil
        } else {
            if zoomedPaneId == nil { focusBeforeZoom = focusedPaneId }
            zoomedPaneId = paneId
            focusedPaneId = paneId
        }
    }

    func updateRatio(between first: String, and second: String, ratio: Double) {
        let updated = layout.updatingRatio(between: first, and: second, ratio: ratio)
        if updated != layout { layout = updated }
    }
}
