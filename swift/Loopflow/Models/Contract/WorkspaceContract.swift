public struct WorkspaceListResponse: Codable, Equatable, Sendable {
    public let workspaces: [WorkspaceRecord]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workspaces
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workspaces = try fields.decode([WorkspaceRecord].self, forKey: .workspaces)
    }
}

/// Machine-owned Git slot. A stack points at Work and a branch, never at a
/// Workspace ID on another Machine.
public struct WorkspaceRecord: Codable, Equatable, Sendable {
    public let id: WorkspaceId
    public let workId: WorkId?
    public let repositoryId: String
    public let path: String
    public let branch: String
    public let baseCommit: String
    public let stackParentWorkId: WorkId?
    public let stackParentBranch: String?
    public let pullRequest: PullRequestSummary?
    public let landing: LandingSummary?
    public let ciIncident: CiIncidentSummary?
    public let primaryRunId: RunId?
    public let endedAt: Int64?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, path, branch, landing
        case workId = "work_id"
        case repositoryId = "repository_id"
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
        repositoryId = try fields.decode(String.self, forKey: .repositoryId)
        path = try fields.decode(String.self, forKey: .path)
        branch = try fields.decode(String.self, forKey: .branch)
        baseCommit = try fields.decode(String.self, forKey: .baseCommit)
        stackParentWorkId = try fields.decode(WorkId?.self, forKey: .stackParentWorkId)
        stackParentBranch = try fields.decode(String?.self, forKey: .stackParentBranch)
        pullRequest = try fields.decode(PullRequestSummary?.self, forKey: .pullRequest)
        landing = try fields.decode(LandingSummary?.self, forKey: .landing)
        ciIncident = try fields.decode(CiIncidentSummary?.self, forKey: .ciIncident)
        primaryRunId = try fields.decode(RunId?.self, forKey: .primaryRunId)
        endedAt = try fields.decode(Int64?.self, forKey: .endedAt)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(repositoryId, forKey: .repositoryId)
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
    }
}

public struct PullRequestSummary: Codable, Equatable, Sendable {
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

public struct LandingSummary: Codable, Equatable, Sendable {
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

public struct CiIncidentSummary: Codable, Equatable, Sendable {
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
