/// Aggregates over one scope and time window. Amounts and shares describe
/// known prices only. Missing prices are never counted as zero.
public struct UsageReport: Codable, Equatable, Sendable {
    public let skills: [SkillUsage]
    public let totalCostUsd: Double?
    /// At most ten priced Tasks in descending spend order.
    public let topTasks: [TaskSpend]
    public let averageTaskCostUsd: Double?
    public let pricedTaskCount: UInt64
    public let taskCount: UInt64

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case skills
        case totalCostUsd = "total_cost_usd"
        case topTasks = "top_tasks"
        case averageTaskCostUsd = "average_task_cost_usd"
        case pricedTaskCount = "priced_task_count"
        case taskCount = "task_count"
    }

    public init(skills: [SkillUsage] = [], totalCostUsd: Double? = nil, topTasks: [TaskSpend] = [],
                averageTaskCostUsd: Double? = nil, pricedTaskCount: UInt64 = 0, taskCount: UInt64 = 0) {
        self.skills = skills
        self.totalCostUsd = totalCostUsd
        self.topTasks = topTasks
        self.averageTaskCostUsd = averageTaskCostUsd
        self.pricedTaskCount = pricedTaskCount
        self.taskCount = taskCount
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        skills = try fields.decode([SkillUsage].self, forKey: .skills)
        totalCostUsd = try fields.decode(Double?.self, forKey: .totalCostUsd)
        topTasks = try fields.decode([TaskSpend].self, forKey: .topTasks)
        averageTaskCostUsd = try fields.decode(Double?.self, forKey: .averageTaskCostUsd)
        pricedTaskCount = try fields.decode(UInt64.self, forKey: .pricedTaskCount)
        taskCount = try fields.decode(UInt64.self, forKey: .taskCount)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(skills, forKey: .skills)
        try fields.encode(totalCostUsd, forKey: .totalCostUsd)
        try fields.encode(topTasks, forKey: .topTasks)
        try fields.encode(averageTaskCostUsd, forKey: .averageTaskCostUsd)
        try fields.encode(pricedTaskCount, forKey: .pricedTaskCount)
        try fields.encode(taskCount, forKey: .taskCount)
    }
}

public struct SkillUsage: Codable, Equatable, Sendable {
    public let skill: String
    public let turns: UInt64
    public let tokens: UInt64
    public let fallbacks: UInt64?
    public let costUsd: Double?
    /// Fraction of known total spend, absent when it cannot be computed.
    public let costShare: Double?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case skill, turns, tokens, fallbacks
        case costUsd = "cost_usd"
        case costShare = "cost_share"
    }

    public init(skill: String, turns: UInt64 = 0, tokens: UInt64 = 0, fallbacks: UInt64? = 0,
                costUsd: Double? = nil, costShare: Double? = nil) {
        self.skill = skill
        self.turns = turns
        self.tokens = tokens
        self.fallbacks = fallbacks
        self.costUsd = costUsd
        self.costShare = costShare
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        skill = try fields.decode(String.self, forKey: .skill)
        turns = try fields.decode(UInt64.self, forKey: .turns)
        tokens = try fields.decode(UInt64.self, forKey: .tokens)
        fallbacks = try fields.decode(UInt64?.self, forKey: .fallbacks)
        costUsd = try fields.decode(Double?.self, forKey: .costUsd)
        costShare = try fields.decode(Double?.self, forKey: .costShare)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(skill, forKey: .skill)
        try fields.encode(turns, forKey: .turns)
        try fields.encode(tokens, forKey: .tokens)
        try fields.encode(fallbacks, forKey: .fallbacks)
        try fields.encode(costUsd, forKey: .costUsd)
        try fields.encode(costShare, forKey: .costShare)
    }
}

public struct TaskSpend: Codable, Equatable, Sendable {
    public let workId: WorkId
    public let costUsd: Double?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workId = "work_id"
        case costUsd = "cost_usd"
    }

    public init(workId: WorkId, costUsd: Double? = nil) {
        self.workId = workId
        self.costUsd = costUsd
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        costUsd = try fields.decode(Double?.self, forKey: .costUsd)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(costUsd, forKey: .costUsd)
    }
}
