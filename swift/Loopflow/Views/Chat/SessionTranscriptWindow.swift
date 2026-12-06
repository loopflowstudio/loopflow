/// The live tail, explicitly requested history, and the overlap connecting them.
public struct SessionTranscriptWindow: Sendable {
    private let earlierLimit: Int?
    private let expansionBytes: Int?
    private var tail: SessionTranscriptPage?
    private var earlier: [SessionTranscriptPage] = []
    private var bridge: [SessionTranscriptPage] = []
    private var chunks: [ChunkSlot: LoadedText] = [:]

    public init(earlierLimit: Int? = nil, expansionBytes: Int? = nil) {
        self.earlierLimit = earlierLimit
        self.expansionBytes = expansionBytes
    }

    public var older: String? { (earlier.first ?? tail)?.window.older }
    public var atHistoryLimit: Bool { earlierLimit.map { earlier.count >= $0 } ?? false }

    public func isSameSource(as page: SessionTranscriptPage) -> Bool {
        guard let tail, tail.window.sourceGen == page.window.sourceGen else { return false }
        switch (tail.sourceState, page.sourceState) {
        case (.noConversation, .noConversation), (.read, .read), (.factsOnly, .factsOnly): return true
        default: return false
        }
    }

    /// Returns whether previously loaded history had to be dropped.
    @discardableResult
    public mutating func replaceTail(_ page: SessionTranscriptPage) -> Bool {
        if case .unreadable = page.sourceState { return false }
        let hadHistory = !earlier.isEmpty
        if let tail {
            if !isSameSource(as: page) {
                discardHistory()
            } else if hadHistory, tail.window.older != page.window.older {
                let keys = Set(page.turns.lazy.flatMap(\.items).map(\.key))
                func overlaps(_ page: SessionTranscriptPage) -> Bool {
                    page.turns.lazy.flatMap(\.items).contains { keys.contains($0.key) }
                }
                // Do not splice disconnected history into a new tail or keep a
                // background archive of every replacement page.
                if earlier.contains(where: overlaps) {
                    bridge.removeAll()
                } else if bridge.count < 8, overlaps(tail) {
                    bridge.append(tail)
                } else {
                    earlier.removeAll()
                    bridge.removeAll()
                }
            }
        }
        tail = page
        pruneChunks()
        return hadHistory && earlier.isEmpty
    }

    public mutating func prepend(_ page: SessionTranscriptPage, before cursor: String) -> Bool {
        guard older == cursor, page.window.older != cursor, !atHistoryLimit else { return false }
        if case .unreadable = page.sourceState { return false }
        earlier.insert(page, at: 0)
        return true
    }

    public mutating func discardHistory() {
        earlier.removeAll()
        bridge.removeAll()
        chunks.removeAll()
    }

    fileprivate struct ChunkSlot: Hashable, Sendable {
        enum Field: CaseIterable, Sendable { case body, input, output }

        let item: ChatItemKey
        let field: Field
    }

    public struct ChunkRequest: Equatable, Sendable {
        fileprivate let slot: ChunkSlot
        public let token: String
        fileprivate let offset: UInt64
        fileprivate let preview: TranscriptText

        public static func == (lhs: Self, rhs: Self) -> Bool {
            lhs.slot == rhs.slot && lhs.token == rhs.token && lhs.offset == rhs.offset &&
                lhs.preview.matchesPreview(rhs.preview)
        }
    }

    public func nextChunk(for key: ChatItemKey) -> ChunkRequest? {
        let items = pages.reversed().lazy.flatMap(\.turns).flatMap(\.items)
        guard let item = items.first(where: { $0.key.chatKey == key }) else { return nil }
        // The tool row has one Load more button for both payloads.
        for field in ChunkSlot.Field.allCases {
            let slot = ChunkSlot(item: key, field: field)
            guard let preview = item.content.text(field) else { continue }
            let (text, more) = chunks[slot].map { ($0.text, $0.more) } ?? (preview.text, preview.more)
            if let more {
                return ChunkRequest(slot: slot, token: more, offset: UInt64(text.utf8.count), preview: preview)
            }
        }
        return nil
    }

    public enum AppendResult: Sendable { case applied, stale, invalid, full }

    public mutating func append(_ chunk: TranscriptItemChunk, for request: ChunkRequest) -> AppendResult {
        guard nextChunk(for: request.slot.item) == request else { return .stale }
        let preview = request.preview
        let length = chunk.text.utf8.count
        let (end, overflow) = chunk.offset.addingReportingOverflow(UInt64(length))
        guard chunk.offset == request.offset, chunk.totalBytes == preview.totalBytes,
              length > 0, !overflow, end <= chunk.totalBytes, chunk.more != request.token,
              (chunk.more != nil) == (end < chunk.totalBytes) else { return .invalid }

        let loaded = chunks[request.slot]
        if let expansionBytes {
            let retained = chunks.values.reduce(0) { $0 + $1.text.utf8.count }
            let added = length + (loaded == nil ? preview.text.utf8.count : 0)
            guard retained + added <= expansionBytes else { return .full }
        }
        chunks[request.slot] = LoadedText(preview: preview, text: (loaded?.text ?? preview.text) + chunk.text, more: chunk.more)
        return .applied
    }

    private struct LoadedText: Sendable {
        let preview: TranscriptText
        let text: String
        let more: String?
    }

    private var pages: [SessionTranscriptPage] {
        earlier + bridge + (tail.map { [$0] } ?? [])
    }

    private mutating func pruneChunks() {
        guard !chunks.isEmpty else { return }
        let keys = Set(chunks.keys.map(\.item))
        var newest: [ChatItemKey: TranscriptItemContent] = [:]
        for item in pages.lazy.flatMap(\.turns).flatMap(\.items) {
            let key = item.key.chatKey
            if keys.contains(key) { newest[key] = item.content }
        }
        chunks = chunks.filter { slot, loaded in
            newest[slot.item]?.text(slot.field)?.matchesPreview(loaded.preview) == true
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

    public var transcript: ChatTranscript? {
        guard let tail else { return nil }
        let pages = pages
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
                    guard !fragment.items.isEmpty else { continue }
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
            if let loaded = chunks[ChunkSlot(item: key, field: field)], loaded.preview.matchesPreview(wire) {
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
        case "read", "read_file", "view", "glob", "grep", "ls", "list_files", "search", "search_query", "web_search",
             "find", "list_dir", "view_file", "view_file_outline", "view_code_item", "list_directory", "grep_search",
             "find_by_name", "websearch", "webfetch":
            .reads
        case "edit", "edit_file", "write", "write_file", "apply_patch", "multi_edit", "multiedit", "str_replace",
             "file", "file_change", "notebookedit", "write_to_file", "replace_file_content", "multi_replace_file_content":
            .edits
        case "bash", "shell", "exec", "exec_command", "run_command", "terminal", "powershell", "command", "functions.exec_command":
            .runs
        default:
            .other
        }
    }
}

private extension TranscriptItemContent {
    func text(_ field: SessionTranscriptWindow.ChunkSlot.Field) -> TranscriptText? {
        switch (self, field) {
        case (.request(_, let body), .body), (.message(_, let body), .body), (.thought(let body), .body): body
        case (.tool(_, _, let input, _), .input): input
        case (.tool(_, _, _, let output), .output): output
        default: nil
        }
    }
}

private extension TranscriptText {
    func matchesPreview(_ other: Self) -> Bool {
        // String equality can equate different UTF-8 byte sequences.
        totalBytes == other.totalBytes && more == other.more && text.utf8.elementsEqual(other.text.utf8)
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
