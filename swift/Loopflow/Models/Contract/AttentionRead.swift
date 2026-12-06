/// Derived from this Machine's evidence, never a separately stored queue.
public struct AttentionList: Codable, Equatable, Sendable {
    public let machine: MachineRef
    public let observedAt: Int64
    public let items: [AttentionItem]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case machine, items
        case observedAt = "observed_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machine = try MachineRef.decodeContract(from: fields.superDecoder(forKey: .machine))
        observedAt = try fields.decode(Int64.self, forKey: .observedAt)
        items = try fields.decode([AttentionItem].self, forKey: .items)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try machine.encodeContract(to: fields.superEncoder(forKey: .machine))
        try fields.encode(observedAt, forKey: .observedAt)
        try fields.encode(items, forKey: .items)
    }
}

public struct AttentionItem: Codable, Equatable, Sendable {
    /// Stable for the target's lifetime and generation. Quota keys are
    /// account-scoped so readers can fold the same limit across Machines.
    public let key: String
    public let workId: WorkId?
    public let kind: AttentionItemKind
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case key, kind, sentence
        case workId = "work_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        key = try fields.decode(String.self, forKey: .key)
        workId = try fields.decode(WorkId?.self, forKey: .workId)
        kind = try fields.decode(AttentionItemKind.self, forKey: .kind)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(key, forKey: .key)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(kind, forKey: .kind)
        try fields.encode(sentence, forKey: .sentence)
    }
}

public enum AttentionItemKind: Codable, Equatable, Sendable {
    case waitingStop(stop: HumanStopPayload)
    case availableSession(session: SessionPresence)
    case blockedLanding(workspaceId: WorkspaceId, landing: LandingSummary)
    case quotaExhausted(accountId: String, limit: String, resetsAt: Int64?)

    private enum CodingKeys: String, CodingKey {
        case kind, stop, session, landing, limit
        case workspaceId = "workspace_id"
        case accountId = "account_id"
        case resetsAt = "resets_at"
    }

    private enum Kind: String, Codable {
        case waitingStop = "waiting_stop"
        case availableSession = "available_session"
        case blockedLanding = "blocked_landing"
        case quotaExhausted = "quota_exhausted"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .waitingStop:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .stop])
            self = .waitingStop(stop: try fields.decode(HumanStopPayload.self, forKey: .stop))
        case .availableSession:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .session])
            self = .availableSession(session: try fields.decode(SessionPresence.self, forKey: .session))
        case .blockedLanding:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .workspaceId, .landing])
            self = .blockedLanding(
                workspaceId: try fields.decode(WorkspaceId.self, forKey: .workspaceId),
                landing: try fields.decode(LandingSummary.self, forKey: .landing)
            )
        case .quotaExhausted:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .accountId, .limit, .resetsAt])
            self = .quotaExhausted(
                accountId: try fields.decode(String.self, forKey: .accountId),
                limit: try fields.decode(String.self, forKey: .limit),
                resetsAt: try fields.decode(Int64?.self, forKey: .resetsAt)
            )
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .waitingStop(stop):
            try fields.encode(Kind.waitingStop, forKey: .kind)
            try fields.encode(stop, forKey: .stop)
        case let .availableSession(session):
            try fields.encode(Kind.availableSession, forKey: .kind)
            try fields.encode(session, forKey: .session)
        case let .blockedLanding(workspaceId, landing):
            try fields.encode(Kind.blockedLanding, forKey: .kind)
            try fields.encode(workspaceId, forKey: .workspaceId)
            try fields.encode(landing, forKey: .landing)
        case let .quotaExhausted(accountId, limit, resetsAt):
            try fields.encode(Kind.quotaExhausted, forKey: .kind)
            try fields.encode(accountId, forKey: .accountId)
            try fields.encode(limit, forKey: .limit)
            try fields.encode(resetsAt, forKey: .resetsAt)
        }
    }
}
