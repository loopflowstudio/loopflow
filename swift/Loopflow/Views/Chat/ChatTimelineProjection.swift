import Foundation

extension SessionTurnDiff: Identifiable {
    // The transcript join can change on refresh. The same trees can recur after a revert.
    public struct ID: Hashable, Sendable {
        let beforeOID: String?
        let afterOID: String?
        let recordedAt: UnixSeconds
    }

    public var id: ID { ID(beforeOID: beforeOID, afterOID: afterOID, recordedAt: recordedAt) }
}

enum ChatTimelineTarget: Hashable {
    case row(ChatTimelineProjection.Row.ID)
    case page(String)
    case diff(SessionTurnDiff.ID)
}

/// Flat scroll targets keep their identity when an older page supplies a missing prompt.
struct ChatTimelineProjection {
    struct Row: Identifiable, Sendable {
        enum ID: Hashable, Sendable {
            case seam(ChatConversation, ChatItemKey?)
            case item(ChatItemKey)
            case handoffRule(ChatItemKey)
            case catchUpDigest(ChatItemKey)
        }

        enum Content: Sendable {
            case seam(ChatConversation, anchor: ChatItemKey?)
            case item(ChatItem)
            case work(WorkBurst)
            case handoffRule(SessionReadingHandoff)
            case catchUpDigest(ChatCatchUpDigest)

            var itemKey: ChatItemKey? {
                switch self {
                case .item(let item): item.key
                case .work(let burst): burst.id
                case .seam, .handoffRule, .catchUpDigest: nil
                }
            }

            var isWork: Bool {
                switch self {
                case .item(let item):
                    switch item.content {
                    case .thought, .tool: return true
                    default: return false
                    }
                case .work: return true
                case .seam, .handoffRule, .catchUpDigest: return false
                }
            }
        }

        let content: Content
        let turnIndex: Int
        let turnAnchor: ChatItemKey?
        let followsWork: Bool

        var itemKey: ChatItemKey? { content.itemKey }

        var lastItemKey: ChatItemKey? {
            if case .work(let burst) = content { return burst.items.last?.key }
            return itemKey
        }

        var id: ID {
            switch content {
            case .seam(let conversation, let anchor): .seam(conversation, anchor)
            case .item(let item): .item(item.key)
            case .work(let burst): .item(burst.id)
            case .handoffRule(let handoff): .handoffRule(handoff.lastReadKey)
            case .catchUpDigest(let digest): .catchUpDigest(digest.anchor)
            }
        }
    }

    struct WorkBurst: Sendable {
        enum Kind: CaseIterable {
            case thought, command, read, tool

            init?(_ item: ChatItem) {
                switch item.content {
                case .thought: self = .thought
                case .tool(_, let effect, .completed, _, _, _, _, _):
                    switch effect {
                    case .reads: self = .read
                    case .runs: self = .command
                    case .other: self = .tool
                    case .edits: return nil
                    }
                default: return nil
                }
            }

            func label(count: Int) -> String {
                switch self {
                case .thought: count == 1 ? "Thought" : "\(count) thoughts"
                case .command: count == 1 ? "1 command" : "\(count) commands"
                case .read: count == 1 ? "1 read" : "\(count) reads"
                case .tool: count == 1 ? "1 tool" : "\(count) tools"
                }
            }
        }

        let id: ChatItemKey
        let items: [ChatItem]
        let label: String
        let durationLabel: String?

        init?(items: [ChatItem]) {
            guard let first = items.first, items.count > 1 || first.isReadWithoutSubject else { return nil }
            id = first.key
            self.items = items
            var counts: [Kind: Int] = [:]
            for kind in items.lazy.compactMap(Kind.init) { counts[kind, default: 0] += 1 }
            label = Kind.allCases.compactMap { kind in counts[kind].map(kind.label) }.joined(separator: " · ")
            durationLabel = Self.coveredSeconds(in: items).map {
                $0.formatted(.number.precision(.fractionLength(1))) + "s"
            }
        }

        private static func coveredSeconds(in items: [ChatItem]) -> TimeInterval? {
            var spans: [(start: Date, length: TimeInterval)] = []
            for item in items {
                guard case .tool(_, _, _, _, _, _, let duration?, _) = item.content,
                      let at = item.at,
                      let start = ChatTimestampFormatter.recordedDate(at) else { return nil }
                spans.append((start, duration / .seconds(1)))
            }

            spans.sort { $0.start < $1.start }
            guard var merged = spans.first else { return nil }
            // Count overlapping spans once without charging idle gaps between calls.
            var total: TimeInterval = 0
            for span in spans.dropFirst() {
                let offset = span.start.timeIntervalSince(merged.start)
                if offset <= merged.length {
                    merged.length = max(merged.length, offset + span.length)
                } else {
                    total += merged.length
                    merged = span
                }
            }
            return total + merged.length
        }
    }

    let turns: [ChatTurn]
    let rows: [Row]
    let indexByID: [Row.ID: Int]
    let turnAnchors: [Row]
    private let reviewPages: [Row.ID: [String]]

    func scrollTargets(_ diffs: [SessionTurnDiff], hasOlder: Bool, includePages: Bool) -> [ChatTimelineTarget] {
        let intervals = placing(diffs, hasOlder: hasOlder)
        var targets: [ChatTimelineTarget] = []
        targets.reserveCapacity(rows.count + diffs.count)
        for diff in intervals[nil] ?? [] { targets.append(.diff(diff)) }
        for row in rows {
            let id = row.id
            targets.append(.row(id))
            if includePages, let pages = reviewPages[id] {
                for path in pages { targets.append(.page(path)) }
            }
            for diff in intervals[id] ?? [] { targets.append(.diff(diff)) }
        }
        return targets
    }

    /// A joined capture follows its turn. A capture without a join follows the latest
    /// turn that had started by then. Keep older captures out of the window until paged in.
    private func placing(_ intervals: [SessionTurnDiff], hasOlder: Bool) -> [Row.ID?: [SessionTurnDiff.ID]] {
        guard !intervals.isEmpty else { return [:] }
        var lastRow: [Int: Row.ID] = [:]
        for row in rows { lastRow[row.turnIndex] = row.id }
        var previousRow: Row.ID?
        let positions = turns.enumerated().map { index, turn in
            previousRow = lastRow[index] ?? previousRow
            return (key: turn.key, start: turn.startedAt.flatMap(ChatTimestampFormatter.recordedDate), row: previousRow)
        }
        let firstStart = positions.lazy.compactMap(\.start).first
        var placed: [Row.ID?: [SessionTurnDiff.ID]] = [:]
        var seen: Set<SessionTurnDiff.ID> = []
        for interval in intervals.sorted(by: { $0.recordedAt.rawValue < $1.recordedAt.rawValue }) {
            guard (interval.files > 0 || interval.missedReason != nil), seen.insert(interval.id).inserted else { continue }
            let row: Row.ID?
            if let key = interval.turn {
                guard let position = positions.first(where: { $0.key == key }) else { continue }
                row = position.row
            } else {
                let date = interval.recordedAt.date
                if hasOlder, date < (firstStart ?? .distantFuture) { continue }
                row = positions.last(where: { ($0.start ?? .distantFuture) <= date })?.row
            }
            placed[row, default: []].append(interval.id)
        }
        return placed
    }

    func anchor(for key: ChatItemKey) -> Row? {
        turnAnchors.first { $0.itemKey == key }
    }

    func rowContaining(_ key: ChatItemKey) -> Row? {
        if let index = indexByID[.item(key)] { return rows[index] }
        if let burstRow = rows.first(where: { row in
            if case .work(let burst) = row.content { return burst.items.contains { $0.key == key } }
            return false
        }) { return burstRow }
        guard let turn = turns.firstIndex(where: { $0.items.contains { $0.key == key } }) else { return nil }
        return rows.last { $0.turnIndex <= turn && $0.itemKey != nil }
    }

    init(
        turns: [ChatTurn] = [], activity: ChatActivity = .grouped,
        handoff: SessionReadingHandoff? = nil, digest: ChatCatchUpDigest? = nil
    ) {
        self.turns = turns
        let anchoredDigest = digest.flatMap { $0.activity == .outsideWindow ? nil : $0 }
        var rows: [Row] = []
        var turnAnchors: [Row] = []
        var pageRows: [String: Row.ID] = [:]
        for (index, turn) in turns.enumerated() {
            var followsWork = false
            var turnAnchor: ChatItemKey?
            func append(_ content: Row.Content) {
                turnAnchor = turnAnchor ?? content.itemKey
                let row = Row(content: content, turnIndex: index, turnAnchor: turnAnchor, followsWork: followsWork)
                rows.append(row)
                if row.itemKey != nil && turnAnchors.last?.turnIndex != index { turnAnchors.append(row) }
                followsWork = content.isWork
            }

            if index == 0, let digest, digest.activity == .outsideWindow {
                append(.catchUpDigest(digest))
            }

            if index > 0, turns[index - 1].conversation != turn.conversation {
                append(.seam(turn.conversation, anchor: turn.key ?? turn.items.first?.key))
            }

            let firstContent = rows.count
            var reviewTools: [(ChatItem, String)] = []
            var work: [ChatItem] = []
            func flushWork() {
                guard let first = work.first else { return }
                if let burst = WorkBurst(items: work) {
                    append(.work(burst))
                } else {
                    append(.item(first))
                }
                work = []
            }

            for item in turn.items {
                if let path = ReviewPage.path(in: item) { reviewTools.append((item, path)) }
                switch (activity, WorkBurst.Kind(item)) {
                case (.grouped, _?):
                    work.append(item)
                case (.essential, _?): break
                default:
                    flushWork()
                    append(.item(item))
                }
                // Split work at the exact boundary, even when Essential hides the item.
                if let handoff, handoff.lastReadKey == item.key {
                    flushWork()
                    append(.handoffRule(handoff))
                }
                if let anchoredDigest, anchoredDigest.anchor == item.key {
                    flushWork()
                    append(.catchUpDigest(anchoredDigest))
                }
            }
            flushWork()
            if rows.count == firstContent, let last = reviewTools.last {
                append(.item(last.0))
            }
            if let last = rows.last, last.turnIndex == index {
                for (_, path) in reviewTools { pageRows[path] = last.id }
            }
        }
        reviewPages = Dictionary(grouping: pageRows, by: \.value).mapValues { $0.map(\.key).sorted() }
        self.rows = rows
        self.turnAnchors = turnAnchors
        indexByID = Dictionary(rows.enumerated().lazy.map { ($0.element.id, $0.offset) }, uniquingKeysWith: { first, _ in first })
    }
}

private extension ChatItem {
    var isReadWithoutSubject: Bool {
        if case .tool(_, .reads, _, nil, _, _, _, _) = content { return true }
        return false
    }
}

extension ChatTurn {
    var answeringPrompt: ChatItem? {
        guard key != nil else { return nil }
        return items.first {
            if case .request = $0.content { return true }
            return false
        }
    }

    var markdown: String {
        var sections = key == nil ? ["> The start of this turn is not loaded."] : []
        for item in items {
            switch item.content {
            case .request(_, let body), .message(let body):
                sections.append(body.text)
                if body.hasMore { sections.append("> \(body.omittedBytes) bytes not loaded.") }
            case .omittedRecord(let reason, let sourceBytes):
                sections.append("> Record not shown (\(sourceBytes) bytes). \(reason)")
            case .thought, .tool:
                break
            }
        }
        return sections.filter { !$0.isEmpty }.joined(separator: "\n\n")
    }
}
