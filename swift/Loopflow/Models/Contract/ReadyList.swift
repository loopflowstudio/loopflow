/// Derived from this Machine's evidence, never a separately stored queue.
public struct ReadyList: Codable, Equatable, Sendable {
    public let machine: MachineRef
    public let observedAt: Int64
    public let items: [ReadyItem]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case machine, items
        case observedAt = "observed_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machine = try MachineRef.decodeContract(from: fields.superDecoder(forKey: .machine))
        observedAt = try fields.decode(Int64.self, forKey: .observedAt)
        items = try fields.decode([ReadyItem].self, forKey: .items)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try machine.encodeContract(to: fields.superEncoder(forKey: .machine))
        try fields.encode(observedAt, forKey: .observedAt)
        try fields.encode(items, forKey: .items)
    }
}

public struct ReadyItem: Codable, Equatable, Sendable {
    /// Stable for the target's lifetime and generation. Quota keys are
    /// account-scoped so readers can fold the same limit across Machines.
    public let key: String
    public let workId: WorkId?
    public let kind: ReadyItemKind
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case key, kind, sentence
        case workId = "work_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        key = try fields.decode(String.self, forKey: .key)
        workId = try fields.decode(WorkId?.self, forKey: .workId)
        kind = try fields.decode(ReadyItemKind.self, forKey: .kind)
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

public enum ReadyItemKind: Codable, Equatable, Sendable {
    case checkpoint(checkpoint: Checkpoint)
    case landingBlocked(workspaceId: WorkspaceId, landing: Landing)
    case quotaLimit(accountId: String, limit: String, resetsAt: Int64?)

    private enum CodingKeys: String, CodingKey {
        case kind, checkpoint, landing, limit
        case workspaceId = "workspace_id"
        case accountId = "account_id"
        case resetsAt = "resets_at"
    }

    private enum Kind: String, Codable {
        case checkpoint
        case landingBlocked = "landing_blocked"
        case quotaLimit = "quota_limit"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .checkpoint:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .checkpoint])
            self = .checkpoint(checkpoint: try fields.decode(Checkpoint.self, forKey: .checkpoint))
        case .landingBlocked:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .workspaceId, .landing])
            self = .landingBlocked(
                workspaceId: try fields.decode(WorkspaceId.self, forKey: .workspaceId),
                landing: try fields.decode(Landing.self, forKey: .landing)
            )
        case .quotaLimit:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .accountId, .limit, .resetsAt])
            self = .quotaLimit(
                accountId: try fields.decode(String.self, forKey: .accountId),
                limit: try fields.decode(String.self, forKey: .limit),
                resetsAt: try fields.decode(Int64?.self, forKey: .resetsAt)
            )
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .checkpoint(checkpoint):
            try fields.encode(Kind.checkpoint, forKey: .kind)
            try fields.encode(checkpoint, forKey: .checkpoint)
        case let .landingBlocked(workspaceId, landing):
            try fields.encode(Kind.landingBlocked, forKey: .kind)
            try fields.encode(workspaceId, forKey: .workspaceId)
            try fields.encode(landing, forKey: .landing)
        case let .quotaLimit(accountId, limit, resetsAt):
            try fields.encode(Kind.quotaLimit, forKey: .kind)
            try fields.encode(accountId, forKey: .accountId)
            try fields.encode(limit, forKey: .limit)
            try fields.encode(resetsAt, forKey: .resetsAt)
        }
    }
}
