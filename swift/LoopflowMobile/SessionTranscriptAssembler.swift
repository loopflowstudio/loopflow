import Loopflow

/// The contiguous page window and the text a reader has expanded in it.
struct SessionTranscriptAssembler: Sendable {
    static let earlierLimit = 8
    static let expansionBytes = 2 * 1024 * 1024

    private(set) var tail: SessionTranscriptPage?
    private var earlier: [SessionTranscriptPage] = []
    private var expanded: [Slot: Expansion] = [:]

    var older: String? { (earlier.first ?? tail)?.window.older }
    var atHistoryLimit: Bool { earlier.count >= Self.earlierLimit }
    private var pages: [SessionTranscriptPage] { earlier + [tail].compactMap { $0 } }

    /// A changed generation invalidates history. A sliding tail may also stop
    /// touching the pages we fetched. Never draw the unfilled gap as a seam.
    @discardableResult
    mutating func replaceTail(_ page: SessionTranscriptPage) -> Bool {
        let hadHistory = !earlier.isEmpty
        if let tail {
            if tail.window.sourceGen != page.window.sourceGen {
                discardHistory()
            } else if hadHistory, !Self.touchesHistory(page, previous: tail, earlier: earlier) {
                earlier.removeAll()
            }
        }
        tail = page
        pruneExpansions()
        return hadHistory && earlier.isEmpty
    }

    private static func touchesHistory(
        _ page: SessionTranscriptPage, previous: SessionTranscriptPage, earlier: [SessionTranscriptPage]
    ) -> Bool {
        if page.window.older == previous.window.older { return true }
        let keys = Set(page.turns.lazy.flatMap(\.items).map(\.key))
        if let first = previous.turns.lazy.flatMap(\.items).first?.key, keys.contains(first) { return true }
        return earlier.contains { $0.turns.lazy.flatMap(\.items).contains { keys.contains($0.key) } }
    }

    mutating func prepend(_ page: SessionTranscriptPage, before cursor: String) -> Bool {
        guard older == cursor, page.window.older != cursor, !atHistoryLimit else { return false }
        earlier.insert(page, at: 0)
        pruneExpansions()
        return true
    }

    mutating func discardHistory() {
        earlier.removeAll()
        expanded.removeAll()
    }

    struct ChunkRequest: Equatable, Sendable {
        fileprivate let slot: Slot
        let token: String
        fileprivate let offset: UInt64
    }

    fileprivate enum Field: Sendable { case body, input, output }

    fileprivate struct Slot: Hashable, Sendable {
        let item: ChatItemKey
        let field: Field
    }

    private struct Expansion: Sendable {
        let base: TranscriptText
        var text: String
        var more: String?
        var totalBytes: UInt64
    }

    private var items: [ChatItemKey: TranscriptItem] {
        Dictionary(pages.lazy.flatMap(\.turns).flatMap(\.items).map { (Self.key($0.key), $0) },
                   uniquingKeysWith: { _, newer in newer })
    }

    func more(_ key: ChatItemKey) -> ChunkRequest? {
        guard let item = items[key] else { return nil }
        // The shared tool row has one Load more button for both payloads.
        for field: Field in [.body, .input, .output] {
            let slot = Slot(item: key, field: field)
            if let present = expanded[slot] {
                if let token = present.more {
                    return ChunkRequest(slot: slot, token: token, offset: UInt64(present.text.utf8.count))
                }
            } else if let body = item.content.text(field), let token = body.more {
                return ChunkRequest(slot: slot, token: token, offset: UInt64(body.text.utf8.count))
            }
        }
        return nil
    }

    enum AppendResult { case applied, stale, invalid, full }

    mutating func append(_ chunk: TranscriptItemChunk, for request: ChunkRequest) -> AppendResult {
        guard more(request.slot.item) == request,
              let base = items[request.slot.item]?.content.text(request.slot.field) else { return .stale }
        let end = chunk.offset.addingReportingOverflow(UInt64(chunk.text.utf8.count))
        guard chunk.offset == request.offset, !chunk.text.isEmpty, !end.overflow,
              end.partialValue <= chunk.totalBytes, chunk.more != request.token,
              (chunk.more != nil) == (end.partialValue < chunk.totalBytes) else { return .invalid }

        let bytes = expanded.values.reduce(0) { $0 + $1.text.utf8.count }
        let previous = expanded[request.slot]
        let added = chunk.text.utf8.count + (previous == nil ? base.text.utf8.count : 0)
        guard bytes + added <= Self.expansionBytes else { return .full }
        expanded[request.slot] = Expansion(base: base, text: (previous?.text ?? base.text) + chunk.text,
                                            more: chunk.more, totalBytes: chunk.totalBytes)
        return .applied
    }

    private mutating func pruneExpansions() {
        guard !expanded.isEmpty else { return }
        let items = items
        expanded = expanded.filter { items[$0.key.item]?.content.text($0.key.field) == $0.value.base }
    }

    private struct Turn {
        let conversation: ChatConversation
        let sourceGen: String
        let id: String?
        let key: ChatItemKey?
        var state: ChatTurn.State
        var items: [ChatItemKey]
    }

    var transcript: ChatTranscript? {
        guard let tail else { return nil }
        let source: ChatSource = switch tail.sourceState {
        case .noConversation: .noConversation
        case .read: .read
        case .factsOnly(let reason, let facts): .factsOnly(reason: reason, turnCount: facts.count)
        case .unreadable(let reason, _): .unreadable(reason: reason)
        }
        var turns: [Turn] = []
        var seen: Set<ChatItemKey> = []
        for page in pages {
            guard let thread = page.agentSessionId, let harness = page.harness else { continue }
            let conversation = ChatConversation(harness: harness, agentSessionID: thread.rawValue)
            for turn in page.turns {
                let keys = turn.items.map { Self.key($0.key) }.filter { seen.insert($0).inserted }
                let key = turn.key.map(Self.key)
                let state: ChatTurn.State = switch turn.state {
                case .running: .running
                case .ended: .ended
                case .interrupted: .interrupted
                }
                if let last = turns.last, last.conversation == conversation, last.sourceGen == page.window.sourceGen,
                   (key != nil && key == last.key) ||
                    ((turn.continuation || key == nil) && (last.id == turn.id || last.id == nil || turn.id == nil)) {
                    turns[turns.count - 1].state = state
                    turns[turns.count - 1].items.append(contentsOf: keys)
                } else if !keys.isEmpty {
                    turns.append(Turn(conversation: conversation, sourceGen: page.window.sourceGen, id: turn.id,
                                      key: key, state: state, items: keys))
                }
            }
        }
        let newest = items
        return ChatTranscript(source: source, hasOlder: older != nil, turns: turns.map { turn in
            ChatTurn(key: turn.key, conversation: turn.conversation, state: turn.state,
                     items: turn.items.compactMap { newest[$0].map(project) })
        })
    }

    private static func key(_ key: TranscriptItemKey) -> ChatItemKey {
        ChatItemKey(sourceGen: key.sourceGen, recordLocator: key.recordLocator, partOrdinal: key.partOrdinal)
    }

    private func project(_ item: TranscriptItem) -> ChatItem {
        let key = Self.key(item.key)
        func text(_ body: TranscriptText, _ field: Field = .body) -> ChatText {
            if let expansion = expanded[Slot(item: key, field: field)] {
                return ChatText(expansion.text, totalBytes: expansion.totalBytes, hasMore: expansion.more != nil)
            }
            return ChatText(body.text, totalBytes: body.totalBytes, hasMore: body.more != nil)
        }
        let content: ChatItem.Content = switch item.content {
        case .request(let from, let body): .request(from: from == .person ? .person : .injected, body: text(body))
        case .message(_, let body): .message(body: text(body))
        case .thought(let body): .thought(body: text(body))
        case .tool(let name, let status, let input, let output):
            .tool(name: name, effect: Self.effect(name), status: Self.status(status),
                  input: input.map { text($0, .input) }, output: output.map { text($0, .output) }, duration: nil)
        case .omittedRecord(let reason, let bytes): .omittedRecord(reason: reason, sourceBytes: bytes)
        }
        return ChatItem(key: key, at: item.at, content: content)
    }

    static func effect(_ name: String) -> ChatItem.ToolEffect {
        switch name.lowercased() {
        case "read", "grep", "glob", "ls", "find", "list_dir", "read_file", "view_file",
             "view_file_outline", "view_code_item", "list_directory", "grep_search", "find_by_name",
             "search", "websearch", "webfetch", "web_search": .reads
        case "command", "bash", "exec", "exec_command", "functions.exec_command", "run_command", "shell": .runs
        case "file", "file_change", "edit", "write", "apply_patch", "notebookedit",
             "write_file", "write_to_file", "replace_file_content", "multi_replace_file_content": .edits
        default: .other
        }
    }

    private static func status(_ status: TranscriptToolStatus) -> ChatItem.ToolStatus {
        switch status {
        case .pending: .pending
        case .running: .running
        case .completed: .completed
        case .failed: .failed
        case .interrupted: .interrupted
        }
    }
}

private extension TranscriptItemContent {
    func text(_ field: SessionTranscriptAssembler.Field) -> TranscriptText? {
        switch (self, field) {
        case (.request(_, let body), .body), (.message(_, let body), .body), (.thought(let body), .body): body
        case (.tool(_, _, let input, _), .input): input
        case (.tool(_, _, _, let output), .output): output
        default: nil
        }
    }
}
