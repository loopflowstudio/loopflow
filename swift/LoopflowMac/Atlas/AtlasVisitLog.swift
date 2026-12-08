import Foundation
import Loopflow

enum AtlasCanvas: Codable, Hashable {
    case allWork, ready, page(AtlasSelection)

    var selection: AtlasSelection? {
        if case .page(let selection) = self { selection } else { nil }
    }
}

struct AtlasVisit: Codable, Equatable, Identifiable {
    enum Focus: Codable, Equatable {
        case page
        case composer
        case terminal(AtlasTreeProjection.SessionAddress)
    }

    var id = UUID()
    let canvas: AtlasCanvas
    var focus: Focus?
    var scrollOffsetY: Double = 0
}

struct AtlasVisitLog: Codable, Equatable {
    // The records are in recency order. The spatial trail refers to the same
    // records, so a new branch can drop Forward without forgetting those visits.
    private var visits: [AtlasVisit]
    private var trail: [UUID]
    private var cursor = 0

    init(canvas: AtlasCanvas = .allWork) {
        let first = AtlasVisit(canvas: canvas)
        visits = [first]
        trail = [first.id]
    }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        visits = try fields.decode([AtlasVisit].self, forKey: .visits)
        trail = try fields.decode([UUID].self, forKey: .trail)
        cursor = try fields.decode(Int.self, forKey: .cursor)
        let ids = Set(visits.map(\.id))
        guard visits.count <= 64, ids.count == visits.count, Set(trail).count == trail.count,
              ids.isSuperset(of: trail), trail.indices.contains(cursor), visits.first?.id == trail[cursor] else {
            throw DecodingError.dataCorruptedError(forKey: .trail, in: fields, debugDescription: "Invalid Atlas visit trail")
        }
    }

    private enum CodingKeys: String, CodingKey { case visits, trail, cursor }

    var current: AtlasVisit { visits[0] }
    var canGoBack: Bool { cursor > 0 }
    var canGoForward: Bool { cursor + 1 < trail.count }

    var recent: [AtlasSelection] {
        var seen: Set<AtlasSelection> = []
        return visits.compactMap { visit in
            guard let selection = visit.canvas.selection, seen.insert(selection).inserted else { return nil }
            return selection
        }
    }

    mutating func record(_ visit: AtlasVisit) {
        guard current.canvas != visit.canvas else {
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

    mutating func updateCurrent(focus: AtlasVisit.Focus?, scrollOffsetY: Double) {
        visits[0].focus = focus
        visits[0].scrollOffsetY = scrollOffsetY
    }

    @discardableResult
    mutating func step(_ direction: AtlasHistoryDirection) -> Bool {
        let index = cursor + direction.rawValue
        guard trail.indices.contains(index),
              let visit = visits.firstIndex(where: { $0.id == trail[index] }) else { return false }
        cursor = index
        let target = visits.remove(at: visit)
        visits.insert(target, at: 0)
        return true
    }
}

enum AtlasHistoryDirection: Int {
    case back = -1
    case forward = 1
}
