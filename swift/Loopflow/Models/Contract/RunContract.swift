/// Start a new primary Run. Repeating the exact request recovers its IDs.
public struct RunAdmitRequest: Codable, Equatable, Sendable {
    public let creationId: String
    public let workId: WorkId
    public let machine: String?
    public let flow: FlowSelector?
    public let from: String?
    public let agent: String?
    public let approve: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case machine, flow, from, agent, approve
        case creationId = "creation_id"
        case workId = "work_id"
    }

    public init(creationId: String, workId: WorkId, machine: String?, flow: FlowSelector?, from: String?, agent: String?, approve: Bool) {
        self.creationId = creationId
        self.workId = workId
        self.machine = machine
        self.flow = flow
        self.from = from
        self.agent = agent
        self.approve = approve
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        creationId = try fields.decode(String.self, forKey: .creationId)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        machine = try fields.decode(String?.self, forKey: .machine)
        flow = try fields.decode(FlowSelector?.self, forKey: .flow)
        from = try fields.decode(String?.self, forKey: .from)
        agent = try fields.decode(String?.self, forKey: .agent)
        approve = try fields.decode(Bool.self, forKey: .approve)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(creationId, forKey: .creationId)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(machine, forKey: .machine)
        try fields.encode(flow, forKey: .flow)
        try fields.encode(from, forKey: .from)
        try fields.encode(agent, forKey: .agent)
        try fields.encode(approve, forKey: .approve)
    }
}

public enum FlowSelector: Codable, Equatable, Sendable {
    case named(name: String)
    case inline(yaml: String)

    private enum CodingKeys: String, CodingKey {
        case kind, name, yaml
    }

    private enum Kind: String, Codable {
        case named
        case inline
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .named:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .name])
            self = .named(name: try fields.decode(String.self, forKey: .name))
        case .inline:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .yaml])
            self = .inline(yaml: try fields.decode(String.self, forKey: .yaml))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .named(name):
            try fields.encode(Kind.named, forKey: .kind)
            try fields.encode(name, forKey: .name)
        case let .inline(yaml):
            try fields.encode(Kind.inline, forKey: .kind)
            try fields.encode(yaml, forKey: .yaml)
        }
    }
}

public struct RunAdmitResult: Codable, Equatable, Sendable {
    public let creationId: String
    public let workId: WorkId
    public let workspace: Workspace
    public let runId: RunId
    public let state: RunState
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workspace, state, sentence
        case creationId = "creation_id"
        case workId = "work_id"
        case runId = "run_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        creationId = try fields.decode(String.self, forKey: .creationId)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        workspace = try fields.decode(Workspace.self, forKey: .workspace)
        runId = try fields.decode(RunId.self, forKey: .runId)
        state = try fields.decode(RunState.self, forKey: .state)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }
}

public struct Run: Codable, Equatable, Sendable {
    public let status: RunStatus
    public let workId: WorkId?
    public let workspaceId: WorkspaceId?
    public let isPrimary: Bool
    public let flow: FlowSource
    public let steps: [RunStep]
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case status, flow, steps, sentence
        case workId = "work_id"
        case workspaceId = "workspace_id"
        case isPrimary = "is_primary"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        status = try fields.decode(RunStatus.self, forKey: .status)
        workId = try fields.decode(WorkId?.self, forKey: .workId)
        workspaceId = try fields.decode(WorkspaceId?.self, forKey: .workspaceId)
        isPrimary = try fields.decode(Bool.self, forKey: .isPrimary)
        flow = try fields.decode(FlowSource.self, forKey: .flow)
        steps = try fields.decode([RunStep].self, forKey: .steps)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(status, forKey: .status)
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

    init(entries: [ListedRun], next: RunId?) {
        self.entries = entries
        self.next = next
    }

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

public struct RunStatus: Codable, Hashable, Sendable {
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

public enum RunState: String, Codable, Hashable, Sendable {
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
    public let exitCode: Int32?
    public let error: String?
    public let stop: Stop?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, name, state, stop, error
        case executionOrdinal = "execution_ordinal"
        case sessionId = "session_id"
        case exitCode = "exit_code"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(RunStepId.self, forKey: .id)
        executionOrdinal = try fields.decode(UInt64.self, forKey: .executionOrdinal)
        name = try fields.decode(String.self, forKey: .name)
        state = try fields.decode(RunStepState.self, forKey: .state)
        sessionId = try fields.decode(String?.self, forKey: .sessionId)
        exitCode = try fields.decode(Int32?.self, forKey: .exitCode)
        error = try fields.decode(String?.self, forKey: .error)
        stop = try fields.decode(Stop?.self, forKey: .stop)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(executionOrdinal, forKey: .executionOrdinal)
        try fields.encode(name, forKey: .name)
        try fields.encode(state, forKey: .state)
        try fields.encode(sessionId, forKey: .sessionId)
        try fields.encode(exitCode, forKey: .exitCode)
        try fields.encode(error, forKey: .error)
        try fields.encode(stop, forKey: .stop)
    }
}

public enum RunStepState: String, Codable, Sendable, Equatable {
    case running, waiting, succeeded, failed, interrupted
}

public enum Stop: Codable, Equatable, Sendable {
    case checkpoint(Checkpoint)
    case externalWait(ExternalWait)

    private enum CodingKeys: String, CodingKey { case kind }
    private enum Kind: String, Codable {
        case checkpoint
        case externalWait = "external_wait"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .checkpoint: self = .checkpoint(try Checkpoint(from: decoder, tagged: true))
        case .externalWait: self = .externalWait(try ExternalWait(from: decoder))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .checkpoint(checkpoint):
            try fields.encode(Kind.checkpoint, forKey: .kind)
            try checkpoint.encode(to: encoder)
        case let .externalWait(wait):
            try fields.encode(Kind.externalWait, forKey: .kind)
            try wait.encode(to: encoder)
        }
    }
}

public struct ExternalWait: Codable, Equatable, Sendable {
    public let runStepId: RunStepId
    public let runId: RunId
    public let workId: WorkId?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case runStepId = "run_step_id"
        case runId = "run_id"
        case workId = "work_id"
    }

    public init(from decoder: Decoder) throws {
        try decoder.rejectUnknownContractFields(except: CodingKeys.allCases.map(\.stringValue) + ["kind"])
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        runStepId = try fields.decode(RunStepId.self, forKey: .runStepId)
        runId = try fields.decode(RunId.self, forKey: .runId)
        workId = try fields.decode(WorkId?.self, forKey: .workId)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(runStepId, forKey: .runStepId)
        try fields.encode(runId, forKey: .runId)
        try fields.encode(workId, forKey: .workId)
    }
}

public struct Checkpoint: Codable, Equatable, Sendable {
    public let stopId: StopId
    public let runStepId: RunStepId
    public let runId: RunId
    public let workId: WorkId?
    public let generation: UInt64
    public let question: String
    public let options: [CheckpointOption]
    public let pagePath: String?
    public let answer: CheckpointAnswer?
    public let addressee: CheckpointParty

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case generation, question, options, addressee, answer
        case stopId = "stop_id"
        case runStepId = "run_step_id"
        case runId = "run_id"
        case workId = "work_id"
        case pagePath = "page_path"
    }

    public init(from decoder: Decoder) throws {
        try self.init(from: decoder, tagged: false)
    }

    fileprivate init(from decoder: Decoder, tagged: Bool) throws {
        try decoder.rejectUnknownContractFields(except: CodingKeys.allCases.map(\.stringValue) + (tagged ? ["kind"] : []))
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        stopId = try fields.decode(StopId.self, forKey: .stopId)
        runStepId = try fields.decode(RunStepId.self, forKey: .runStepId)
        runId = try fields.decode(RunId.self, forKey: .runId)
        workId = try fields.decode(WorkId?.self, forKey: .workId)
        generation = try fields.decode(UInt64.self, forKey: .generation)
        question = try fields.decode(String.self, forKey: .question)
        options = try fields.decode([CheckpointOption].self, forKey: .options)
        pagePath = try fields.decode(String?.self, forKey: .pagePath)
        answer = try fields.decode(CheckpointAnswer?.self, forKey: .answer)
        addressee = try fields.decode(CheckpointParty.self, forKey: .addressee)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(stopId, forKey: .stopId)
        try fields.encode(runStepId, forKey: .runStepId)
        try fields.encode(runId, forKey: .runId)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(generation, forKey: .generation)
        try fields.encode(question, forKey: .question)
        try fields.encode(options, forKey: .options)
        try fields.encode(pagePath, forKey: .pagePath)
        try fields.encode(answer, forKey: .answer)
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
    public let reason: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case generation, value, reason
        case runStepId = "run_step_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        runStepId = try fields.decode(RunStepId.self, forKey: .runStepId)
        generation = try fields.decode(UInt64.self, forKey: .generation)
        value = try fields.decode(String.self, forKey: .value)
        reason = try fields.decode(String?.self, forKey: .reason)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(runStepId, forKey: .runStepId)
        try fields.encode(generation, forKey: .generation)
        try fields.encode(value, forKey: .value)
        try fields.encode(reason, forKey: .reason)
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

public enum CheckpointOutcome: Codable, Equatable, Sendable {
    case waiting
    case answered(answer: CheckpointAnswer)
    case stale
    case notFound

    private enum CodingKeys: String, CodingKey { case kind, answer }
    private enum Kind: String, Codable { case waiting, answered, stale, notFound = "not_found" }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try fields.decode(Kind.self, forKey: .kind)
        try decoder.rejectUnknownContractFields(except: kind == .answered ? [CodingKeys.kind, .answer] : [.kind])
        switch kind {
        case .waiting: self = .waiting
        case .answered: self = .answered(answer: try fields.decode(CheckpointAnswer.self, forKey: .answer))
        case .stale: self = .stale
        case .notFound: self = .notFound
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .waiting: try fields.encode(Kind.waiting, forKey: .kind)
        case .answered(let answer):
            try fields.encode(Kind.answered, forKey: .kind)
            try fields.encode(answer, forKey: .answer)
        case .stale: try fields.encode(Kind.stale, forKey: .kind)
        case .notFound: try fields.encode(Kind.notFound, forKey: .kind)
        }
    }
}

/// The winning answer, also returned to a second device that lost the race.
public struct CheckpointAnswer: Codable, Equatable, Sendable {
    public let runStepId: RunStepId
    public let generation: UInt64
    public let answeredAt: UnixSeconds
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
        answeredAt = try fields.decode(UnixSeconds.self, forKey: .answeredAt)
        answeredValue = try fields.decode(String.self, forKey: .answeredValue)
        answeredFrom = try fields.decode(String.self, forKey: .answeredFrom)
        answeredBy = try fields.decode(CheckpointParty.self, forKey: .answeredBy)
    }
}
