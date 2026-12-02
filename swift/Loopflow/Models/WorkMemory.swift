import Foundation

/// Work selected by repository scope, Wave address or ID, or Task identifier or ID.
public enum MemoryTarget: Hashable, Sendable, Encodable {
    case ambient
    case repository
    case wave(String)
    case task(String)

    var flags: [String] {
        switch self {
        case .ambient: []
        case .repository: ["--repository"]
        case .wave(let id): ["--wave", id]
        case .task(let id): ["--task", id]
        }
    }

    public func encode(to encoder: any Encoder) throws {
        let fields: TaggedFields = switch self {
        case .ambient: TaggedFields("ambient")
        case .repository: TaggedFields("repository")
        case .wave(let id): TaggedFields("wave", ["id": id])
        case .task(let id): TaggedFields("task", ["id": id])
        }
        try fields.encode(to: encoder, tag: "kind")
    }
}

public enum MemoryOwner: Hashable, Sendable, Decodable {
    case repository
    case wave(String)
    case task(String)

    var target: MemoryTarget {
        switch self {
        case .repository: .repository
        case .wave(let id): .wave(id)
        case .task(let id): .task(id)
        }
    }

    var promotionFlags: [String] {
        switch self {
        case .repository: ["--to-repository"]
        case .wave(let id): ["--to-wave", id]
        case .task(let id): ["--to-task", id]
        }
    }

    private enum Kind: String, Decodable { case repository, wave, task }
    private enum CodingKeys: String, CodingKey {
        case kind = "owner_kind", id = "owner_id"
    }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        self = switch try fields.decode(Kind.self, forKey: .kind) {
        case .repository: .repository
        case .wave: .wave(try fields.decode(String.self, forKey: .id))
        case .task: .task(try fields.decode(String.self, forKey: .id))
        }
    }
}

public struct WorkMemoryEntry: Decodable, Equatable, Identifiable, Sendable {
    public enum Relation: String, Decodable, Equatable, Sendable { case local, inherited }

    public let id: String
    public let owner: MemoryOwner
    public let promoteTo: MemoryOwner?
    public let relation: Relation
    public let title: String?
    public let body: String
    public let source: String
    public let createdAt: Int64
    public let updatedAt: Int64
    public let retiredAt: Int64?

    private enum CodingKeys: String, CodingKey {
        case id, owner, relation, title, body, source
        case createdAt = "created_at", updatedAt = "updated_at", retiredAt = "retired_at"
        case promoteTo = "promote_to"
    }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        owner = try fields.decode(MemoryOwner.self, forKey: .owner)
        promoteTo = try fields.decode(MemoryOwner?.self, forKey: .promoteTo)
        relation = try fields.decode(Relation.self, forKey: .relation)
        title = try fields.decode(String?.self, forKey: .title)
        body = try fields.decode(String.self, forKey: .body)
        source = try fields.decode(String.self, forKey: .source)
        createdAt = try fields.decode(Int64.self, forKey: .createdAt)
        updatedAt = try fields.decode(Int64.self, forKey: .updatedAt)
        retiredAt = try fields.decode(Int64?.self, forKey: .retiredAt)
    }
}

public struct WorkMemoryReading: Decodable, Equatable, Sendable {
    public let owner: MemoryOwner
    public let entries: [WorkMemoryEntry]
    public let unresolved: Int
    public let waitingFor: [String]
    public let owners: [String: String]
    public let incomingNotices: [String]
    public let plan: PlanCarriers?
    public let planError: String?

    private enum CodingKeys: String, CodingKey {
        case owner, entries, unresolved, owners, plan
        case incomingNotices = "incoming_notices"
        case waitingFor = "waiting_for", planError = "plan_error"
    }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        owner = try fields.decode(MemoryOwner.self, forKey: .owner)
        entries = try fields.decode([WorkMemoryEntry].self, forKey: .entries)
        unresolved = try fields.decode(Int.self, forKey: .unresolved)
        waitingFor = try fields.decode([String].self, forKey: .waitingFor)
        owners = try fields.decode([String: String].self, forKey: .owners)
        incomingNotices = try fields.decode([String].self, forKey: .incomingNotices)
        plan = try fields.decode(PlanCarriers?.self, forKey: .plan)
        planError = try fields.decode(String?.self, forKey: .planError)
    }

    public func ownerName(_ owner: MemoryOwner) -> String {
        switch owner {
        case .repository: "Repository"
        case .wave(let id), .task(let id): owners[id] ?? id
        }
    }
}

public struct WorkMemorySaved: Decodable, Equatable, Sendable {
    public let id: String
    public let owner: MemoryOwner
}

public struct MemoryListArgs: Encodable, Equatable, Sendable {
    public let target: MemoryTarget
    public let local: Bool
    public let retired: Bool

    public init(target: MemoryTarget, local: Bool, retired: Bool) {
        self.target = target
        self.local = local
        self.retired = retired
    }
}
