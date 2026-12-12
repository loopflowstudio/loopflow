import Foundation
import Loopflow

enum WorkCanvas: Codable, Hashable {
    case allWork, page(WorkPageSelection)

    private enum Key: String, CodingKey { case allWork, ready, page }
    private enum PageKey: String, CodingKey { case _0 }

    init(from decoder: Decoder) throws {
        guard let fields = try? decoder.container(keyedBy: Key.self) else {
            let legacy = try decoder.singleValueContainer()
            guard try legacy.decode(String.self) == "ready" else {
                throw DecodingError.dataCorruptedError(in: legacy, debugDescription: "Unknown Work canvas")
            }
            self = .allWork
            return
        }
        if fields.contains(.page) {
            let page = try fields.nestedContainer(keyedBy: PageKey.self, forKey: .page)
            self = .page(try page.decode(WorkPageSelection.self, forKey: ._0))
        } else if fields.contains(.allWork) || fields.contains(.ready) {
            self = .allWork
        } else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Unknown Work canvas"))
        }
    }

    var selection: WorkPageSelection? {
        if case .page(let selection) = self { selection } else { nil }
    }
}

struct WorkVisit: Codable, Equatable, Identifiable {
    enum Focus: Codable, Equatable {
        case page
        case composer
        case checkpoint
        case terminal(WorkTreeProjection.SessionAddress)
    }

    var id = UUID()
    let canvas: WorkCanvas
    var focus: Focus?
    var scrollOffsetY: Double = 0
}

struct WorkVisitLog: Codable, Equatable {
    // The records are in recency order. The spatial trail refers to the same
    // records, so a new branch can drop Forward without forgetting those visits.
    private var visits: [WorkVisit]
    private var trail: [UUID]
    private var cursor = 0

    init(canvas: WorkCanvas = .allWork) {
        let first = WorkVisit(canvas: canvas)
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

    var recent: [WorkPageSelection] {
        var seen: Set<WorkPageSelection> = []
        return visits.compactMap { visit in
            guard let selection = visit.canvas.selection, seen.insert(selection).inserted else { return nil }
            return selection
        }
    }

    mutating func record(_ visit: WorkVisit) {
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

    mutating func updateCurrent(focus: WorkVisit.Focus?, scrollOffsetY: Double) {
        visits[0].focus = focus
        visits[0].scrollOffsetY = scrollOffsetY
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
