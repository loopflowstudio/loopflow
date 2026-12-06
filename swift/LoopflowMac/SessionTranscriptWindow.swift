import Foundation
import Loopflow

/// The live tail, explicitly requested history, and the overlap connecting them.
struct SessionTranscriptWindow: Sendable {
    private var tail: SessionTranscriptPage?
    private var earlier: [SessionTranscriptPage] = []
    private var bridge: [SessionTranscriptPage] = []
    private var chunks: [ChunkSlot: LoadedText] = [:]

    var older: String? {
        if let page = earlier.first { return page.window.older }
        return tail?.window.older
    }

    mutating func replaceTail(_ page: SessionTranscriptPage) {
        if case .unreadable = page.sourceState { return }
        if let tail {
            if tail.window.sourceGen != page.window.sourceGen || tail.sourceState != page.sourceState {
                invalidateCursors()
            } else if !earlier.isEmpty, tail.window.older != page.window.older {
                let oldKeys = Set(tail.turns.lazy.flatMap(\.items).map(\.key))
                let overlaps = page.turns.lazy.flatMap(\.items).contains { oldKeys.contains($0.key) }
                // Do not splice disconnected history into a new tail or keep a
                // background archive of every replacement page.
                if overlaps, bridge.count < 8 { bridge.append(tail) }
                else { invalidateCursors() }
            }
        }
        tail = page
        chunks = chunks.filter { wireText(at: $0.key) == $0.value.preview }
    }

    mutating func prepend(_ page: SessionTranscriptPage, before cursor: String) {
        guard older == cursor, page.window.older != cursor else { return }
        if case .unreadable = page.sourceState { return }
        earlier.insert(page, at: 0)
    }

    mutating func invalidateCursors() {
        earlier.removeAll()
        bridge.removeAll()
        chunks.removeAll()
    }

    struct ChunkSlot: Hashable, Sendable {
        enum Field: CaseIterable, Sendable { case body, input, output }

        let item: ChatItemKey
        let field: Field
    }

    func nextChunk(for key: ChatItemKey) -> (slot: ChunkSlot, cursor: String)? {
        for field in ChunkSlot.Field.allCases {
            let slot = ChunkSlot(item: key, field: field)
            if let cursor = chunkCursor(at: slot) { return (slot, cursor) }
        }
        return nil
    }

    func chunkCursor(at slot: ChunkSlot) -> String? {
        guard let preview = wireText(at: slot) else { return nil }
        if let loaded = chunks[slot], loaded.preview == preview { return loaded.more }
        return preview.more
    }

    mutating func append(_ chunk: TranscriptItemChunk, at slot: ChunkSlot, after cursor: String) {
        guard chunkCursor(at: slot) == cursor, let preview = wireText(at: slot) else { return }
        var loaded = chunks[slot] ?? LoadedText(preview: preview, text: preview.text, more: preview.more)
        let offset = UInt64(loaded.text.utf8.count)
        guard chunk.offset == offset, chunk.totalBytes == preview.totalBytes,
              !chunk.text.isEmpty, offset + UInt64(chunk.text.utf8.count) <= chunk.totalBytes,
              chunk.more != cursor else { return }
        loaded.text += chunk.text
        loaded.more = chunk.more
        chunks[slot] = loaded
    }

    private struct LoadedText: Sendable {
        let preview: TranscriptText
        var text: String
        var more: String?
    }

    private var pages: [SessionTranscriptPage] {
        earlier + bridge + (tail.map { [$0] } ?? [])
    }

    private func wireText(at slot: ChunkSlot) -> TranscriptText? {
        let items = pages.reversed().lazy.flatMap { $0.turns }.flatMap(\.items)
        guard let item = items.first(where: { $0.key.chatKey == slot.item }) else { return nil }
        switch (slot.field, item.content) {
        case (.body, .request(_, let text)), (.body, .message(_, let text)), (.body, .thought(let text)): return text
        case (.input, .tool(_, _, let input, _)): return input
        case (.output, .tool(_, _, _, let output)): return output
        default: return nil
        }
    }

    private struct Turn {
        let key: ChatItemKey?
        let id: String?
        let conversation: ChatConversation
        let sourceGen: String
        var state: ChatTurn.State
        var items: [ChatItem] = []
    }

    var transcript: ChatTranscript? {
        guard let tail else { return nil }
        var source = tail.sourceState.chatSource
        if case .factsOnly(let reason, _) = source {
            let count = pages.reduce(0) { count, page in
                if case .factsOnly(_, let facts) = page.sourceState { return count + facts.count }
                return count
            }
            source = .factsOnly(reason: reason, turnCount: count)
        }

        var turns: [Turn] = []
        var turnIndices: [ChatItemKey: Int] = [:]
        var itemIndices: [ChatItemKey: (turn: Int, item: Int)] = [:]
        for page in pages {
            let conversation = ChatConversation(harness: page.harness ?? "", agentSessionID: page.agentSessionId?.rawValue ?? "")
            for (index, fragment) in page.turns.enumerated() {
                let key = fragment.key?.chatKey
                let turnIndex: Int
                if let key, let existing = turnIndices[key] {
                    turnIndex = existing
                } else if let overlap = fragment.items.lazy.compactMap({ itemIndices[$0.key.chatKey] }).first {
                    turnIndex = overlap.turn
                } else if index == 0, (fragment.continuation || key == nil), let last = turns.last,
                          last.conversation == conversation, last.sourceGen == page.window.sourceGen,
                          fragment.id == nil || last.id == nil || fragment.id == last.id {
                    turnIndex = turns.count - 1
                } else {
                    turnIndex = turns.count
                    turns.append(Turn(key: key, id: fragment.id, conversation: conversation,
                                      sourceGen: page.window.sourceGen, state: fragment.state.chatState))
                }
                if let key { turnIndices[key] = turnIndex }
                turns[turnIndex].state = fragment.state.chatState
                for item in fragment.items {
                    let row = chatItem(item)
                    if let existing = itemIndices[row.key] {
                        turns[existing.turn].items[existing.item] = row
                    } else {
                        itemIndices[row.key] = (turnIndex, turns[turnIndex].items.count)
                        turns[turnIndex].items.append(row)
                    }
                }
            }
        }
        return ChatTranscript(source: source, hasOlder: older != nil, turns: turns.map {
            ChatTurn(key: $0.key, conversation: $0.conversation, state: $0.state, items: $0.items)
        })
    }

    private func chatItem(_ item: TranscriptItem) -> ChatItem {
        let key = item.key.chatKey
        func text(_ wire: TranscriptText, _ field: ChunkSlot.Field) -> ChatText {
            if let loaded = chunks[ChunkSlot(item: key, field: field)], loaded.preview == wire {
                return ChatText(loaded.text, totalBytes: wire.totalBytes, hasMore: loaded.more != nil)
            }
            return ChatText(wire.text, totalBytes: wire.totalBytes, hasMore: wire.more != nil)
        }
        let content: ChatItem.Content = switch item.content {
        case .request(let from, let body): .request(from: from == .person ? .person : .injected, body: text(body, .body))
        case .message(_, let body): .message(body: text(body, .body))
        case .thought(let body): .thought(body: text(body, .body))
        case .tool(let name, let status, let input, let output):
            .tool(name: name, effect: Self.toolEffect(name), status: status.chatStatus,
                  input: input.map { text($0, .input) }, output: output.map { text($0, .output) }, duration: nil)
        case .omittedRecord(let reason, let bytes): .omittedRecord(reason: reason, sourceBytes: bytes)
        }
        return ChatItem(key: key, at: item.at, content: content)
    }

    private static func toolEffect(_ name: String) -> ChatItem.ToolEffect {
        switch name.lowercased() {
        case "read", "read_file", "view", "glob", "grep", "ls", "list_files", "search", "search_query", "web_search":
            .reads
        case "edit", "edit_file", "write", "write_file", "apply_patch", "multi_edit", "multiedit", "str_replace":
            .edits
        case "bash", "shell", "exec", "exec_command", "run_command", "terminal", "powershell":
            .runs
        default:
            .other
        }
    }
}

private extension TranscriptSourceState {
    var chatSource: ChatSource {
        switch self {
        case .noConversation: .noConversation
        case .read: .read
        case .factsOnly(let reason, let facts): .factsOnly(reason: reason, turnCount: facts.count)
        case .unreadable(let reason, _): .unreadable(reason: reason)
        }
    }
}

private extension TranscriptItemKey {
    var chatKey: ChatItemKey {
        ChatItemKey(sourceGen: sourceGen, recordLocator: recordLocator, partOrdinal: partOrdinal)
    }
}

private extension TranscriptTurnState {
    var chatState: ChatTurn.State {
        switch self {
        case .running: .running
        case .ended: .ended
        case .interrupted: .interrupted
        }
    }
}

private extension TranscriptToolStatus {
    var chatStatus: ChatItem.ToolStatus {
        switch self {
        case .pending: .pending
        case .running: .running
        case .completed: .completed
        case .failed: .failed
        case .interrupted: .interrupted
        }
    }
}

struct SteerReceiptWire: Decodable, Sendable {
    struct Delivery: Decodable, Sendable {
        let sentence: String
    }

    let identifier: String?
    let steerID: String
    let delivery: Delivery

    private enum CodingKeys: String, CodingKey { case identifier, steerID = "steer_id", delivery }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        identifier = try fields.decode(String?.self, forKey: .identifier)
        steerID = try fields.decode(String.self, forKey: .steerID)
        delivery = try fields.decode(Delivery.self, forKey: .delivery)
    }

    var receipt: ChatSteerReceipt {
        ChatSteerReceipt(steerID: steerID, sentence: delivery.sentence)
    }
}

struct SteerReadersWire: Decodable, Sendable {
    let sessions: [SessionDelivery]
    let summary: String?

    private enum CodingKeys: String, CodingKey { case sessions, summary }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        sessions = try fields.decode([SessionDelivery].self, forKey: .sessions)
        summary = try fields.decode(String?.self, forKey: .summary)
    }

    func sentence(for sessionID: String) -> String? {
        summary.flatMap { $0.isEmpty ? nil : $0 } ?? sessions.first { $0.session == sessionID }?.sentence
    }
}
