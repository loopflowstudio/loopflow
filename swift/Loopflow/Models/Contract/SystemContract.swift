/// The reader's knowledge of one Machine, never a statement by that Machine
/// about its own availability.
public enum Remote<Value: Codable>: Codable {
    case live(value: Value)
    case cached(at: Int64, value: Value)
    case unreachable(machine: MachineRef, lastSeenAt: Int64?, reason: String)

    private enum CodingKeys: String, CodingKey {
        case kind, value, at, machine, reason
        case lastSeenAt = "last_seen_at"
    }

    private enum Kind: String, Codable {
        case live
        case cached
        case unreachable
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .live:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .value])
            self = .live(value: try fields.decode(Value.self, forKey: .value))
        case .cached:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .at, .value])
            self = .cached(
                at: try fields.decode(Int64.self, forKey: .at),
                value: try fields.decode(Value.self, forKey: .value)
            )
        case .unreachable:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .machine, .lastSeenAt, .reason])
            self = .unreachable(
                machine: try MachineRef.decodeContract(from: fields.superDecoder(forKey: .machine)),
                lastSeenAt: try fields.decode(Int64?.self, forKey: .lastSeenAt),
                reason: try fields.decode(String.self, forKey: .reason)
            )
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .live(value):
            try fields.encode(Kind.live, forKey: .kind)
            try fields.encode(value, forKey: .value)
        case let .cached(at, value):
            try fields.encode(Kind.cached, forKey: .kind)
            try fields.encode(at, forKey: .at)
            try fields.encode(value, forKey: .value)
        case let .unreachable(machine, lastSeenAt, reason):
            try fields.encode(Kind.unreachable, forKey: .kind)
            try machine.encodeContract(to: fields.superEncoder(forKey: .machine))
            try fields.encode(lastSeenAt, forKey: .lastSeenAt)
            try fields.encode(reason, forKey: .reason)
        }
    }
}

extension Remote: Equatable where Value: Equatable {}
extension Remote: Sendable where Value: Sendable {}

public struct ConfigExplain: Codable, Equatable, Sendable {
    public let key: String
    public let value: JSONValue?
    /// Invocation wins over Work declarations from leaf to Repo, followed by
    /// Git config at the Repo, My Work defaults, and finally builtin.
    public let layers: [ConfigLayer]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case key, value, layers
    }

    public init(key: String, value: JSONValue?, layers: [ConfigLayer]) {
        self.key = key
        self.value = value
        self.layers = layers
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        key = try fields.decode(String.self, forKey: .key)
        value = try fields.decode(JSONValue?.self, forKey: .value)
        layers = try fields.decode([ConfigLayer].self, forKey: .layers)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(key, forKey: .key)
        try fields.encode(value, forKey: .value)
        try fields.encode(layers, forKey: .layers)
    }
}

public struct ConfigLayer: Codable, Equatable, Sendable {
    public let source: ConfigLayerSource
    public let value: ConfigValue

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case source, value
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        source = try fields.decode(ConfigLayerSource.self, forKey: .source)
        value = try fields.decode(ConfigValue.self, forKey: .value)
    }
}

public enum ConfigLayerSource: Codable, Equatable, Sendable {
    case invocation
    case workSetting(workId: WorkId)
    case repoGitConfig(repositoryId: String)
    case personalGlobal(workId: WorkId)
    case builtin

    private enum CodingKeys: String, CodingKey {
        case kind
        case workId = "work_id"
        case repositoryId = "repository_id"
    }

    private enum Kind: String, Codable {
        case invocation
        case workSetting = "work_setting"
        case repoGitConfig = "repo_git_config"
        case personalGlobal = "personal_global"
        case builtin
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .invocation:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .invocation
        case .workSetting:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .workId])
            self = .workSetting(workId: try fields.decode(WorkId.self, forKey: .workId))
        case .repoGitConfig:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .repositoryId])
            self = .repoGitConfig(repositoryId: try fields.decode(String.self, forKey: .repositoryId))
        case .personalGlobal:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .workId])
            self = .personalGlobal(workId: try fields.decode(WorkId.self, forKey: .workId))
        case .builtin:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .builtin
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .invocation:
            try fields.encode(Kind.invocation, forKey: .kind)
        case let .workSetting(workId):
            try fields.encode(Kind.workSetting, forKey: .kind)
            try fields.encode(workId, forKey: .workId)
        case let .repoGitConfig(repositoryId):
            try fields.encode(Kind.repoGitConfig, forKey: .kind)
            try fields.encode(repositoryId, forKey: .repositoryId)
        case let .personalGlobal(workId):
            try fields.encode(Kind.personalGlobal, forKey: .kind)
            try fields.encode(workId, forKey: .workId)
        case .builtin:
            try fields.encode(Kind.builtin, forKey: .kind)
        }
    }
}

public enum ConfigValue: Codable, Equatable, Sendable {
    case inherited
    case cleared
    case set(value: JSONValue)

    private enum CodingKeys: String, CodingKey {
        case kind, value
    }

    private enum Kind: String, Codable {
        case inherited
        case cleared
        case set
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .inherited:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .inherited
        case .cleared:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .cleared
        case .set:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .value])
            self = .set(value: try fields.decode(JSONValue.self, forKey: .value))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .inherited:
            try fields.encode(Kind.inherited, forKey: .kind)
        case .cleared:
            try fields.encode(Kind.cleared, forKey: .kind)
        case let .set(value):
            try fields.encode(Kind.set, forKey: .kind)
            try fields.encode(value, forKey: .value)
        }
    }
}

public struct SyncStatus: Codable, Equatable, Sendable {
    public let channels: [SyncChannelStatus]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case channels
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        channels = try fields.decode([SyncChannelStatus].self, forKey: .channels)
    }
}

public struct SyncChannelStatus: Codable, Equatable, Sendable {
    public let scope: SyncScope
    public let pendingUnsent: UInt64
    public let inFlightSequence: UInt64?
    public let degradedReason: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case scope
        case pendingUnsent = "pending_unsent"
        case inFlightSequence = "in_flight_sequence"
        case degradedReason = "degraded_reason"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        scope = try fields.decode(SyncScope.self, forKey: .scope)
        pendingUnsent = try fields.decode(UInt64.self, forKey: .pendingUnsent)
        inFlightSequence = try fields.decode(UInt64?.self, forKey: .inFlightSequence)
        degradedReason = try fields.decode(String?.self, forKey: .degradedReason)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(scope, forKey: .scope)
        try fields.encode(pendingUnsent, forKey: .pendingUnsent)
        try fields.encode(inFlightSequence, forKey: .inFlightSequence)
        try fields.encode(degradedReason, forKey: .degradedReason)
    }
}

public enum SyncScope: Codable, Equatable, Sendable {
    case repository(repositoryId: String)
    case personalRoot(workId: WorkId)

    private enum CodingKeys: String, CodingKey {
        case kind
        case repositoryId = "repository_id"
        case workId = "work_id"
    }

    private enum Kind: String, Codable {
        case repository
        case personalRoot = "personal_root"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .repository:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .repositoryId])
            self = .repository(repositoryId: try fields.decode(String.self, forKey: .repositoryId))
        case .personalRoot:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .workId])
            self = .personalRoot(workId: try fields.decode(WorkId.self, forKey: .workId))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .repository(repositoryId):
            try fields.encode(Kind.repository, forKey: .kind)
            try fields.encode(repositoryId, forKey: .repositoryId)
        case let .personalRoot(workId):
            try fields.encode(Kind.personalRoot, forKey: .kind)
            try fields.encode(workId, forKey: .workId)
        }
    }
}
