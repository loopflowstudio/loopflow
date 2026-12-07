public struct WorkList: Codable, Equatable, Sendable {
    public let works: [Work]
    public let revisions: Revisions

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case works, revisions
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        works = try fields.decode([Work].self, forKey: .works)
        revisions = try fields.decode(Revisions.self, forKey: .revisions)
    }
}

/// Planning only. A Workspace or Run can make a node a Task in a client
/// without changing the node itself.
public struct Work: Codable, Equatable, Sendable {
    public let id: WorkId
    public let parentId: WorkId?
    public let shortName: String?
    public let title: String
    /// Present only on Repository Work. Its remote URL may be absent.
    public let repositoryId: String?
    public let remoteUrl: String?

    public var isRepository: Bool { repositoryId != nil }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, title
        case parentId = "parent_id"
        case shortName = "short_name"
        case repositoryId = "repository_id"
        case remoteUrl = "remote_url"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(WorkId.self, forKey: .id)
        parentId = try fields.decode(WorkId?.self, forKey: .parentId)
        shortName = try fields.decode(String?.self, forKey: .shortName)
        title = try fields.decode(String.self, forKey: .title)
        repositoryId = try fields.decode(String?.self, forKey: .repositoryId)
        remoteUrl = try fields.decode(String?.self, forKey: .remoteUrl)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(parentId, forKey: .parentId)
        try fields.encode(shortName, forKey: .shortName)
        try fields.encode(title, forKey: .title)
        try fields.encode(repositoryId, forKey: .repositoryId)
        try fields.encode(remoteUrl, forKey: .remoteUrl)
    }
}

public struct WorkDetail: Codable, Equatable, Sendable {
    public let work: Work
    /// From the root through this Work, inclusive.
    public let lineage: [Work]
    public let brief: String
    public let memory: [MemoryNote]
    public let settings: [Setting]
    public let comments: [Comment]
    public let spend: WorkSpend

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case work, lineage, brief, memory, settings, comments, spend
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        work = try fields.decode(Work.self, forKey: .work)
        lineage = try fields.decode([Work].self, forKey: .lineage)
        brief = try fields.decode(String.self, forKey: .brief)
        memory = try fields.decode([MemoryNote].self, forKey: .memory)
        settings = try fields.decode([Setting].self, forKey: .settings)
        comments = try fields.decode([Comment].self, forKey: .comments)
        spend = try fields.decode(WorkSpend.self, forKey: .spend)
    }
}

public struct MemoryNote: Codable, Equatable, Sendable {
    public let id: String
    /// The ancestor that owns the note (or this Work itself).
    public let workId: WorkId
    public let body: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, body
        case workId = "work_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        body = try fields.decode(String.self, forKey: .body)
    }
}

public struct Setting: Codable, Equatable, Sendable {
    public let workId: WorkId
    public let key: String
    /// A null entry is a clearing tombstone at this node, not an absent entry.
    public let value: JSONValue?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case key, value
        case workId = "work_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        key = try fields.decode(String.self, forKey: .key)
        value = try fields.decode(JSONValue?.self, forKey: .value)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(key, forKey: .key)
        try fields.encode(value, forKey: .value)
    }
}

public struct Comment: Codable, Equatable, Sendable {
    public let id: String
    public let workId: WorkId
    public let body: String
    public let author: TaskCommentAuthor
    public let createdAt: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, body, author
        case workId = "work_id"
        case createdAt = "created_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        body = try fields.decode(String.self, forKey: .body)
        author = try TaskCommentAuthor.decodeContract(from: fields.superDecoder(forKey: .author))
        createdAt = try fields.decode(String?.self, forKey: .createdAt)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(body, forKey: .body)
        try fields.encode(author, forKey: .author)
        try fields.encode(createdAt, forKey: .createdAt)
    }
}

public struct WorkSpend: Codable, Equatable, Sendable {
    public let machines: [Remote<MachineSpend>]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case machines
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machines = try fields.decode([Remote<MachineSpend>].self, forKey: .machines)
    }
}

public struct MachineSpend: Codable, Equatable, Sendable {
    public let machineId: String
    public let completeness: SpendCompleteness
    public let costUsd: Double?
    public let inputTokens: UInt64?
    public let outputTokens: UInt64?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case completeness
        case machineId = "machine_id"
        case costUsd = "cost_usd"
        case inputTokens = "input_tokens"
        case outputTokens = "output_tokens"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machineId = try fields.decode(String.self, forKey: .machineId)
        completeness = try fields.decode(SpendCompleteness.self, forKey: .completeness)
        costUsd = try fields.decode(Double?.self, forKey: .costUsd)
        inputTokens = try fields.decode(UInt64?.self, forKey: .inputTokens)
        outputTokens = try fields.decode(UInt64?.self, forKey: .outputTokens)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(machineId, forKey: .machineId)
        try fields.encode(completeness, forKey: .completeness)
        try fields.encode(costUsd, forKey: .costUsd)
        try fields.encode(inputTokens, forKey: .inputTokens)
        try fields.encode(outputTokens, forKey: .outputTokens)
    }
}

public enum SpendCompleteness: String, Codable, Sendable, Equatable {
    case complete, partial, unavailable
}
