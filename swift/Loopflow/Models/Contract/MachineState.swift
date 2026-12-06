/// One Machine's execution side of the planning/execution join. Subscription
/// frames own revisions. Readers wrap this body in Remote when needed.
public struct MachineState: Codable, Equatable, Sendable {
    public let machine: MachineRef
    public let observedAt: Int64
    public let works: [WorkState]
    public let unboundWorkspaces: [Workspace]
    public let unboundSessions: [SessionStatus]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case machine, works
        case observedAt = "observed_at"
        case unboundWorkspaces = "unbound_workspaces"
        case unboundSessions = "unbound_sessions"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machine = try MachineRef.decodeContract(from: fields.superDecoder(forKey: .machine))
        observedAt = try fields.decode(Int64.self, forKey: .observedAt)
        works = try fields.decode([WorkState].self, forKey: .works)
        unboundWorkspaces = try fields.decode([Workspace].self, forKey: .unboundWorkspaces)
        unboundSessions = try fields.decode([SessionStatus].self, forKey: .unboundSessions)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try machine.encodeContract(to: fields.superEncoder(forKey: .machine))
        try fields.encode(observedAt, forKey: .observedAt)
        try fields.encode(works, forKey: .works)
        try fields.encode(unboundWorkspaces, forKey: .unboundWorkspaces)
        try fields.encode(unboundSessions, forKey: .unboundSessions)
    }
}

public struct WorkState: Codable, Equatable, Sendable {
    public let workId: WorkId
    public let open: Bool
    public let primaryRun: RunStatus?
    public let checkpoints: [Checkpoint]
    public let workspaces: [Workspace]
    public let sessions: [SessionStatus]
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workspaces, sessions, sentence, open
        case workId = "work_id"
        case primaryRun = "primary_run"
        case checkpoints = "checkpoints"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        open = try fields.decode(Bool.self, forKey: .open)
        primaryRun = try fields.decode(RunStatus?.self, forKey: .primaryRun)
        checkpoints = try fields.decode([Checkpoint].self, forKey: .checkpoints)
        workspaces = try fields.decode([Workspace].self, forKey: .workspaces)
        sessions = try fields.decode([SessionStatus].self, forKey: .sessions)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(open, forKey: .open)
        try fields.encode(primaryRun, forKey: .primaryRun)
        try fields.encode(checkpoints, forKey: .checkpoints)
        try fields.encode(workspaces, forKey: .workspaces)
        try fields.encode(sessions, forKey: .sessions)
        try fields.encode(sentence, forKey: .sentence)
    }
}
