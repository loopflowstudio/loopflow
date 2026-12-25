public struct RepoTrackerStatus: Codable, Equatable, Sendable {
    public let tracker: String?
    public let hub: HubCarrier?
    public let actions: [TrackerActionStatus]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case tracker
        case hub
        case actions
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        tracker = try fields.decode(String?.self, forKey: .tracker)
        hub = try fields.decode(HubCarrier?.self, forKey: .hub)
        actions = try fields.decode([TrackerActionStatus].self, forKey: .actions)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(tracker, forKey: .tracker)
        try fields.encode(hub, forKey: .hub)
        try fields.encode(actions, forKey: .actions)
    }
}

public struct TrackerActionStatus: Codable, Equatable, Sendable {
    public let id: String
    public let seq: Int64?
    public let ownerKind: String
    public let ownerId: String
    public let kind: String
    public let change: String
    public let subject: String?
    public let phase: String
    public let tracker: String
    public let error: String?
    public let localValue: JSONValue
    public let retiredAt: UnixSeconds?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id
        case seq
        case ownerKind = "owner_kind"
        case ownerId = "owner_id"
        case kind
        case change
        case subject
        case phase
        case tracker
        case error
        case localValue = "local_value"
        case retiredAt = "retired_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        seq = try fields.decode(Int64?.self, forKey: .seq)
        ownerKind = try fields.decode(String.self, forKey: .ownerKind)
        ownerId = try fields.decode(String.self, forKey: .ownerId)
        kind = try fields.decode(String.self, forKey: .kind)
        change = try fields.decode(String.self, forKey: .change)
        subject = try fields.decode(String?.self, forKey: .subject)
        phase = try fields.decode(String.self, forKey: .phase)
        tracker = try fields.decode(String.self, forKey: .tracker)
        error = try fields.decode(String?.self, forKey: .error)
        localValue = try fields.decode(JSONValue.self, forKey: .localValue)
        retiredAt = try fields.decode(UnixSeconds?.self, forKey: .retiredAt)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(seq, forKey: .seq)
        try fields.encode(ownerKind, forKey: .ownerKind)
        try fields.encode(ownerId, forKey: .ownerId)
        try fields.encode(kind, forKey: .kind)
        try fields.encode(change, forKey: .change)
        try fields.encode(subject, forKey: .subject)
        try fields.encode(phase, forKey: .phase)
        try fields.encode(tracker, forKey: .tracker)
        try fields.encode(error, forKey: .error)
        try fields.encode(localValue, forKey: .localValue)
        try fields.encode(retiredAt, forKey: .retiredAt)
    }
}
