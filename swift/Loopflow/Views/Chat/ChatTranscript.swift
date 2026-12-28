import Foundation

/// The host assembles pages and owns their cursors. Chat renders this window in order.
public struct ChatTranscript: Equatable, Sendable {
    public let source: ChatSource
    public let session: TranscriptSession?
    public let hasOlder: Bool
    public let turns: [ChatTurn]

    public init(source: ChatSource, session: TranscriptSession? = nil, hasOlder: Bool = false, turns: [ChatTurn] = []) {
        self.source = source
        self.session = session
        self.hasOlder = hasOlder
        self.turns = turns
    }

    /// Chat links see earlier tools only. Terminal links use the whole loaded window.
    public func toolWorkingDirectories(before key: ChatItemKey? = nil, limit: Int = 8) -> [String] {
        guard limit > 0 else { return [] }
        var directories: [String] = []
        var collecting = key == nil
        for turn in turns.reversed() {
            for item in turn.items.reversed() {
                if !collecting {
                    collecting = item.key == key
                    continue
                }
                guard case .tool(_, _, _, _, _, _, _, let directory?) = item.content,
                      !directories.contains(directory) else { continue }
                directories.append(directory)
                if directories.count == limit { return directories }
            }
        }
        return directories
    }

    /// The bounded suffix after an exact key, or nil when the window doesn't
    /// contain that key. An empty suffix is evidence that nothing was appended.
    func turns(after key: ChatItemKey) -> [(state: ChatTurn.State, items: ArraySlice<ChatItem>)]? {
        var suffix: [(ChatTurn.State, ArraySlice<ChatItem>)] = []
        for turn in turns.reversed() {
            if let index = turn.items.lastIndex(where: { $0.key == key }) {
                let remaining = turn.items[(index + 1)...]
                if !remaining.isEmpty { suffix.append((turn.state, remaining)) }
                return suffix.reversed()
            }
            suffix.append((turn.state, turn.items[...]))
        }
        return nil
    }
}

public enum ChatSource: Equatable, Sendable {
    case noConversation
    case read
    case factsOnly(reason: String, turnCount: Int)
    case unreadable(reason: String)
}

extension ChatItem {
    var isAgentMessage: Bool {
        if case .message = content { return true }
        return false
    }
}

public struct ChatTurn: Equatable, Sendable {
    public typealias State = TranscriptTurnState

    /// Nil when the window starts after this turn's opening record.
    public let key: ChatItemKey?
    public let conversation: ChatConversation
    public let state: State
    public let items: [ChatItem]
    public let startedAt: String?
    public let provenance: TranscriptTurnProvenance?

    public init(key: ChatItemKey?, conversation: ChatConversation, state: State, items: [ChatItem],
                startedAt: String? = nil, provenance: TranscriptTurnProvenance? = nil) {
        self.key = key
        self.conversation = conversation
        self.state = state
        self.items = items
        self.startedAt = startedAt
        self.provenance = provenance
    }
}

public struct ChatConversation: Hashable, Sendable {
    public let harness: String?
    public let agentSessionID: String

    public init(harness: String?, agentSessionID: String) {
        self.harness = harness
        self.agentSessionID = agentSessionID
    }
}

public struct ChatItem: Equatable, Sendable, Identifiable {
    public typealias RequestSource = TranscriptRequestSource
    public typealias ToolEffect = TranscriptToolEffect
    public typealias ToolStatus = TranscriptToolStatus

    public enum Content: Equatable, Sendable {
        case request(from: RequestSource, body: ChatText)
        case message(body: ChatText)
        case thought(body: ChatText)
        case tool(name: String, effect: ToolEffect, status: ToolStatus, subject: TranscriptToolSubject? = nil,
                  input: ChatText?, output: ChatText?, duration: Duration?, workingDirectory: String? = nil)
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
public typealias ChatItemKey = TranscriptItemKey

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

public enum ChatActivity: String, CaseIterable, Sendable {
    case grouped = "Grouped"
    case full = "Full"
    case essential = "Essential"
}

public extension UserDefaults {
    static let chatActivityKey = "chatActivity"

    func cycleChatActivity() {
        let current = string(forKey: Self.chatActivityKey).flatMap(ChatActivity.init(rawValue:)) ?? .grouped
        let next: ChatActivity = switch current {
        case .grouped: .full
        case .full: .essential
        case .essential: .grouped
        }
        set(next.rawValue, forKey: Self.chatActivityKey)
    }
}
