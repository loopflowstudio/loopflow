import Foundation

/// The host assembles pages and owns their cursors. Chat renders this window in order.
public struct ChatTranscript: Equatable, Sendable {
    public let source: ChatSource
    public let hasOlder: Bool
    public let turns: [ChatTurn]

    public init(source: ChatSource, hasOlder: Bool = false, turns: [ChatTurn] = []) {
        self.source = source
        self.hasOlder = hasOlder
        self.turns = turns
    }

    var emptyTitle: String? {
        switch source {
        case .noConversation: "No conversation yet"
        case .read where turns.isEmpty: "No messages yet"
        default: nil
        }
    }
}

public enum ChatSource: Equatable, Sendable {
    case noConversation
    case read
    case factsOnly(reason: String, turnCount: Int)
    case unreadable(reason: String)
}

public struct ChatTurn: Equatable, Sendable {
    public enum State: Equatable, Sendable { case running, ended, interrupted }

    /// Nil when the window starts after this turn's opening record.
    public let key: ChatItemKey?
    public let conversation: ChatConversation
    public let state: State
    public let items: [ChatItem]

    public init(key: ChatItemKey?, conversation: ChatConversation, state: State, items: [ChatItem]) {
        self.key = key
        self.conversation = conversation
        self.state = state
        self.items = items
    }
}

public struct ChatConversation: Hashable, Sendable {
    public let harness: String
    public let agentSessionID: String

    public init(harness: String, agentSessionID: String) {
        self.harness = harness
        self.agentSessionID = agentSessionID
    }
}

public struct ChatItem: Equatable, Sendable, Identifiable {
    public enum RequestSource: Equatable, Sendable { case person, injected }
    public enum ToolEffect: Equatable, Sendable { case reads, runs, edits, other }
    public enum ToolStatus: Equatable, Sendable { case pending, running, completed, failed, interrupted }

    public enum Content: Equatable, Sendable {
        case request(from: RequestSource, body: ChatText)
        case message(body: ChatText)
        case thought(body: ChatText)
        case tool(name: String, effect: ToolEffect, status: ToolStatus, input: ChatText?, output: ChatText?, duration: Duration?)
        case omittedRecord(reason: String, sourceBytes: UInt64)
    }

    public let key: ChatItemKey
    public let at: String?
    public let content: Content

    public var id: ChatItemKey { key }

    public init(key: ChatItemKey, at: String? = nil, content: Content) {
        self.key = key
        self.at = at
        self.content = content
    }
}

/// An opaque row identity. A client can compare it but never interprets its parts.
public struct ChatItemKey: Hashable, Sendable {
    private let sourceGen: String
    private let recordLocator: String
    private let partOrdinal: UInt32

    public init(sourceGen: String, recordLocator: String, partOrdinal: UInt32) {
        self.sourceGen = sourceGen
        self.recordLocator = recordLocator
        self.partOrdinal = partOrdinal
    }
}

public struct ChatText: Equatable, Sendable {
    public let text: String
    public let totalBytes: UInt64
    public let hasMore: Bool

    var omittedBytes: UInt64 {
        let shown = UInt64(text.utf8.count)
        return totalBytes > shown ? totalBytes - shown : 0
    }

    public init(_ text: String, totalBytes: UInt64? = nil, hasMore: Bool = false) {
        self.text = text
        self.totalBytes = totalBytes ?? UInt64(text.utf8.count)
        self.hasMore = hasMore
    }
}

public enum ChatDensity: String, CaseIterable, Sendable {
    case all = "All"
    case compact = "Compact"
    case zen = "Zen"
}
