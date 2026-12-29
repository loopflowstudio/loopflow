import Foundation
import Loopflow

enum PaneFocus: Codable, Equatable {
    case shell
    case companion
    case composer
    case checkpoint
    case terminal(WorkTreeProjection.SessionAddress)

    private enum CodingKeys: String, CodingKey {
        case shell, composer, checkpoint, terminal
        case companion = "page" // Keep existing Desktop preferences readable.
    }
}

struct WorkVisit: Codable, Equatable, Identifiable {
    var id = UUID()
    let canvas: ViewAddress.Place
    var scope: WorkId?
    var target: ViewAddress.Target?
    var focus: PaneFocus?
    var scrollOffsetY: Double = 0
    var portfolioCursor: ViewAddress.Place?
}

struct WorkVisitLog: Codable, Equatable {
    // The records are in recency order. The spatial trail refers to the same
    // records, so a new branch can drop Forward without forgetting those visits.
    private var visits: [WorkVisit]
    private var trail: [UUID]
    private var cursor = 0

    init(canvas: ViewAddress.Place = .portfolio, scope: WorkId? = nil) {
        let first = WorkVisit(canvas: canvas, scope: scope)
        visits = [first]
        trail = [first.id]
    }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        visits = try fields.decode([WorkVisit].self, forKey: .visits)
        trail = try fields.decode([UUID].self, forKey: .trail)
        cursor = try fields.decode(Int.self, forKey: .cursor)
        let ids = Set(visits.map(\.id))
        guard visits.count <= 64, ids.count == visits.count, Set(trail).count == trail.count,
              ids.isSuperset(of: trail), trail.indices.contains(cursor), visits.first?.id == trail[cursor] else {
            throw DecodingError.dataCorruptedError(forKey: .trail, in: fields, debugDescription: "Invalid Work visit trail")
        }
    }

    private enum CodingKeys: String, CodingKey { case visits, trail, cursor }

    var current: WorkVisit { visits[0] }
    var canGoBack: Bool { cursor > 0 }
    var canGoForward: Bool { cursor + 1 < trail.count }

    var recent: [ViewAddress.Place] {
        var seen: Set<ViewAddress.Place> = []
        return visits.compactMap { visit in
            guard let selection = visit.canvas.selection, seen.insert(selection).inserted else { return nil }
            return selection
        }
    }

    mutating func revisit(_ place: ViewAddress.Place) {
        guard var visit = visits.first(where: { $0.canvas == place }) else { return }
        visit.id = UUID()
        record(visit)
    }

    mutating func record(_ visit: WorkVisit) {
        guard current.canvas != visit.canvas || current.scope != visit.scope else {
            visits[0].target = visit.target
            visits[0].focus = visit.focus
            return
        }
        trail.removeSubrange((cursor + 1)..<trail.count)
        trail.append(visit.id)
        visits.insert(visit, at: 0)
        cursor += 1
        if visits.count > 64 {
            let removed = visits.removeLast()
            if let index = trail.firstIndex(of: removed.id) {
                trail.remove(at: index)
                if index < cursor { cursor -= 1 }
            }
        }
    }

    mutating func noteTarget(_ target: ViewAddress.Target) {
        visits[0].target = target
    }

    mutating func updateCurrent(focus: PaneFocus?, scrollOffsetY: Double, portfolioCursor: ViewAddress.Place?) {
        visits[0].focus = focus
        visits[0].scrollOffsetY = scrollOffsetY
        visits[0].portfolioCursor = portfolioCursor
    }

    @discardableResult
    mutating func step(_ direction: WorkHistoryDirection) -> Bool {
        let index = cursor + direction.rawValue
        guard trail.indices.contains(index),
              let visit = visits.firstIndex(where: { $0.id == trail[index] }) else { return false }
        cursor = index
        let target = visits.remove(at: visit)
        visits.insert(target, at: 0)
        return true
    }
}

enum WorkHistoryDirection: Int {
    case back = -1
    case forward = 1
}
