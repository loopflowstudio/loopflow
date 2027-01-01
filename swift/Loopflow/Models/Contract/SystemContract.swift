/// A Machine's identity and the reader's evidence about it.
public struct MachineReading<Value: Codable>: Codable {
    public let machine: String
    public let label: String?
    public let reading: MachineReadingValue<Value>

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case machine, label, reading
    }

    public init(machine: String, label: String?, reading: MachineReadingValue<Value>) {
        self.machine = machine
        self.label = label
        self.reading = reading
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machine = try fields.decode(String.self, forKey: .machine)
        label = try fields.decode(String?.self, forKey: .label)
        reading = try fields.decode(MachineReadingValue<Value>.self, forKey: .reading)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(machine, forKey: .machine)
        try fields.encode(label, forKey: .label)
        try fields.encode(reading, forKey: .reading)
    }
}

extension MachineReading: Equatable where Value: Equatable {}
extension MachineReading: Sendable where Value: Sendable {}

public enum MachineReadingValue<Value: Codable>: Codable {
    case live(value: Value)
    case cached(at: UnixSeconds, value: Value)
    case unreachable(lastSeenAt: UnixSeconds?, reason: String)

    private enum CodingKeys: String, CodingKey {
        case kind, value, at, reason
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
                at: try fields.decode(UnixSeconds.self, forKey: .at),
                value: try fields.decode(Value.self, forKey: .value)
            )
        case .unreachable:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .lastSeenAt, .reason])
            self = .unreachable(
                lastSeenAt: try fields.decode(UnixSeconds?.self, forKey: .lastSeenAt),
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
        case let .unreachable(lastSeenAt, reason):
            try fields.encode(Kind.unreachable, forKey: .kind)
            try fields.encode(lastSeenAt, forKey: .lastSeenAt)
            try fields.encode(reason, forKey: .reason)
        }
    }
}

extension MachineReadingValue: Equatable where Value: Equatable {}
extension MachineReadingValue: Sendable where Value: Sendable {}

public struct AgentOrder: Codable, Equatable, Sendable {
    public let order: [String]
    public let pinned: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case order, pinned
    }

    public init(order: [String], pinned: Bool) {
        self.order = order
        self.pinned = pinned
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        order = try fields.decode([String].self, forKey: .order)
        guard !order.isEmpty else {
            throw DecodingError.dataCorruptedError(forKey: .order, in: fields, debugDescription: "Missing first agent")
        }
        pinned = try fields.decode(Bool.self, forKey: .pinned)
    }
}

public enum SkillRoute: Codable, Equatable, Sendable {
    case resolved(agentOrder: AgentOrder, source: ConfigLayerSource?)
    case unselected
    case invalid(error: String)

    private enum CodingKeys: String, CodingKey {
        case kind, source, error
        case agentOrder = "agent_order"
    }

    private enum Kind: String, Codable {
        case resolved, unselected, invalid
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .resolved:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .agentOrder, .source])
            self = .resolved(
                agentOrder: try fields.decode(AgentOrder.self, forKey: .agentOrder),
                source: try fields.decode(ConfigLayerSource?.self, forKey: .source)
            )
        case .unselected:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .unselected
        case .invalid:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .error])
            self = .invalid(error: try fields.decode(String.self, forKey: .error))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .resolved(agentOrder, source):
            try fields.encode(Kind.resolved, forKey: .kind)
            try fields.encode(agentOrder, forKey: .agentOrder)
            try fields.encode(source, forKey: .source)
        case .unselected:
            try fields.encode(Kind.unselected, forKey: .kind)
        case let .invalid(error):
            try fields.encode(Kind.invalid, forKey: .kind)
            try fields.encode(error, forKey: .error)
        }
    }
}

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
    case repoFile(workId: WorkId)
    case localWorkSetting(workId: WorkId)
    case personalRoot
    case builtin

    private enum CodingKeys: String, CodingKey {
        case kind
        case workId = "work_id"
    }

    private enum Kind: String, Codable {
        case invocation
        case workSetting = "work_setting"
        case repoFile = "repo_file"
        case localWorkSetting = "local_work_setting"
        case personalRoot = "personal_root"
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
        case .repoFile:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .workId])
            self = .repoFile(workId: try fields.decode(WorkId.self, forKey: .workId))
        case .localWorkSetting:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .workId])
            self = .localWorkSetting(workId: try fields.decode(WorkId.self, forKey: .workId))
        case .personalRoot:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .personalRoot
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
        case let .repoFile(workId):
            try fields.encode(Kind.repoFile, forKey: .kind)
            try fields.encode(workId, forKey: .workId)
        case let .localWorkSetting(workId):
            try fields.encode(Kind.localWorkSetting, forKey: .kind)
            try fields.encode(workId, forKey: .workId)
        case .personalRoot:
            try fields.encode(Kind.personalRoot, forKey: .kind)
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
    case repository(workId: WorkId)
    case personalRoot(workId: WorkId)

    private enum CodingKeys: String, CodingKey {
        case kind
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
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .workId])
            self = .repository(workId: try fields.decode(WorkId.self, forKey: .workId))
        case .personalRoot:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .workId])
            self = .personalRoot(workId: try fields.decode(WorkId.self, forKey: .workId))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .repository(workId):
            try fields.encode(Kind.repository, forKey: .kind)
            try fields.encode(workId, forKey: .workId)
        case let .personalRoot(workId):
            try fields.encode(Kind.personalRoot, forKey: .kind)
            try fields.encode(workId, forKey: .workId)
        }
    }
}
