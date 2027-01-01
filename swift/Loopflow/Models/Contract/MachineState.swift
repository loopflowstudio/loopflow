/// All Machines, with repository visibility determined before filtering execution.
public struct FleetState: Codable, Equatable, Sendable {
    public let machines: [MachineReading<MachineState>]
    public let setAside: SetAside

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case machines
        case setAside = "set_aside"
    }

    public init(machines: [MachineReading<MachineState>], setAside: SetAside) {
        self.machines = machines
        self.setAside = setAside
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machines = try fields.decode([MachineReading<MachineState>].self, forKey: .machines)
        setAside = try fields.decode(SetAside.self, forKey: .setAside)
    }
}

public enum SetAside: Codable, Equatable, Sendable {
    case known(repositories: [WorkId])
    case unknown(sentence: String)

    private enum CodingKeys: String, CodingKey {
        case state, repositories, sentence
    }

    private enum State: String, Codable {
        case known, unknown
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(State.self, forKey: .state) {
        case .known:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.state, .repositories])
            self = .known(repositories: try fields.decode([WorkId].self, forKey: .repositories))
        case .unknown:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.state, .sentence])
            self = .unknown(sentence: try fields.decode(String.self, forKey: .sentence))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .known(let repositories):
            try fields.encode(State.known, forKey: .state)
            try fields.encode(repositories, forKey: .repositories)
        case .unknown(let sentence):
            try fields.encode(State.unknown, forKey: .state)
            try fields.encode(sentence, forKey: .sentence)
        }
    }
}

/// One Machine's execution side of the planning and execution join.
public struct MachineState: Codable, Equatable, Sendable {
    public let observedAt: UnixSeconds
    /// The `planning` revision this reading saw. Mirrors Rust's `MachineState.read_at`.
    public let readAt: Revisions
    public let repositories: [RepositoryRegistration]
    public let works: [WorkExecution]
    public let unboundWorkspaces: [Workspace]
    public let unboundSessions: [SessionStatus]
    public let providerLimits: [ProviderLimit]
    public let disk: DiskNotice?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case works, disk, repositories
        case providerLimits = "provider_limits"
        case observedAt = "observed_at"
        case readAt = "read_at"
        case unboundWorkspaces = "unbound_workspaces"
        case unboundSessions = "unbound_sessions"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        observedAt = try fields.decode(UnixSeconds.self, forKey: .observedAt)
        readAt = try fields.decode(Revisions.self, forKey: .readAt)
        repositories = try fields.decode([RepositoryRegistration].self, forKey: .repositories)
        works = try fields.decode([WorkExecution].self, forKey: .works)
        unboundWorkspaces = try fields.decode([Workspace].self, forKey: .unboundWorkspaces)
        unboundSessions = try fields.decode([SessionStatus].self, forKey: .unboundSessions)
        providerLimits = try fields.decode([ProviderLimit].self, forKey: .providerLimits)
        disk = try fields.decode(DiskNotice?.self, forKey: .disk)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(observedAt, forKey: .observedAt)
        try fields.encode(readAt, forKey: .readAt)
        try fields.encode(repositories, forKey: .repositories)
        try fields.encode(works, forKey: .works)
        try fields.encode(unboundWorkspaces, forKey: .unboundWorkspaces)
        try fields.encode(unboundSessions, forKey: .unboundSessions)
        try fields.encode(providerLimits, forKey: .providerLimits)
        try fields.encode(disk, forKey: .disk)
    }
}

public struct RepositoryRegistration: Codable, Equatable, Sendable {
    public let repositoryId: WorkId
    public let path: String
    public let standing: RegistrationStanding
    public let launchable: Bool
    public let foundAt: [String]
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case repositoryId = "repository_id"
        case path, standing, launchable, sentence
        case foundAt = "found_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        repositoryId = try fields.decode(WorkId.self, forKey: .repositoryId)
        path = try fields.decode(String.self, forKey: .path)
        standing = try fields.decode(RegistrationStanding.self, forKey: .standing)
        launchable = try fields.decode(Bool.self, forKey: .launchable)
        foundAt = try fields.decode([String].self, forKey: .foundAt)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }
}

public enum RegistrationStanding: String, Codable, Equatable, Sendable {
    case current, temporary
    case earlierId = "earlier_id"
    case notSelected = "not_selected"
    case checkoutMissing = "checkout_missing"
}

/// One sentence about a Machine's free space or disk cleaner; absent when healthy.
public struct DiskNotice: Codable, Equatable, Sendable {
    public let condition: DiskCondition
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case condition, sentence
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        condition = try fields.decode(DiskCondition.self, forKey: .condition)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }
}

public enum DiskCondition: String, Codable, Equatable, Sendable {
    case warning, unknown
}

public struct WorkAgent: Codable, Equatable, Sendable {
    public let sessionId: String
    public let harness: String
    public let model: String?
    public let label: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case sessionId = "session_id"
        case harness, model, label
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        sessionId = try fields.decode(String.self, forKey: .sessionId)
        harness = try fields.decode(String.self, forKey: .harness)
        model = try fields.decode(String?.self, forKey: .model)
        label = try fields.decode(String.self, forKey: .label)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(sessionId, forKey: .sessionId)
        try fields.encode(harness, forKey: .harness)
        try fields.encode(model, forKey: .model)
        try fields.encode(label, forKey: .label)
    }
}

public enum QueuedCompletionStatus: String, Codable, Equatable, Sendable {
    case waiting, failed
}

public struct QueuedCompletion: Codable, Equatable, Sendable {
    public let status: QueuedCompletionStatus
    public let word: String
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case status, word, sentence
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        status = try fields.decode(QueuedCompletionStatus.self, forKey: .status)
        word = try fields.decode(String.self, forKey: .word)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }
}

public struct WorkExecution: Codable, Equatable, Sendable {
    public let workId: WorkId
    public let attended: Bool
    public let auto: Bool
    public let status: WorkExecutionStatus
    public let failed: Bool
    public let statusWord: String?
    public let completion: QueuedCompletion?
    public let primaryRun: RunStatus?
    /// The live agent running the primary Run's current step on this Machine while this Work is working.
    public let agent: WorkAgent?
    public let checkpoints: [Checkpoint]
    public let workspaces: [Workspace]
    public let sessions: [SessionStatus]
    /// The saved primary conversation; `sessions` omits it once its terminal stops.
    public let primarySessionId: String?
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workspaces, sessions, sentence, attended, auto, status, failed, completion, agent
        case statusWord = "status_word"
        case workId = "work_id"
        case primaryRun = "primary_run"
        case checkpoints = "checkpoints"
        case primarySessionId = "primary_session_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        attended = try fields.decode(Bool.self, forKey: .attended)
        auto = try fields.decode(Bool.self, forKey: .auto)
        status = try fields.decode(WorkExecutionStatus.self, forKey: .status)
        failed = try fields.decode(Bool.self, forKey: .failed)
        statusWord = try fields.decode(String?.self, forKey: .statusWord)
        completion = try fields.decode(QueuedCompletion?.self, forKey: .completion)
        primaryRun = try fields.decode(RunStatus?.self, forKey: .primaryRun)
        agent = try fields.decode(WorkAgent?.self, forKey: .agent)
        checkpoints = try fields.decode([Checkpoint].self, forKey: .checkpoints)
        workspaces = try fields.decode([Workspace].self, forKey: .workspaces)
        sessions = try fields.decode([SessionStatus].self, forKey: .sessions)
        primarySessionId = try fields.decode(String?.self, forKey: .primarySessionId)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(attended, forKey: .attended)
        try fields.encode(auto, forKey: .auto)
        try fields.encode(status, forKey: .status)
        try fields.encode(failed, forKey: .failed)
        try fields.encode(statusWord, forKey: .statusWord)
        try fields.encode(completion, forKey: .completion)
        try fields.encode(primaryRun, forKey: .primaryRun)
        try fields.encode(agent, forKey: .agent)
        try fields.encode(checkpoints, forKey: .checkpoints)
        try fields.encode(workspaces, forKey: .workspaces)
        try fields.encode(sessions, forKey: .sessions)
        try fields.encode(primarySessionId, forKey: .primarySessionId)
        try fields.encode(sentence, forKey: .sentence)
    }

    /// When several live Machines report a Work, prefer the most urgent reading.
    public var statusPriority: Int {
        switch status {
        case .waiting: 4
        case .stopped where failed: 3
        case .working: 2
        case .stopped: 1
        case .idle: 0
        }
    }
}

public enum WorkExecutionStatus: String, Codable, Equatable, Sendable {
    case waiting, working, stopped, idle
}

public struct ProviderLimit: Codable, Equatable, Sendable {
    public let provider: String
    public let reason: String
    public let retryAt: UnixSeconds
    public let sentence: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case provider, reason, sentence
        case retryAt = "retry_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        provider = try fields.decode(String.self, forKey: .provider)
        reason = try fields.decode(String.self, forKey: .reason)
        retryAt = try fields.decode(UnixSeconds.self, forKey: .retryAt)
        sentence = try fields.decode(String.self, forKey: .sentence)
    }
}

/// What `work.auto` answers: the Machine that was changed and what it now shows.
public struct WorkAutoChange: Codable, Equatable, Sendable {
    public let machineId: String
    /// Auto was on before this.
    public let wasOn: Bool
    public let execution: WorkExecution

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case execution
        case machineId = "machine_id"
        case wasOn = "was_on"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machineId = try fields.decode(String.self, forKey: .machineId)
        wasOn = try fields.decode(Bool.self, forKey: .wasOn)
        execution = try fields.decode(WorkExecution.self, forKey: .execution)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(machineId, forKey: .machineId)
        try fields.encode(wasOn, forKey: .wasOn)
        try fields.encode(execution, forKey: .execution)
    }
}

/// What `work.attend` answers: the Machine that was changed and what it now shows.
public struct WorkAttendance: Codable, Equatable, Sendable {
    public let machineId: String
    public let execution: WorkExecution

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case execution
        case machineId = "machine_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machineId = try fields.decode(String.self, forKey: .machineId)
        execution = try fields.decode(WorkExecution.self, forKey: .execution)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(machineId, forKey: .machineId)
        try fields.encode(execution, forKey: .execution)
    }
}
