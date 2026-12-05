/// One Machine's execution side of the planning/execution join. Subscription
/// frames own revisions. Readers wrap this body in MachineReading when needed.
public struct ExecutionOverlay: Codable, Equatable, Sendable {
    public let machine: MachineRef
    public let observedAt: Int64
    public let works: [WorkExecutionOverlay]
    public let unboundWorkspaces: [WorkspaceRecord]
    public let unboundSessions: [SessionPresence]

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
        works = try fields.decode([WorkExecutionOverlay].self, forKey: .works)
        unboundWorkspaces = try fields.decode([WorkspaceRecord].self, forKey: .unboundWorkspaces)
        unboundSessions = try fields.decode([SessionPresence].self, forKey: .unboundSessions)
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

public struct WorkExecutionOverlay: Codable, Equatable, Sendable {
    public let workId: WorkId
    public let primaryRun: RunPosition?
    public let openStops: [HumanStopPayload]
    public let workspaces: [WorkspaceRecord]
    public let sessions: [SessionPresence]
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workspaces, sessions, sentence
        case workId = "work_id"
        case primaryRun = "primary_run"
        case openStops = "open_stops"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        primaryRun = try fields.decode(RunPosition?.self, forKey: .primaryRun)
        openStops = try fields.decode([HumanStopPayload].self, forKey: .openStops)
        workspaces = try fields.decode([WorkspaceRecord].self, forKey: .workspaces)
        sessions = try fields.decode([SessionPresence].self, forKey: .sessions)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(primaryRun, forKey: .primaryRun)
        try fields.encode(openStops, forKey: .openStops)
        try fields.encode(workspaces, forKey: .workspaces)
        try fields.encode(sessions, forKey: .sessions)
        try fields.encode(sentence, forKey: .sentence)
    }
}
