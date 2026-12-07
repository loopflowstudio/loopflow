/// Start a new primary Run. Repeating the exact request recovers its IDs.
public struct RunAdmitRequest: Codable, Equatable, Sendable {
    public let directory: String
    public let requestId: String
    public let work: String
    public let graph: String?
    /// An ephemeral Flow: Graph YAML frozen into this Run alone.
    public let flow: String?
    public let from: String?
    public let agent: String?
    public let approve: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case directory, work, graph, flow, from, agent, approve
        case requestId = "request_id"
    }

    public init(directory: String, requestId: String, work: String, graph: String?, flow: String?, from: String?, agent: String?, approve: Bool) {
        self.directory = directory
        self.requestId = requestId
        self.work = work
        self.graph = graph
        self.flow = flow
        self.from = from
        self.agent = agent
        self.approve = approve
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        directory = try fields.decode(String.self, forKey: .directory)
        requestId = try fields.decode(String.self, forKey: .requestId)
        work = try fields.decode(String.self, forKey: .work)
        graph = try fields.decode(String?.self, forKey: .graph)
        flow = try fields.decode(String?.self, forKey: .flow)
        from = try fields.decode(String?.self, forKey: .from)
        agent = try fields.decode(String?.self, forKey: .agent)
        approve = try fields.decode(Bool.self, forKey: .approve)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(directory, forKey: .directory)
        try fields.encode(requestId, forKey: .requestId)
        try fields.encode(work, forKey: .work)
        try fields.encode(graph, forKey: .graph)
        try fields.encode(flow, forKey: .flow)
        try fields.encode(from, forKey: .from)
        try fields.encode(agent, forKey: .agent)
        try fields.encode(approve, forKey: .approve)
    }
}

public struct RunAdmitResult: Codable, Equatable, Sendable {
    public let requestId: String
    public let workId: WorkId
    public let workspace: Workspace
    public let runId: RunId
    public let state: RunState
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workspace, state, sentence
        case requestId = "request_id"
        case workId = "work_id"
        case runId = "run_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        requestId = try fields.decode(String.self, forKey: .requestId)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        workspace = try fields.decode(Workspace.self, forKey: .workspace)
        runId = try fields.decode(RunId.self, forKey: .runId)
        state = try fields.decode(RunState.self, forKey: .state)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }
}

public struct Run: Codable, Equatable, Sendable {
    public let position: RunStatus
    public let workId: WorkId?
    public let workspaceId: WorkspaceId?
    public let isPrimary: Bool
    public let flow: FlowSource
    public let steps: [RunStep]
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case position, flow, steps, sentence
        case workId = "work_id"
        case workspaceId = "workspace_id"
        case isPrimary = "is_primary"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        position = try fields.decode(RunStatus.self, forKey: .position)
        workId = try fields.decode(WorkId?.self, forKey: .workId)
        workspaceId = try fields.decode(WorkspaceId?.self, forKey: .workspaceId)
        isPrimary = try fields.decode(Bool.self, forKey: .isPrimary)
        flow = try fields.decode(FlowSource.self, forKey: .flow)
        steps = try fields.decode([RunStep].self, forKey: .steps)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(position, forKey: .position)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(workspaceId, forKey: .workspaceId)
        try fields.encode(isPrimary, forKey: .isPrimary)
        try fields.encode(flow, forKey: .flow)
        try fields.encode(steps, forKey: .steps)
        try fields.encode(sentence, forKey: .sentence)
    }
}

public struct RunList: Codable, Equatable, Sendable {
    public let entries: [ListedRun]
    public let next: RunId?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case entries, next
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        entries = try fields.decode([ListedRun].self, forKey: .entries)
        next = try fields.decode(RunId?.self, forKey: .next)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(entries, forKey: .entries)
        try fields.encode(next, forKey: .next)
    }
}

public struct ListedRun: Codable, Equatable, Sendable {
    public let runId: RunId
    public let state: RunState
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case runId = "run_id"
        case state, sentence
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        runId = try fields.decode(RunId.self, forKey: .runId)
        state = try fields.decode(RunState.self, forKey: .state)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }
}

public struct RunStatus: Codable, Equatable, Sendable {
    public let id: RunId
    public let state: RunState
    public let currentStepId: RunStepId?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, state
        case currentStepId = "current_step_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(RunId.self, forKey: .id)
        state = try fields.decode(RunState.self, forKey: .state)
        currentStepId = try fields.decode(RunStepId?.self, forKey: .currentStepId)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(state, forKey: .state)
        try fields.encode(currentStepId, forKey: .currentStepId)
    }
}

public enum RunState: String, Codable, Sendable, Equatable {
    case running, waiting, ended, failed, interrupted
}

public enum FlowSource: Codable, Equatable, Sendable {
    case named(name: String)
    case ephemeral(compiled: JSONValue)

    private enum CodingKeys: String, CodingKey {
        case kind, name, compiled
    }

    private enum Kind: String, Codable {
        case named
        case ephemeral
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .named:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .name])
            self = .named(name: try fields.decode(String.self, forKey: .name))
        case .ephemeral:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .compiled])
            self = .ephemeral(compiled: try fields.decode(JSONValue.self, forKey: .compiled))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .named(name):
            try fields.encode(Kind.named, forKey: .kind)
            try fields.encode(name, forKey: .name)
        case let .ephemeral(compiled):
            try fields.encode(Kind.ephemeral, forKey: .kind)
            try fields.encode(compiled, forKey: .compiled)
        }
    }
}

public struct RunStep: Codable, Equatable, Sendable {
    public let id: RunStepId
    public let executionOrdinal: UInt64
    public let name: String
    public let state: RunStepState
    public let sessionId: String?
    public let stop: Checkpoint?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, name, state, stop
        case executionOrdinal = "execution_ordinal"
        case sessionId = "session_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(RunStepId.self, forKey: .id)
        executionOrdinal = try fields.decode(UInt64.self, forKey: .executionOrdinal)
        name = try fields.decode(String.self, forKey: .name)
        state = try fields.decode(RunStepState.self, forKey: .state)
        sessionId = try fields.decode(String?.self, forKey: .sessionId)
        stop = try fields.decode(Checkpoint?.self, forKey: .stop)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(executionOrdinal, forKey: .executionOrdinal)
        try fields.encode(name, forKey: .name)
        try fields.encode(state, forKey: .state)
        try fields.encode(sessionId, forKey: .sessionId)
        try fields.encode(stop, forKey: .stop)
    }
}

public enum RunStepState: String, Codable, Sendable, Equatable {
    case running, waiting, succeeded, failed, interrupted
}

public struct Checkpoint: Codable, Equatable, Sendable {
    public let stopId: StopId
    public let runStepId: RunStepId
    public let generation: UInt64
    public let question: String
    public let options: [CheckpointOption]
    public let pagePath: String?
    public let answeredAt: Int64?
    public let answeredValue: String?
    public let answeredFrom: String?
    public let answeredBy: CheckpointParty?
    public let addressee: CheckpointParty

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case generation, question, options, addressee
        case stopId = "stop_id"
        case runStepId = "run_step_id"
        case pagePath = "page_path"
        case answeredAt = "answered_at"
        case answeredValue = "answered_value"
        case answeredFrom = "answered_from"
        case answeredBy = "answered_by"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        stopId = try fields.decode(StopId.self, forKey: .stopId)
        runStepId = try fields.decode(RunStepId.self, forKey: .runStepId)
        generation = try fields.decode(UInt64.self, forKey: .generation)
        question = try fields.decode(String.self, forKey: .question)
        options = try fields.decode([CheckpointOption].self, forKey: .options)
        pagePath = try fields.decode(String?.self, forKey: .pagePath)
        answeredAt = try fields.decode(Int64?.self, forKey: .answeredAt)
        answeredValue = try fields.decode(String?.self, forKey: .answeredValue)
        answeredFrom = try fields.decode(String?.self, forKey: .answeredFrom)
        answeredBy = try fields.decode(CheckpointParty?.self, forKey: .answeredBy)
        addressee = try fields.decode(CheckpointParty.self, forKey: .addressee)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(stopId, forKey: .stopId)
        try fields.encode(runStepId, forKey: .runStepId)
        try fields.encode(generation, forKey: .generation)
        try fields.encode(question, forKey: .question)
        try fields.encode(options, forKey: .options)
        try fields.encode(pagePath, forKey: .pagePath)
        try fields.encode(answeredAt, forKey: .answeredAt)
        try fields.encode(answeredValue, forKey: .answeredValue)
        try fields.encode(answeredFrom, forKey: .answeredFrom)
        try fields.encode(answeredBy, forKey: .answeredBy)
        try fields.encode(addressee, forKey: .addressee)
    }
}

/// Who a checkpoint is for, or who answered it: the person, or a Session.
public enum CheckpointParty: Codable, Equatable, Sendable {
    case person
    case session(sessionId: String)

    private enum CodingKeys: String, CodingKey {
        case kind
        case sessionId = "session_id"
    }

    private enum Kind: String, Codable {
        case person
        case session
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .person:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .person
        case .session:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .sessionId])
            self = .session(sessionId: try fields.decode(String.self, forKey: .sessionId))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .person:
            try fields.encode(Kind.person, forKey: .kind)
        case let .session(sessionId):
            try fields.encode(Kind.session, forKey: .kind)
            try fields.encode(sessionId, forKey: .sessionId)
        }
    }
}

public struct CheckpointOption: Codable, Equatable, Sendable {
    public let value: String
    public let label: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case value, label
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        value = try fields.decode(String.self, forKey: .value)
        label = try fields.decode(String.self, forKey: .label)
    }
}

/// Answer and advance only if this exact step and generation still wait.
public struct CheckpointReplyRequest: Codable, Equatable, Sendable {
    public let runStepId: RunStepId
    public let generation: UInt64
    public let value: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case generation, value
        case runStepId = "run_step_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        runStepId = try fields.decode(RunStepId.self, forKey: .runStepId)
        generation = try fields.decode(UInt64.self, forKey: .generation)
        value = try fields.decode(String.self, forKey: .value)
    }
}

public enum CheckpointReplyResult: Codable, Equatable, Sendable {
    case accepted(answer: CheckpointAnswer)
    case alreadyAnswered(answer: CheckpointAnswer)

    private enum CodingKeys: String, CodingKey {
        case kind, answer
    }

    private enum Kind: String, Codable {
        case accepted
        case alreadyAnswered = "already_answered"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .accepted:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .answer])
            self = .accepted(answer: try fields.decode(CheckpointAnswer.self, forKey: .answer))
        case .alreadyAnswered:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .answer])
            self = .alreadyAnswered(answer: try fields.decode(CheckpointAnswer.self, forKey: .answer))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .accepted(answer):
            try fields.encode(Kind.accepted, forKey: .kind)
            try fields.encode(answer, forKey: .answer)
        case let .alreadyAnswered(answer):
            try fields.encode(Kind.alreadyAnswered, forKey: .kind)
            try fields.encode(answer, forKey: .answer)
        }
    }
}

/// The winning answer, also returned to a second device that lost the race.
public struct CheckpointAnswer: Codable, Equatable, Sendable {
    public let runStepId: RunStepId
    public let generation: UInt64
    public let answeredAt: Int64
    public let answeredValue: String
    public let answeredFrom: String
    public let answeredBy: CheckpointParty

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case generation
        case runStepId = "run_step_id"
        case answeredAt = "answered_at"
        case answeredValue = "answered_value"
        case answeredFrom = "answered_from"
        case answeredBy = "answered_by"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        runStepId = try fields.decode(RunStepId.self, forKey: .runStepId)
        generation = try fields.decode(UInt64.self, forKey: .generation)
        answeredAt = try fields.decode(Int64.self, forKey: .answeredAt)
        answeredValue = try fields.decode(String.self, forKey: .answeredValue)
        answeredFrom = try fields.decode(String.self, forKey: .answeredFrom)
        answeredBy = try fields.decode(CheckpointParty.self, forKey: .answeredBy)
    }
}
