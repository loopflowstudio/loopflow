import Foundation

/// Flat scroll targets keep their identity when an older page supplies a missing prompt.
struct ChatTimelineProjection {
    struct Row: Identifiable, Sendable {
        enum ID: Hashable, Sendable {
            case seam(ChatConversation, ChatItemKey?)
            case item(ChatItemKey)
            case reads(ChatItemKey)
            case handoffRule(ChatItemKey)
            case catchUpDigest(ChatItemKey)
        }

        enum Content: Sendable {
            case seam(ChatConversation, anchor: ChatItemKey?)
            case item(ChatItem)
            case reads(ReadCluster)
            case handoffRule(SessionReadingHandoff)
            case catchUpDigest(ChatCatchUpDigest)

            var isTool: Bool {
                switch self {
                case .item(let item):
                    if case .tool = item.content { return true }
                    return false
                case .reads: return true
                case .seam, .handoffRule, .catchUpDigest: return false
                }
            }
        }

        let content: Content
        let turnIndex: Int
        let turnAnchor: ChatItemKey?
        let followsTool: Bool

        var itemKey: ChatItemKey? {
            switch content {
            case .seam, .handoffRule, .catchUpDigest: nil
            case .item(let item): item.key
            case .reads(let cluster): cluster.id
            }
        }

        var lastItemKey: ChatItemKey? {
            if case .reads(let cluster) = content { return cluster.items.last?.key }
            return itemKey
        }

        var id: ID {
            switch content {
            case .seam(let conversation, let anchor): .seam(conversation, anchor)
            case .item(let item): .item(item.key)
            case .reads(let cluster): .reads(cluster.id)
            case .handoffRule(let handoff): .handoffRule(handoff.lastReadKey)
            case .catchUpDigest(let digest): .catchUpDigest(digest.anchor)
            }
        }
    }

    struct ReadCluster: Sendable {
        let id: ChatItemKey
        let items: [ChatItem]
        let label: String
        let durationLabel: String?

        init?(items: [ChatItem]) {
            guard let first = items.first else { return nil }
            id = first.key
            self.items = items
            label = items.count == 1 ? "1 read" : "\(items.count) reads"
            durationLabel = Self.coveredSeconds(in: items).map {
                $0.formatted(.number.precision(.fractionLength(1))) + "s"
            }
        }

        private static func coveredSeconds(in items: [ChatItem]) -> TimeInterval? {
            var spans: [(start: Date, length: TimeInterval)] = []
            for item in items {
                guard case .tool(_, _, _, _, _, _, let duration?) = item.content,
                      let at = item.at,
                      let start = ChatTimestampFormatter.recordedDate(at) else { return nil }
                spans.append((start, duration / .seconds(1)))
            }

            spans.sort { $0.start < $1.start }
            guard var merged = spans.first else { return nil }
            // Count overlapping spans once without charging idle gaps between reads.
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

    func anchor(for key: ChatItemKey) -> Row? {
        turnAnchors.first { $0.itemKey == key }
    }

    func rowContaining(_ key: ChatItemKey) -> Row? {
        if let index = indexByID[.item(key)] { return rows[index] }
        if let clusterRow = rows.first(where: { row in
            if case .reads(let cluster) = row.content { return cluster.items.contains { $0.key == key } }
            return false
        }) { return clusterRow }
        guard let turn = turns.firstIndex(where: { $0.items.contains { $0.key == key } }) else { return nil }
        return rows.last { $0.turnIndex <= turn && $0.itemKey != nil }
    }

    init(
        turns: [ChatTurn] = [], density: ChatDensity = .compact,
        handoff: SessionReadingHandoff? = nil, digest: ChatCatchUpDigest? = nil
    ) {
        self.turns = turns
        let anchoredDigest = digest.flatMap { $0.activity == .outsideWindow ? nil : $0 }
        var rows: [Row] = []
        var turnAnchors: [Row] = []
        for (index, turn) in turns.enumerated() {
            var followsTool = false
            var turnAnchor: ChatItemKey?
            func append(_ content: Row.Content) {
                switch content {
                case .item(let item): turnAnchor = turnAnchor ?? item.key
                case .reads(let cluster): turnAnchor = turnAnchor ?? cluster.id
                default: break
                }
                let row = Row(content: content, turnIndex: index, turnAnchor: turnAnchor, followsTool: followsTool)
                rows.append(row)
                if row.itemKey != nil && turnAnchors.last?.turnIndex != index { turnAnchors.append(row) }
                followsTool = content.isTool
            }

            if index == 0, let digest, digest.activity == .outsideWindow {
                append(.catchUpDigest(digest))
            }

            if index > 0, turns[index - 1].conversation != turn.conversation {
                append(.seam(turn.conversation, anchor: turn.key ?? turn.items.first?.key))
            }

            var reads: [ChatItem] = []
            func flushReads() {
                if let cluster = ReadCluster(items: reads) {
                    append(.reads(cluster))
                    reads = []
                }
            }

            for item in turn.items {
                switch (density, item.content) {
                case (.compact, .tool(_, .reads, let status, _, _, _, _)) where status != .failed:
                    reads.append(item)
                case (.zen, .thought):
                    break
                case (.zen, .tool(_, let effect, let status, _, _, _, _)) where effect != .edits && status != .failed:
                    break
                default:
                    flushReads()
                    append(.item(item))
                }
                // Split a folded read run at the exact boundary. A hidden
                // Zen item can still anchor a rule without revealing the item.
                if let handoff, handoff.lastReadKey == item.key {
                    flushReads()
                    append(.handoffRule(handoff))
                }
                if let anchoredDigest, anchoredDigest.anchor == item.key {
                    flushReads()
                    append(.catchUpDigest(anchoredDigest))
                }
            }
            flushReads()
        }
        self.rows = rows
        self.turnAnchors = turnAnchors
        indexByID = Dictionary(rows.enumerated().lazy.map { ($0.element.id, $0.offset) }, uniquingKeysWith: { first, _ in first })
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
