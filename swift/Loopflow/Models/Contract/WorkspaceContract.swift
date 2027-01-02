public enum PrPhase: String, Codable, Sendable, Hashable {
    case working, publishing, open, merged, abandoned
}

public struct WorkspaceList: Codable, Equatable, Sendable {
    public let workspaces: [Workspace]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workspaces
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workspaces = try fields.decode([Workspace].self, forKey: .workspaces)
    }
}

public enum RetirementCause: String, Codable, Sendable {
    case viewed, running, persistent, other
    case uncommittedChanges = "uncommitted_changes"
    case unsettledDelivery = "unsettled_delivery"
    case unreadablePr = "unreadable_pr"
}

public struct WorkspaceRetirement: Codable, Equatable, Sendable {
    public let cause: RetirementCause?
    public let needsPerson: Bool
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case cause, sentence
        case needsPerson = "needs_person"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        cause = try fields.decode(RetirementCause?.self, forKey: .cause)
        needsPerson = try fields.decode(Bool.self, forKey: .needsPerson)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(cause, forKey: .cause)
        try fields.encode(needsPerson, forKey: .needsPerson)
        try fields.encode(sentence, forKey: .sentence)
    }
}

/// Machine-owned Git slot. A stack points at Work and a branch, never at a
/// Workspace ID on another Machine.
public struct Workspace: Codable, Equatable, Sendable {
    public let id: WorkspaceId
    public let workId: WorkId?
    public let repository: WorkId
    public let path: String
    public let branch: String
    public let baseCommit: String
    public let stackParentWorkId: WorkId?
    public let stackParentBranch: String?
    public let pullRequest: PullRequest?
    public let landing: Landing?
    public let ciIncident: CiIncident?
    public let primaryRunId: RunId?
    public let endedAt: UnixSeconds?
    public let retirement: WorkspaceRetirement?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, path, branch, landing, retirement
        case workId = "work_id"
        case repository
        case baseCommit = "base_commit"
        case stackParentWorkId = "stack_parent_work_id"
        case stackParentBranch = "stack_parent_branch"
        case pullRequest = "pull_request"
        case ciIncident = "ci_incident"
        case primaryRunId = "primary_run_id"
        case endedAt = "ended_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(WorkspaceId.self, forKey: .id)
        workId = try fields.decode(WorkId?.self, forKey: .workId)
        repository = try fields.decode(WorkId.self, forKey: .repository)
        path = try fields.decode(String.self, forKey: .path)
        branch = try fields.decode(String.self, forKey: .branch)
        baseCommit = try fields.decode(String.self, forKey: .baseCommit)
        stackParentWorkId = try fields.decode(WorkId?.self, forKey: .stackParentWorkId)
        stackParentBranch = try fields.decode(String?.self, forKey: .stackParentBranch)
        pullRequest = try fields.decode(PullRequest?.self, forKey: .pullRequest)
        landing = try fields.decode(Landing?.self, forKey: .landing)
        ciIncident = try fields.decode(CiIncident?.self, forKey: .ciIncident)
        primaryRunId = try fields.decode(RunId?.self, forKey: .primaryRunId)
        endedAt = try fields.decode(UnixSeconds?.self, forKey: .endedAt)
        retirement = try fields.decode(WorkspaceRetirement?.self, forKey: .retirement)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(repository, forKey: .repository)
        try fields.encode(path, forKey: .path)
        try fields.encode(branch, forKey: .branch)
        try fields.encode(baseCommit, forKey: .baseCommit)
        try fields.encode(stackParentWorkId, forKey: .stackParentWorkId)
        try fields.encode(stackParentBranch, forKey: .stackParentBranch)
        try fields.encode(pullRequest, forKey: .pullRequest)
        try fields.encode(landing, forKey: .landing)
        try fields.encode(ciIncident, forKey: .ciIncident)
        try fields.encode(primaryRunId, forKey: .primaryRunId)
        try fields.encode(endedAt, forKey: .endedAt)
        try fields.encode(retirement, forKey: .retirement)
    }
}

public struct PullRequest: Codable, Equatable, Sendable {
    public let id: PullRequestId
    public let phase: PrPhase
    /// A reservation has an ID before GitHub assigns either of these.
    public let number: UInt32?
    public let url: String?
    public let headSha: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, phase, number, url
        case headSha = "head_sha"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(PullRequestId.self, forKey: .id)
        phase = try fields.decode(PrPhase.self, forKey: .phase)
        number = try fields.decode(UInt32?.self, forKey: .number)
        url = try fields.decode(String?.self, forKey: .url)
        headSha = try fields.decode(String?.self, forKey: .headSha)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(phase, forKey: .phase)
        try fields.encode(number, forKey: .number)
        try fields.encode(url, forKey: .url)
        try fields.encode(headSha, forKey: .headSha)
    }
}

public struct Landing: Codable, Equatable, Sendable {
    public let id: LandingId
    public let generation: UInt64
    public let state: PrLandingState
    public let requestedHeadSha: String
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, generation, state, sentence
        case requestedHeadSha = "requested_head_sha"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(LandingId.self, forKey: .id)
        generation = try fields.decode(UInt64.self, forKey: .generation)
        state = try fields.decode(PrLandingState.self, forKey: .state)
        requestedHeadSha = try fields.decode(String.self, forKey: .requestedHeadSha)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }
}

public struct CiIncident: Codable, Equatable, Sendable {
    public let identity: String
    public let landingId: LandingId
    public let landingGeneration: UInt64
    public let failedHeadSha: String
    public let failingChecks: [String]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case identity
        case landingId = "landing_id"
        case landingGeneration = "landing_generation"
        case failedHeadSha = "failed_head_sha"
        case failingChecks = "failing_checks"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        identity = try fields.decode(String.self, forKey: .identity)
        landingId = try fields.decode(LandingId.self, forKey: .landingId)
        landingGeneration = try fields.decode(UInt64.self, forKey: .landingGeneration)
        failedHeadSha = try fields.decode(String.self, forKey: .failedHeadSha)
        failingChecks = try fields.decode([String].self, forKey: .failingChecks)
    }
}

public enum PrLandingState: String, Codable, Equatable, Sendable {
    case watching, repairing, merged, closed, blocked
}
