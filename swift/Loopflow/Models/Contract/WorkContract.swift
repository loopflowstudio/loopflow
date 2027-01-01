public struct WorkList: Codable, Equatable, Sendable {
    public let works: [Work]
    /// Default Attend route per Work, falling back to the answering Machine.
    /// An unresolved route has no entry. Routes can change independently of planning.
    public let routes: [WorkId: String]
    public let revisions: Revisions

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case works, routes, revisions
    }

    public init(works: [Work], routes: [WorkId: String], revisions: Revisions) {
        self.works = works
        self.routes = routes
        self.revisions = revisions
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        works = try fields.decode([Work].self, forKey: .works)
        routes = try fields.decode([WorkId: String].self, forKey: .routes)
        revisions = try fields.decode(Revisions.self, forKey: .revisions)
    }
}

public enum WorkEnding: String, Codable, Sendable {
    case complete
    case abandon
}

public struct AbandonOutcome: Codable, Sendable {
    public let label: String
    public let retained: String?

    private enum CodingKeys: String, CodingKey, CaseIterable { case label, retained }

    public init(label: String, retained: String?) {
        self.label = label
        self.retained = retained
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        label = try fields.decode(String.self, forKey: .label)
        retained = try fields.decode(String?.self, forKey: .retained)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(label, forKey: .label)
        try fields.encode(retained, forKey: .retained)
    }
}

/// The part of work.complete that determines the Notice and whether Undo is safe.
public struct TaskCompletionReceipt: Codable, Sendable {
    public let pending: String?
    public let children: [JSONValue]

    private enum CodingKeys: CodingKey { case pending, children }

    public init(pending: String?, children: [JSONValue]) {
        self.pending = pending
        self.children = children
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        pending = try fields.decode(String?.self, forKey: .pending)
        children = try fields.decode([JSONValue].self, forKey: .children)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(pending, forKey: .pending)
        try fields.encode(children, forKey: .children)
    }
}

public struct CompletionPreview: Codable, Equatable, Sendable {
    public let parents: [CompletionParent]
    public let descendants: [WorkId]
    public let allMerged: Bool
    public let openGrandchildren: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case parents, descendants
        case allMerged = "all_merged"
        case openGrandchildren = "open_grandchildren"
    }

    public init(parents: [CompletionParent], descendants: [WorkId], allMerged: Bool, openGrandchildren: Bool) {
        self.parents = parents
        self.descendants = descendants
        self.allMerged = allMerged
        self.openGrandchildren = openGrandchildren
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        parents = try fields.decode([CompletionParent].self, forKey: .parents)
        descendants = try fields.decode([WorkId].self, forKey: .descendants)
        allMerged = try fields.decode(Bool.self, forKey: .allMerged)
        openGrandchildren = try fields.decode(Bool.self, forKey: .openGrandchildren)
    }
}

public struct CompletionParent: Codable, Equatable, Sendable {
    public let work: Work
    public let children: [Work]
    public let destination: Work?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case work, children, destination
    }

    public init(work: Work, children: [Work], destination: Work?) {
        self.work = work
        self.children = children
        self.destination = destination
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        work = try fields.decode(Work.self, forKey: .work)
        children = try fields.decode([Work].self, forKey: .children)
        destination = try fields.decode(Work?.self, forKey: .destination)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(work, forKey: .work)
        try fields.encode(children, forKey: .children)
        try fields.encode(destination, forKey: .destination)
    }
}

public enum WorkKind: String, Codable, Sendable {
    case personalRoot = "personal_root"
    case repository
    case area
    case task
}

/// Planning kind is independent of Workspace and Run state.
public struct Work: Codable, Equatable, Sendable {
    public let id: WorkId
    public let kind: WorkKind
    public let parentId: WorkId?
    public let shortName: String?
    public let title: String
    public let repository: Repository?
    public let tracker: TrackerBinding?
    public let doc: DocBinding?
    public let chat: ChatBinding?
    public let ended: WorkEnd?
    public let rank: UInt32
    public let owner: WorkOwner?

    public var isRepository: Bool { kind == .repository }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id
        case kind
        case parentId = "parent_id"
        case shortName = "short_name"
        case title
        case repository
        case tracker
        case doc
        case chat
        case ended
        case rank
        case owner
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(WorkId.self, forKey: .id)
        kind = try fields.decode(WorkKind.self, forKey: .kind)
        parentId = try fields.decode(WorkId?.self, forKey: .parentId)
        shortName = try fields.decode(String?.self, forKey: .shortName)
        title = try fields.decode(String.self, forKey: .title)
        repository = try fields.decode(Repository?.self, forKey: .repository)
        tracker = try fields.decode(TrackerBinding?.self, forKey: .tracker)
        doc = try fields.decode(DocBinding?.self, forKey: .doc)
        chat = try fields.decode(ChatBinding?.self, forKey: .chat)
        ended = try fields.decode(WorkEnd?.self, forKey: .ended)
        rank = try fields.decode(UInt32.self, forKey: .rank)
        owner = try fields.decode(WorkOwner?.self, forKey: .owner)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(kind, forKey: .kind)
        try fields.encode(parentId, forKey: .parentId)
        try fields.encode(shortName, forKey: .shortName)
        try fields.encode(title, forKey: .title)
        try fields.encode(repository, forKey: .repository)
        try fields.encode(tracker, forKey: .tracker)
        try fields.encode(doc, forKey: .doc)
        try fields.encode(chat, forKey: .chat)
        try fields.encode(ended, forKey: .ended)
        try fields.encode(rank, forKey: .rank)
        try fields.encode(owner, forKey: .owner)
    }
}

public struct Repository: Codable, Equatable, Sendable {
    public let remoteUrl: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case remoteUrl = "remote_url"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        remoteUrl = try fields.decode(String?.self, forKey: .remoteUrl)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(remoteUrl, forKey: .remoteUrl)
    }
}

public struct TrackerBinding: Codable, Equatable, Sendable {
    public let provider: String
    public let kind: String
    public let externalId: String
    public let identifier: String?
    public let url: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case provider
        case kind
        case externalId = "external_id"
        case identifier
        case url
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        provider = try fields.decode(String.self, forKey: .provider)
        kind = try fields.decode(String.self, forKey: .kind)
        externalId = try fields.decode(String.self, forKey: .externalId)
        identifier = try fields.decode(String?.self, forKey: .identifier)
        url = try fields.decode(String?.self, forKey: .url)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(provider, forKey: .provider)
        try fields.encode(kind, forKey: .kind)
        try fields.encode(externalId, forKey: .externalId)
        try fields.encode(identifier, forKey: .identifier)
        try fields.encode(url, forKey: .url)
    }
}

public struct DocBinding: Codable, Equatable, Sendable {
    public let provider: String
    public let kind: String
    public let externalId: String
    public let url: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case provider
        case kind
        case externalId = "external_id"
        case url
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        provider = try fields.decode(String.self, forKey: .provider)
        kind = try fields.decode(String.self, forKey: .kind)
        externalId = try fields.decode(String.self, forKey: .externalId)
        url = try fields.decode(String?.self, forKey: .url)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(provider, forKey: .provider)
        try fields.encode(kind, forKey: .kind)
        try fields.encode(externalId, forKey: .externalId)
        try fields.encode(url, forKey: .url)
    }
}

public struct ChatBinding: Codable, Equatable, Sendable {
    public let provider: String
    public let kind: String
    public let externalId: String
    public let url: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case provider
        case kind
        case externalId = "external_id"
        case url
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        provider = try fields.decode(String.self, forKey: .provider)
        kind = try fields.decode(String.self, forKey: .kind)
        externalId = try fields.decode(String.self, forKey: .externalId)
        url = try fields.decode(String?.self, forKey: .url)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(provider, forKey: .provider)
        try fields.encode(kind, forKey: .kind)
        try fields.encode(externalId, forKey: .externalId)
        try fields.encode(url, forKey: .url)
    }
}

public struct WorkEnd: Codable, Equatable, Sendable {
    public let at: UnixSeconds
    public let reason: WorkEndReason

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case at
        case reason
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        at = try fields.decode(UnixSeconds.self, forKey: .at)
        reason = try fields.decode(WorkEndReason.self, forKey: .reason)
    }
}

public struct WorkOwner: Codable, Equatable, Sendable {
    public let person: String?
    public let personKey: String?
    public let personId: String?
    public let machineId: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case person
        case personKey = "person_key"
        case personId = "person_id"
        case machineId = "machine_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        person = try fields.decode(String?.self, forKey: .person)
        personKey = try fields.decode(String?.self, forKey: .personKey)
        personId = try fields.decode(String?.self, forKey: .personId)
        machineId = try fields.decode(String?.self, forKey: .machineId)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(person, forKey: .person)
        try fields.encode(personKey, forKey: .personKey)
        try fields.encode(personId, forKey: .personId)
        try fields.encode(machineId, forKey: .machineId)
    }
}

public enum WorkEndReason: String, Codable, Equatable, Sendable {
    case completed, abandoned, superseded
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
    public let execution: WorkExecution?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case work, lineage, brief, memory, settings, comments, spend, execution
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
        execution = try fields.decode(WorkExecution?.self, forKey: .execution)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(work, forKey: .work)
        try fields.encode(lineage, forKey: .lineage)
        try fields.encode(brief, forKey: .brief)
        try fields.encode(memory, forKey: .memory)
        try fields.encode(settings, forKey: .settings)
        try fields.encode(comments, forKey: .comments)
        try fields.encode(spend, forKey: .spend)
        try fields.encode(execution, forKey: .execution)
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
    public let value: ConfigValue

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case key, value
        case workId = "work_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        key = try fields.decode(String.self, forKey: .key)
        value = try fields.decode(ConfigValue.self, forKey: .value)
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
    public let createdAt: ProviderTimestamp?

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
        createdAt = try fields.decode(ProviderTimestamp?.self, forKey: .createdAt)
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
    public let machines: [MachineSpend]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case machines
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machines = try fields.decode([MachineSpend].self, forKey: .machines)
    }
}

public struct MachineSpend: Codable, Equatable, Sendable {
    public let machineId: String
    public let completeness: SpendCompleteness
    public let syncedAt: UnixSeconds?
    public let usage: TokenUsage

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case machineId = "machine_id"
        case completeness
        case syncedAt = "synced_at"
        case usage
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machineId = try fields.decode(String.self, forKey: .machineId)
        completeness = try fields.decode(SpendCompleteness.self, forKey: .completeness)
        syncedAt = try fields.decode(UnixSeconds?.self, forKey: .syncedAt)
        usage = try fields.decode(TokenUsage.self, forKey: .usage)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(machineId, forKey: .machineId)
        try fields.encode(completeness, forKey: .completeness)
        try fields.encode(syncedAt, forKey: .syncedAt)
        try fields.encode(usage, forKey: .usage)
    }
}

public enum SpendCompleteness: String, Codable, Sendable, Equatable {
    case complete, partial, unavailable
}
