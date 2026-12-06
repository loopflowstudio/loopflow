import Foundation

/// Flat scroll targets keep their identity when an older page supplies a missing prompt.
struct ChatTimelineProjection {
    struct Row: Identifiable {
        enum ID: Hashable {
            case seam(ChatConversation, ChatItemKey?)
            case item(ChatItemKey)
            case reads(ChatItemKey)
        }

        enum Content {
            case seam(ChatConversation, anchor: ChatItemKey?)
            case item(ChatItem)
            case reads(ReadCluster)

            var isTool: Bool {
                switch self {
                case .item(let item):
                    if case .tool = item.content { return true }
                    return false
                case .reads: return true
                case .seam: return false
                }
            }
        }

        let content: Content
        let turnIndex: Int
        let followsTool: Bool

        var id: ID {
            switch content {
            case .seam(let conversation, let anchor): .seam(conversation, anchor)
            case .item(let item): .item(item.key)
            case .reads(let cluster): .reads(cluster.id)
            }
        }
    }

    struct ReadCluster {
        let id: ChatItemKey
        let items: [ChatItem]

        var label: String {
            items.count == 1 ? "Read 1 file" : "Read \(items.count) files"
        }

        var durationLabel: String? {
            var total = Duration.zero
            for item in items {
                guard case .tool(_, _, _, _, _, let duration?) = item.content else { return nil }
                total += duration
            }
            let parts = total.components
            let seconds = Double(parts.seconds) + Double(parts.attoseconds) / 1e18
            return seconds.formatted(.number.precision(.fractionLength(1))) + "s"
        }
    }

    let turns: [ChatTurn]
    let rows: [Row]
    let indexByID: [Row.ID: Int]

    init(turns: [ChatTurn] = [], density: ChatDensity = .compact) {
        self.turns = turns
        var rows: [Row] = []
        for (index, turn) in turns.enumerated() {
            var followsTool = false
            func append(_ content: Row.Content) {
                rows.append(Row(content: content, turnIndex: index, followsTool: followsTool))
                followsTool = content.isTool
            }

            if index > 0, turns[index - 1].conversation != turn.conversation {
                append(.seam(turn.conversation, anchor: turn.key ?? turn.items.first?.key))
            }

            var reads: [ChatItem] = []
            func flushReads() {
                if let first = reads.first {
                    append(.reads(ReadCluster(id: first.key, items: reads)))
                    reads = []
                }
            }

            for item in turn.items {
                switch (density, item.content) {
                case (.compact, .tool(_, .reads, let status, _, _, _)) where status != .failed:
                    reads.append(item)
                case (.zen, .thought):
                    continue
                case (.zen, .tool(_, let effect, let status, _, _, _)) where effect != .edits && status != .failed:
                    continue
                default:
                    flushReads()
                    append(.item(item))
                }
            }
            flushReads()
        }
        self.rows = rows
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
