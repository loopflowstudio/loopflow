public struct SessionTranscriptPage: Codable, Equatable, Sendable {
    public let sessionId: String
    public let session: TranscriptSession
    public let conversation: TranscriptConversation?

    private enum CodingKeys: String, CodingKey, CaseIterable { case sessionId = "session_id", session, conversation }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        sessionId = try fields.decode(String.self, forKey: .sessionId)
        session = try fields.decode(TranscriptSession.self, forKey: .session)
        conversation = try fields.decode(TranscriptConversation?.self, forKey: .conversation)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(sessionId, forKey: .sessionId)
        try fields.encode(session, forKey: .session)
        try fields.encode(conversation, forKey: .conversation)
    }
}

public struct TranscriptSession: Codable, Equatable, Sendable {
    public let interactive: Bool
    public let title: String
    public let skill: String?
    public let endedAt: UnixSeconds?
    public let agent: HarnessModel?
    public let modelSwitch: ModelSwitchCapability?

    public var isHeadless: Bool { !interactive }
    public var isEnded: Bool { endedAt != nil }
    var isEndedHeadless: Bool { isHeadless && isEnded }

    public var headlessTitle: String? {
        guard isHeadless else { return nil }
        if let skill, skill != title { return "\(skill) · \(title)" }
        return title
    }

    public init(
        interactive: Bool, title: String, skill: String?, endedAt: UnixSeconds?,
        agent: HarnessModel?, modelSwitch: ModelSwitchCapability?
    ) {
        self.interactive = interactive
        self.title = title
        self.skill = skill
        self.endedAt = endedAt
        self.agent = agent
        self.modelSwitch = modelSwitch
    }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case interactive, title, skill, endedAt = "ended_at", agent, modelSwitch = "model_switch"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        interactive = try fields.decode(Bool.self, forKey: .interactive)
        title = try fields.decode(String.self, forKey: .title)
        skill = try fields.decode(String?.self, forKey: .skill)
        endedAt = try fields.decode(UnixSeconds?.self, forKey: .endedAt)
        agent = try fields.decode(HarnessModel?.self, forKey: .agent)
        modelSwitch = try fields.decode(ModelSwitchCapability?.self, forKey: .modelSwitch)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(interactive, forKey: .interactive)
        try fields.encode(title, forKey: .title)
        try fields.encode(skill, forKey: .skill)
        try fields.encode(endedAt, forKey: .endedAt)
        try fields.encode(agent, forKey: .agent)
        try fields.encode(modelSwitch, forKey: .modelSwitch)
    }
}

public struct TranscriptConversation: Codable, Equatable, Sendable {
    public let harness: String?
    public let agentSessionId: AgentSessionId
    public let retention: TranscriptRetention
    public let window: TranscriptWindow
    public let content: TranscriptContent

    var readTurns: [TranscriptTurn] {
        if case .read(let turns) = content { return turns }
        return []
    }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case harness, agentSessionId = "agent_session_id", retention, window, content
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        harness = try fields.decode(String?.self, forKey: .harness)
        agentSessionId = try fields.decode(AgentSessionId.self, forKey: .agentSessionId)
        retention = try fields.decode(TranscriptRetention.self, forKey: .retention)
        window = try fields.decode(TranscriptWindow.self, forKey: .window)
        content = try fields.decode(TranscriptContent.self, forKey: .content)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(harness, forKey: .harness)
        try fields.encode(agentSessionId, forKey: .agentSessionId)
        try fields.encode(retention, forKey: .retention)
        try fields.encode(window, forKey: .window)
        try fields.encode(content, forKey: .content)
    }
}

public enum TranscriptContent: Codable, Equatable, Sendable {
    case read(turns: [TranscriptTurn])
    case factsOnly(reason: String, facts: [TranscriptTurnFact])
    case unreadable(reason: String, facts: [TranscriptTurnFact])

    private enum CodingKeys: String, CodingKey { case kind, turns, reason, facts }
    private enum Kind: String, Codable { case read, factsOnly = "facts_only", unreadable }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try fields.decode(Kind.self, forKey: .kind)
        switch kind {
        case .read:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .turns])
            self = .read(turns: try fields.decode([TranscriptTurn].self, forKey: .turns))
        case .factsOnly, .unreadable:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .reason, .facts])
            let reason = try fields.decode(String.self, forKey: .reason)
            let facts = try fields.decode([TranscriptTurnFact].self, forKey: .facts)
            self = kind == .factsOnly ? .factsOnly(reason: reason, facts: facts) : .unreadable(reason: reason, facts: facts)
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .read(let turns):
            try fields.encode(Kind.read, forKey: .kind)
            try fields.encode(turns, forKey: .turns)
        case .factsOnly(let reason, let facts), .unreadable(let reason, let facts):
            let kind: Kind = if case .factsOnly = self { .factsOnly } else { .unreadable }
            try fields.encode(kind, forKey: .kind)
            try fields.encode(reason, forKey: .reason)
            try fields.encode(facts, forKey: .facts)
        }
    }
}

public struct TranscriptTurnFact: Codable, Equatable, Sendable {
    public let turn: String
    public let startedAt: UnixSeconds?
    public let settledAt: UnixSeconds?
    public let status: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case turn, startedAt = "started_at", settledAt = "settled_at", status
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        turn = try fields.decode(String.self, forKey: .turn)
        startedAt = try fields.decode(UnixSeconds?.self, forKey: .startedAt)
        settledAt = try fields.decode(UnixSeconds?.self, forKey: .settledAt)
        status = try fields.decode(String?.self, forKey: .status)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(turn, forKey: .turn)
        try fields.encode(startedAt, forKey: .startedAt)
        try fields.encode(settledAt, forKey: .settledAt)
        try fields.encode(status, forKey: .status)
    }
}

public struct TranscriptRetention: Codable, Equatable, Sendable {
    public let path: String?
    public let policy: TranscriptRetentionPolicy
    public let expiresAfter: UnixSeconds?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case path, policy, expiresAfter = "expires_after"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        path = try fields.decode(String?.self, forKey: .path)
        policy = try fields.decode(TranscriptRetentionPolicy.self, forKey: .policy)
        expiresAfter = try fields.decode(UnixSeconds?.self, forKey: .expiresAfter)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(path, forKey: .path)
        try fields.encode(policy, forKey: .policy)
        try fields.encode(expiresAfter, forKey: .expiresAfter)
    }
}

public enum TranscriptRetentionPolicy: Codable, Equatable, Sendable {
    case kept
    case claudeCleanup(days: UInt32, settings: String?)

    private enum CodingKeys: String, CodingKey { case kind, days, settings }
    private enum Kind: String, Codable { case kept, claudeCleanup = "claude_cleanup" }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .kept:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .kept
        case .claudeCleanup:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .days, .settings])
            self = .claudeCleanup(days: try fields.decode(UInt32.self, forKey: .days),
                                  settings: try fields.decode(String?.self, forKey: .settings))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .kept: try fields.encode(Kind.kept, forKey: .kind)
        case .claudeCleanup(let days, let settings):
            try fields.encode(Kind.claudeCleanup, forKey: .kind)
            try fields.encode(days, forKey: .days)
            try fields.encode(settings, forKey: .settings)
        }
    }
}

public struct TranscriptWindow: Codable, Equatable, Sendable {
    public let sourceGen: String
    public let older: String?
    public let trailingPartial: Bool
    public let sourceBytes: UInt64?
    public let lastWrittenAt: UnixSeconds?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case sourceGen = "source_gen", older, trailingPartial = "trailing_partial"
        case sourceBytes = "source_bytes", lastWrittenAt = "last_written_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        sourceGen = try fields.decode(String.self, forKey: .sourceGen)
        older = try fields.decode(String?.self, forKey: .older)
        trailingPartial = try fields.decode(Bool.self, forKey: .trailingPartial)
        sourceBytes = try fields.decode(UInt64?.self, forKey: .sourceBytes)
        lastWrittenAt = try fields.decode(UnixSeconds?.self, forKey: .lastWrittenAt)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(sourceGen, forKey: .sourceGen)
        try fields.encode(older, forKey: .older)
        try fields.encode(trailingPartial, forKey: .trailingPartial)
        try fields.encode(sourceBytes, forKey: .sourceBytes)
        try fields.encode(lastWrittenAt, forKey: .lastWrittenAt)
    }
}

public struct TranscriptTurn: Codable, Equatable, Sendable {
    public let key: TranscriptItemKey?
    public let id: String?
    public let state: TranscriptTurnState
    public let startedAt: ProviderTimestamp?
    public let endedAt: ProviderTimestamp?
    public let model: String?
    public let usage: TokenUsage?
    public let provenance: TranscriptTurnProvenance?
    public let items: [TranscriptItem]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case key, id, state, startedAt = "started_at", endedAt = "ended_at"
        case model, usage, provenance, items
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        key = try fields.decode(TranscriptItemKey?.self, forKey: .key)
        id = try fields.decode(String?.self, forKey: .id)
        state = try fields.decode(TranscriptTurnState.self, forKey: .state)
        startedAt = try fields.decode(ProviderTimestamp?.self, forKey: .startedAt)
        endedAt = try fields.decode(ProviderTimestamp?.self, forKey: .endedAt)
        model = try fields.decode(String?.self, forKey: .model)
        usage = try fields.decode(TokenUsage?.self, forKey: .usage)
        provenance = try fields.decode(TranscriptTurnProvenance?.self, forKey: .provenance)
        items = try fields.decode([TranscriptItem].self, forKey: .items)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(key, forKey: .key)
        try fields.encode(id, forKey: .id)
        try fields.encode(state, forKey: .state)
        try fields.encode(startedAt, forKey: .startedAt)
        try fields.encode(endedAt, forKey: .endedAt)
        try fields.encode(model, forKey: .model)
        try fields.encode(usage, forKey: .usage)
        try fields.encode(provenance, forKey: .provenance)
        try fields.encode(items, forKey: .items)
    }
}

public enum TranscriptTurnState: String, Codable, Sendable { case running, ended, interrupted }

public enum TranscriptTurnProvenance: Codable, Equatable, Sendable {
    case continued
    case retried(step: String, reason: String)

    private enum CodingKeys: String, CodingKey { case kind, step, reason }
    private enum Kind: String, Codable { case continued, retried }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .continued:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .continued
        case .retried:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .step, .reason])
            self = .retried(step: try fields.decode(String.self, forKey: .step),
                            reason: try fields.decode(String.self, forKey: .reason))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .continued:
            try fields.encode(Kind.continued, forKey: .kind)
        case .retried(let step, let reason):
            try fields.encode(Kind.retried, forKey: .kind)
            try fields.encode(step, forKey: .step)
            try fields.encode(reason, forKey: .reason)
        }
    }
}

/// Identity is independent of the text a tool may add to the item later.
public struct TranscriptItemKey: Codable, Hashable, Sendable {
    public let sourceGen: String
    public let recordLocator: String
    public let partOrdinal: UInt32

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case sourceGen = "source_gen", recordLocator = "record_locator", partOrdinal = "part_ordinal"
    }

    public init(sourceGen: String, recordLocator: String, partOrdinal: UInt32) {
        self.sourceGen = sourceGen
        self.recordLocator = recordLocator
        self.partOrdinal = partOrdinal
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        sourceGen = try fields.decode(String.self, forKey: .sourceGen)
        recordLocator = try fields.decode(String.self, forKey: .recordLocator)
        partOrdinal = try fields.decode(UInt32.self, forKey: .partOrdinal)
    }
}

public struct TranscriptItem: Codable, Equatable, Sendable, Identifiable {
    public let key: TranscriptItemKey
    public let nativeId: String?
    public let at: ProviderTimestamp?
    public let content: TranscriptItemContent

    public var id: TranscriptItemKey { key }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case key, nativeId = "native_id", at, content
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        key = try fields.decode(TranscriptItemKey.self, forKey: .key)
        nativeId = try fields.decode(String?.self, forKey: .nativeId)
        at = try fields.decode(ProviderTimestamp?.self, forKey: .at)
        content = try fields.decode(TranscriptItemContent.self, forKey: .content)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(key, forKey: .key)
        try fields.encode(nativeId, forKey: .nativeId)
        try fields.encode(at, forKey: .at)
        try fields.encode(content, forKey: .content)
    }
}

public enum TranscriptItemContent: Codable, Equatable, Sendable {
    case request(from: TranscriptRequestSource, body: TranscriptText)
    case message(phase: String?, body: TranscriptText)
    case thought(body: TranscriptText)
    case tool(name: String, effect: TranscriptToolEffect, status: TranscriptToolStatus,
              subject: TranscriptToolSubject?, input: TranscriptText?,
              output: TranscriptText?, durationMs: UInt64?, exitCode: Int64? = nil, workingDirectory: String?)
    case omittedRecord(reason: String, sourceBytes: UInt64)

    private enum CodingKeys: String, CodingKey {
        case kind, from, body, phase, name, effect, status, subject, input, output, reason, sourceBytes = "source_bytes"
        case durationMs = "duration_ms", exitCode = "exit_code", workingDirectory = "working_directory"
    }
    private enum Kind: String, Codable {
        case request, message, thought, tool, omittedRecord = "omitted_record"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .request:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .from, .body])
            self = .request(from: try fields.decode(TranscriptRequestSource.self, forKey: .from),
                            body: try fields.decode(TranscriptText.self, forKey: .body))
        case .message:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .phase, .body])
            self = .message(phase: try fields.decode(String?.self, forKey: .phase),
                            body: try fields.decode(TranscriptText.self, forKey: .body))
        case .thought:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .body])
            self = .thought(body: try fields.decode(TranscriptText.self, forKey: .body))
        case .tool:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .name, .effect, .status, .subject, .input, .output, .durationMs, .exitCode, .workingDirectory])
            self = .tool(name: try fields.decode(String.self, forKey: .name),
                         effect: try fields.decode(TranscriptToolEffect.self, forKey: .effect),
                         status: try fields.decode(TranscriptToolStatus.self, forKey: .status),
                         subject: try fields.decode(TranscriptToolSubject?.self, forKey: .subject),
                         input: try fields.decode(TranscriptText?.self, forKey: .input),
                         output: try fields.decode(TranscriptText?.self, forKey: .output),
                         durationMs: try fields.decode(UInt64?.self, forKey: .durationMs),
                         exitCode: try fields.decode(Int64?.self, forKey: .exitCode),
                         workingDirectory: try fields.decode(String?.self, forKey: .workingDirectory))
        case .omittedRecord:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .reason, .sourceBytes])
            self = .omittedRecord(reason: try fields.decode(String.self, forKey: .reason),
                                  sourceBytes: try fields.decode(UInt64.self, forKey: .sourceBytes))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .request(let from, let body):
            try fields.encode(Kind.request, forKey: .kind)
            try fields.encode(from, forKey: .from)
            try fields.encode(body, forKey: .body)
        case .message(let phase, let body):
            try fields.encode(Kind.message, forKey: .kind)
            try fields.encode(phase, forKey: .phase)
            try fields.encode(body, forKey: .body)
        case .thought(let body):
            try fields.encode(Kind.thought, forKey: .kind)
            try fields.encode(body, forKey: .body)
        case .tool(let name, let effect, let status, let subject, let input, let output, let durationMs, let exitCode, let workingDirectory):
            try fields.encode(Kind.tool, forKey: .kind)
            try fields.encode(name, forKey: .name)
            try fields.encode(effect, forKey: .effect)
            try fields.encode(status, forKey: .status)
            try fields.encode(subject, forKey: .subject)
            try fields.encode(input, forKey: .input)
            try fields.encode(output, forKey: .output)
            try fields.encode(durationMs, forKey: .durationMs)
            try fields.encode(exitCode, forKey: .exitCode)
            try fields.encode(workingDirectory, forKey: .workingDirectory)
        case .omittedRecord(let reason, let sourceBytes):
            try fields.encode(Kind.omittedRecord, forKey: .kind)
            try fields.encode(reason, forKey: .reason)
            try fields.encode(sourceBytes, forKey: .sourceBytes)
        }
    }
}

public enum TranscriptRequestSource: String, Codable, Sendable { case person, injected }
public enum TranscriptToolEffect: String, Codable, Sendable { case reads, runs, edits, other }
public enum TranscriptToolStatus: String, Codable, Sendable { case pending, running, completed, failed, interrupted }

public struct TranscriptToolSubject: Codable, Equatable, Sendable {
    public enum Kind: String, Codable, Sendable { case file, command, query, url }

    public let kind: Kind
    public let text: String

    private enum CodingKeys: String, CodingKey, CaseIterable { case kind, text }

    public init(kind: Kind, text: String) {
        self.kind = kind
        self.text = text
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        kind = try fields.decode(Kind.self, forKey: .kind)
        text = try fields.decode(String.self, forKey: .text)
    }
}

public struct TranscriptText: Codable, Equatable, Sendable {
    public let text: String
    public let totalBytes: UInt64
    public let more: String?

    private enum CodingKeys: String, CodingKey, CaseIterable { case text, totalBytes = "total_bytes", more }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        text = try fields.decode(String.self, forKey: .text)
        totalBytes = try fields.decode(UInt64.self, forKey: .totalBytes)
        more = try fields.decode(String?.self, forKey: .more)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(text, forKey: .text)
        try fields.encode(totalBytes, forKey: .totalBytes)
        try fields.encode(more, forKey: .more)
    }
}

public struct TranscriptItemChunk: Codable, Equatable, Sendable {
    public let offset: UInt64
    public let text: String
    public let totalBytes: UInt64
    public let more: String?

    private enum CodingKeys: String, CodingKey, CaseIterable { case offset, text, totalBytes = "total_bytes", more }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        offset = try fields.decode(UInt64.self, forKey: .offset)
        text = try fields.decode(String.self, forKey: .text)
        totalBytes = try fields.decode(UInt64.self, forKey: .totalBytes)
        more = try fields.decode(String?.self, forKey: .more)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(offset, forKey: .offset)
        try fields.encode(text, forKey: .text)
        try fields.encode(totalBytes, forKey: .totalBytes)
        try fields.encode(more, forKey: .more)
    }
}
