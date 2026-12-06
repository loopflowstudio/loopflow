import Foundation

/// A presentation of loaded items. Neither density nor grouping changes the window.
struct ChatTimelineProjection: Equatable {
    struct Turn: Equatable {
        let turn: ChatTurn
        let seam: ChatConversation?
        let rows: [Row]

        var answeringPrompt: ChatItem? {
            guard turn.key != nil else { return nil }
            return turn.items.first {
                if case .request = $0.content { return true }
                return false
            }
        }

        var markdown: String {
            var sections = turn.key == nil ? ["> The start of this turn is not loaded."] : []
            for item in turn.items {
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

    enum Row: Equatable, Identifiable {
        enum ID: Hashable {
            case item(ChatItemKey)
            case reads(ChatItemKey)
        }

        case item(ChatItem)
        case reads(ReadCluster)

        var id: ID {
            switch self {
            case .item(let item): .item(item.key)
            case .reads(let cluster): .reads(cluster.id)
            }
        }

        var isTool: Bool {
            switch self {
            case .item(let item):
                if case .tool = item.content { return true }
                return false
            case .reads:
                return true
            }
        }
    }

    struct ReadCluster: Equatable {
        let id: ChatItemKey
        let items: [ChatItem]

        var duration: Duration? {
            var total = Duration.zero
            for item in items {
                guard case .tool(_, _, _, _, _, let duration?) = item.content else { return nil }
                total += duration
            }
            return total
        }

        var label: String {
            let count = items.count
            return count == 1 ? "Read 1 file" : "Read \(count) files"
        }

        var durationLabel: String? {
            guard let duration else { return nil }
            let parts = duration.components
            let seconds = Double(parts.seconds) + Double(parts.attoseconds) / 1e18
            return seconds.formatted(.number.precision(.fractionLength(1))) + "s"
        }
    }

    /// A flat scroll target list keeps row identity when an earlier page adds a
    /// missing prompt to the first turn. The turn is context, not row identity.
    struct Entry: Equatable, Identifiable {
        enum ID: Hashable {
            case seam(ChatConversation, ChatItemKey?)
            case row(Row.ID)
        }

        enum Content: Equatable {
            case seam(ChatConversation)
            case row(Row, followsTool: Bool)
        }

        let id: ID
        let turnIndex: Int
        let content: Content
    }

    let turns: [Turn]
    let entries: [Entry]
    let indexByID: [Entry.ID: Int]

    init(turns: [ChatTurn] = [], density: ChatDensity = .compact) {
        var precedingConversation: ChatConversation?
        self.turns = turns.map { turn in
            let seam = precedingConversation != nil && precedingConversation != turn.conversation
                ? turn.conversation : nil
            precedingConversation = turn.conversation
            return Turn(turn: turn, seam: seam, rows: Self.rows(turn.items, density: density))
        }
        entries = self.turns.enumerated().flatMap { index, turn -> [Entry] in
            var entries: [Entry] = []
            if let seam = turn.seam {
                entries.append(Entry(id: .seam(seam, turn.turn.key ?? turn.turn.items.first?.key),
                                     turnIndex: index, content: .seam(seam)))
            }
            var followsTool = false
            for row in turn.rows {
                entries.append(Entry(id: .row(row.id), turnIndex: index, content: .row(row, followsTool: followsTool)))
                followsTool = row.isTool
            }
            return entries
        }
        indexByID = Dictionary(entries.enumerated().map { ($0.element.id, $0.offset) }, uniquingKeysWith: { first, _ in first })
    }

    private static func rows(_ items: [ChatItem], density: ChatDensity) -> [Row] {
        guard density != .all else { return items.map(Row.item) }
        var rows: [Row] = []
        var reads: [ChatItem] = []

        func flushReads() {
            if let first = reads.first {
                rows.append(.reads(ReadCluster(id: first.key, items: reads)))
                reads = []
            }
        }

        for item in items {
            if density == .compact, case .tool(_, .reads, let status, _, _, _) = item.content, status != .failed {
                reads.append(item)
                continue
            }
            // Only consecutive source items belong in a cluster.
            flushReads()
            switch item.content {
            case .thought where density == .zen:
                break
            case .tool(_, let effect, let status, _, _, _) where density == .zen && effect != .edits && status != .failed:
                break
            default:
                rows.append(.item(item))
            }
        }
        flushReads()
        return rows
    }
}
