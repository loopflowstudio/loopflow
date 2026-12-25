public enum SessionState: String, Codable, Sendable, Hashable {
    /// Metadata has no trustworthy live/closed observation.
    case unknown
    case active
    /// Its agent runs, but no terminal shows it.
    case detached
    case closed
}

public enum SessionAvailability: String, Codable, Sendable, Hashable {
    case available

    public var label: String {
        switch self {
        case .available: "Available"
        }
    }
}

public struct Session: Codable, Equatable, Sendable {
    public let status: SessionStatus
    public let workId: WorkId?
    public let workspaceId: WorkspaceId?
    public let endedAt: UnixSeconds?
    public let runStepId: RunStepId?
    public let runId: RunId?
    public let interactive: Bool
    public let agentSessionId: AgentSessionId?
    public let routedAgent: String?
    public let actualAgent: String?
    public let fallbackReason: String?
    public let viewers: Viewers?
    public let usage: TokenUsage

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case status, interactive, viewers, usage
        case workId = "work_id"
        case workspaceId = "workspace_id"
        case endedAt = "ended_at"
        case runStepId = "run_step_id"
        case runId = "run_id"
        case agentSessionId = "agent_session_id"
        case routedAgent = "routed_agent"
        case actualAgent = "actual_agent"
        case fallbackReason = "fallback_reason"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        status = try fields.decode(SessionStatus.self, forKey: .status)
        workId = try fields.decode(WorkId?.self, forKey: .workId)
        workspaceId = try fields.decode(WorkspaceId?.self, forKey: .workspaceId)
        endedAt = try fields.decode(UnixSeconds?.self, forKey: .endedAt)
        runStepId = try fields.decode(RunStepId?.self, forKey: .runStepId)
        runId = try fields.decode(RunId?.self, forKey: .runId)
        interactive = try fields.decode(Bool.self, forKey: .interactive)
        agentSessionId = try fields.decode(AgentSessionId?.self, forKey: .agentSessionId)
        routedAgent = try fields.decode(String?.self, forKey: .routedAgent)
        actualAgent = try fields.decode(String?.self, forKey: .actualAgent)
        fallbackReason = try fields.decode(String?.self, forKey: .fallbackReason)
        viewers = try fields.decode(Viewers?.self, forKey: .viewers)
        usage = try fields.decode(TokenUsage.self, forKey: .usage)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(status, forKey: .status)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(workspaceId, forKey: .workspaceId)
        try fields.encode(endedAt, forKey: .endedAt)
        try fields.encode(runStepId, forKey: .runStepId)
        try fields.encode(runId, forKey: .runId)
        try fields.encode(interactive, forKey: .interactive)
        try fields.encode(agentSessionId, forKey: .agentSessionId)
        try fields.encode(routedAgent, forKey: .routedAgent)
        try fields.encode(actualAgent, forKey: .actualAgent)
        try fields.encode(fallbackReason, forKey: .fallbackReason)
        try fields.encode(viewers, forKey: .viewers)
        try fields.encode(usage, forKey: .usage)
    }
}

public struct SessionStatus: Codable, Equatable, Sendable {
    public let id: String
    public let title: String
    public let state: SessionState
    public let availability: SessionAvailability?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, title, state, availability
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        title = try fields.decode(String.self, forKey: .title)
        state = try fields.decode(SessionState.self, forKey: .state)
        availability = try fields.decode(SessionAvailability?.self, forKey: .availability)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(title, forKey: .title)
        try fields.encode(state, forKey: .state)
        try fields.encode(availability, forKey: .availability)
    }
}

public struct Viewers: Codable, Equatable, Sendable {
    public let terminalId: String
    public let viewerCount: UInt32
    /// The view currently allowed to set the terminal size, if any.
    public let sizeOwner: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case terminalId = "terminal_id"
        case viewerCount = "viewer_count"
        case sizeOwner = "size_owner"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        terminalId = try fields.decode(String.self, forKey: .terminalId)
        viewerCount = try fields.decode(UInt32.self, forKey: .viewerCount)
        sizeOwner = try fields.decode(String?.self, forKey: .sizeOwner)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(terminalId, forKey: .terminalId)
        try fields.encode(viewerCount, forKey: .viewerCount)
        try fields.encode(sizeOwner, forKey: .sizeOwner)
    }
}

public struct Steer: Codable, Equatable, Sendable {
    public let id: String
    public let originId: SteerOriginId
    public let target: SteerTarget?
    public let body: String
    public let retractedAt: UnixSeconds?
    public let retractable: Bool
    public let sentence: String
    public let deliveries: [SessionDelivery]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, target, body, retractable, sentence, deliveries
        case originId = "origin_id"
        case retractedAt = "retracted_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        originId = try fields.decode(SteerOriginId.self, forKey: .originId)
        target = try fields.decode(SteerTarget?.self, forKey: .target)
        body = try fields.decode(String.self, forKey: .body)
        retractedAt = try fields.decode(UnixSeconds?.self, forKey: .retractedAt)
        retractable = try fields.decode(Bool.self, forKey: .retractable)
        sentence = try fields.decode(String.self, forKey: .sentence)
        deliveries = try fields.decode([SessionDelivery].self, forKey: .deliveries)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(originId, forKey: .originId)
        try fields.encode(target, forKey: .target)
        try fields.encode(body, forKey: .body)
        try fields.encode(retractedAt, forKey: .retractedAt)
        try fields.encode(retractable, forKey: .retractable)
        try fields.encode(sentence, forKey: .sentence)
        try fields.encode(deliveries, forKey: .deliveries)
    }
}

public enum SteerTarget: Codable, Equatable, Sendable {
    case work(workId: WorkId)
    case session(sessionId: String)

    private enum CodingKeys: String, CodingKey {
        case kind
        case workId = "work_id"
        case sessionId = "session_id"
    }

    private enum Kind: String, Codable {
        case work
        case session
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .work:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .workId])
            self = .work(workId: try fields.decode(WorkId.self, forKey: .workId))
        case .session:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .sessionId])
            self = .session(sessionId: try fields.decode(String.self, forKey: .sessionId))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .work(workId):
            try fields.encode(Kind.work, forKey: .kind)
            try fields.encode(workId, forKey: .workId)
        case let .session(sessionId):
            try fields.encode(Kind.session, forKey: .kind)
            try fields.encode(sessionId, forKey: .sessionId)
        }
    }
}

public struct SessionDelivery: Codable, Equatable, Sendable {
    public let session: String
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case session, sentence
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        session = try fields.decode(String.self, forKey: .session)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }
}

/// Where the steer has been saved so far.
public enum SteerReached: String, Codable, CaseIterable, Sendable {
    case owner, shared, here
}

public struct SteerDelivery: Codable, Equatable, Sendable {
    public let reached: SteerReached
    public let runsOn: MachineRef?
    public let sentence: String
    public let sessions: [SessionDelivery]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case reached, sentence, sessions
        case runsOn = "runs_on"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        reached = try fields.decode(SteerReached.self, forKey: .reached)
        runsOn = try fields.decodeNil(forKey: .runsOn) ? nil
            : MachineRef.decodeContract(from: fields.superDecoder(forKey: .runsOn))
        sentence = try fields.decode(String.self, forKey: .sentence)
        sessions = try fields.decode([SessionDelivery].self, forKey: .sessions)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(reached, forKey: .reached)
        if let runsOn {
            try runsOn.encodeContract(to: fields.superEncoder(forKey: .runsOn))
        } else {
            try fields.encodeNil(forKey: .runsOn)
        }
        try fields.encode(sentence, forKey: .sentence)
        try fields.encode(sessions, forKey: .sessions)
    }
}

/// How a message is delivered to a running Session.
public enum SteerDeliveryMode: String, CaseIterable, Codable, Sendable {
    case immediate
    case afterTurn = "after_turn"

    public var label: String { self == .immediate ? "Steer" : "Queue" }
    var pendingLabel: String { self == .immediate ? "Sending" : "Queueing" }
    var alternate: Self { self == .immediate ? .afterTurn : .immediate }
}

public struct SteerReceipt: Codable, Equatable, Sendable {
    public let identifier: String?
    public let steerID: String
    public let delivery: SteerDelivery

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case identifier, delivery
        case steerID = "steer_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        identifier = try fields.decode(String?.self, forKey: .identifier)
        steerID = try fields.decode(String.self, forKey: .steerID)
        delivery = try fields.decode(SteerDelivery.self, forKey: .delivery)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(identifier, forKey: .identifier)
        try fields.encode(steerID, forKey: .steerID)
        try fields.encode(delivery, forKey: .delivery)
    }
}

public struct SteerReaders: Codable, Equatable, Sendable {
    public let sessions: [SessionDelivery]
    public let summary: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case sessions, summary
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        sessions = try fields.decode([SessionDelivery].self, forKey: .sessions)
        summary = try fields.decode(String?.self, forKey: .summary)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(sessions, forKey: .sessions)
        try fields.encode(summary, forKey: .summary)
    }
}

public enum SteerRetraction: Codable, Equatable, Sendable {
    case retracted(at: Int64)
    case alreadyRetracted(at: Int64)
    case claimed

    private enum CodingKeys: String, CodingKey {
        case outcome, at
    }

    private enum Outcome: String, Codable {
        case retracted, alreadyRetracted = "already_retracted", claimed
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Outcome.self, forKey: .outcome) {
        case .retracted: self = .retracted(at: try fields.decode(Int64.self, forKey: .at))
        case .alreadyRetracted: self = .alreadyRetracted(at: try fields.decode(Int64.self, forKey: .at))
        case .claimed: self = .claimed
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .retracted(let at):
            try fields.encode(Outcome.retracted, forKey: .outcome)
            try fields.encode(at, forKey: .at)
        case .alreadyRetracted(let at):
            try fields.encode(Outcome.alreadyRetracted, forKey: .outcome)
            try fields.encode(at, forKey: .at)
        case .claimed:
            try fields.encode(Outcome.claimed, forKey: .outcome)
        }
    }
}
