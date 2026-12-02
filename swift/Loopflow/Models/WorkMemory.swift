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

    public var id: String? {
        switch self {
        case .ambient, .repository: nil
        case .wave(let id), .task(let id): id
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

/// One note. Its text is its body; the first line reads as its heading.
public struct WorkMemoryEntry: Decodable, Equatable, Identifiable, Sendable {
    public let id: String
    public let owner: MemoryTarget
    /// `repository`, the Wave's address or the Task's identifier.
    public let ownerName: String
    public let body: String
    public let source: String
    public let createdAt: Int64
    public let updatedAt: Int64
    public let retiredAt: Int64?

    private enum CodingKeys: String, CodingKey {
        case id, owner, body, source
        case ownerName = "owner_name"
        case createdAt = "created_at", updatedAt = "updated_at", retiredAt = "retired_at"
    }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        owner = try fields.decode(MemoryOwner.self, forKey: .owner).target
        ownerName = try fields.decode(String.self, forKey: .ownerName)
        body = try fields.decode(String.self, forKey: .body)
        source = try fields.decode(String.self, forKey: .source)
        createdAt = try fields.decode(Int64.self, forKey: .createdAt)
        updatedAt = try fields.decode(Int64.self, forKey: .updatedAt)
        retiredAt = try fields.decode(Int64?.self, forKey: .retiredAt)
    }
}

/// A memory owner as the store writes it: `{"owner_kind": …, "owner_id": …}`.
private struct MemoryOwner: Decodable {
    let target: MemoryTarget

    private enum Kind: String, Decodable { case repository, wave, task }

    private enum CodingKeys: String, CodingKey {
        case kind = "owner_kind", id = "owner_id"
    }

    init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        target = switch try fields.decode(Kind.self, forKey: .kind) {
        case .repository: .repository
        case .wave: .wave(try fields.decode(String.self, forKey: .id))
        case .task: .task(try fields.decode(String.self, forKey: .id))
        }
    }
}

public struct WorkMemoryReading: Decodable, Equatable, Sendable {
    /// The selected Work as it resolves on the Machine; its own notes come first.
    public let selected: MemoryTarget
    public let entries: [WorkMemoryEntry]
    public let plan: PlanCarriers?
    public let planError: String?

    private enum CodingKeys: String, CodingKey {
        case selected, entries, plan
        case planError = "plan_error"
    }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        selected = try fields.decode(MemoryOwner.self, forKey: .selected).target
        entries = try fields.decode([WorkMemoryEntry].self, forKey: .entries)
        plan = try fields.decode(PlanCarriers?.self, forKey: .plan)
        planError = try fields.decode(String?.self, forKey: .planError)
    }

    /// Whether the note belongs to the selected Work rather than an ancestor.
    public func isLocal(_ entry: WorkMemoryEntry) -> Bool { entry.owner == selected }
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
