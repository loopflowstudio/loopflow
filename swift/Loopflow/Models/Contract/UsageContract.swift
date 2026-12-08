/// Input includes uncached tokens, cache reads, and cache writes.
/// Cached input is the subset read from cache. Missing measurements are null.
public struct TokenUsage: Codable, Equatable, Sendable {
    public let inputTokens: UInt64?
    public let cachedInputTokens: UInt64?
    public let outputTokens: UInt64?
    public let costUsd: Double?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case inputTokens = "input_tokens"
        case cachedInputTokens = "cached_input_tokens"
        case outputTokens = "output_tokens"
        case costUsd = "cost_usd"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        inputTokens = try fields.decode(UInt64?.self, forKey: .inputTokens)
        cachedInputTokens = try fields.decode(UInt64?.self, forKey: .cachedInputTokens)
        outputTokens = try fields.decode(UInt64?.self, forKey: .outputTokens)
        costUsd = try fields.decode(Double?.self, forKey: .costUsd)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(inputTokens, forKey: .inputTokens)
        try fields.encode(cachedInputTokens, forKey: .cachedInputTokens)
        try fields.encode(outputTokens, forKey: .outputTokens)
        try fields.encode(costUsd, forKey: .costUsd)
    }
}

public struct UsageReport: Codable, Equatable, Sendable {
    public let skills: [SkillUsage]
    public let totalCostUsd: Double?
    public let topWorks: [WorkUsage]
    public let averageWorkCostUsd: Double?
    public let pricedWorkCount: UInt64
    public let workCount: UInt64

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case skills
        case totalCostUsd = "total_cost_usd"
        case topWorks = "top_works"
        case averageWorkCostUsd = "average_work_cost_usd"
        case pricedWorkCount = "priced_work_count"
        case workCount = "work_count"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        skills = try fields.decode([SkillUsage].self, forKey: .skills)
        totalCostUsd = try fields.decode(Double?.self, forKey: .totalCostUsd)
        topWorks = try fields.decode([WorkUsage].self, forKey: .topWorks)
        averageWorkCostUsd = try fields.decode(Double?.self, forKey: .averageWorkCostUsd)
        pricedWorkCount = try fields.decode(UInt64.self, forKey: .pricedWorkCount)
        workCount = try fields.decode(UInt64.self, forKey: .workCount)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(skills, forKey: .skills)
        try fields.encode(totalCostUsd, forKey: .totalCostUsd)
        try fields.encode(topWorks, forKey: .topWorks)
        try fields.encode(averageWorkCostUsd, forKey: .averageWorkCostUsd)
        try fields.encode(pricedWorkCount, forKey: .pricedWorkCount)
        try fields.encode(workCount, forKey: .workCount)
    }
}

public struct SkillUsage: Codable, Equatable, Sendable {
    public let skill: String
    public let turns: UInt64
    public let fallbacks: UInt64?
    public let usage: TokenUsage
    public let costShare: Double?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case skill
        case turns
        case fallbacks
        case usage
        case costShare = "cost_share"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        skill = try fields.decode(String.self, forKey: .skill)
        turns = try fields.decode(UInt64.self, forKey: .turns)
        fallbacks = try fields.decode(UInt64?.self, forKey: .fallbacks)
        usage = try fields.decode(TokenUsage.self, forKey: .usage)
        costShare = try fields.decode(Double?.self, forKey: .costShare)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(skill, forKey: .skill)
        try fields.encode(turns, forKey: .turns)
        try fields.encode(fallbacks, forKey: .fallbacks)
        try fields.encode(usage, forKey: .usage)
        try fields.encode(costShare, forKey: .costShare)
    }
}

public struct WorkUsage: Codable, Equatable, Sendable {
    public let workId: WorkId
    public let usage: TokenUsage

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workId = "work_id"
        case usage
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        usage = try fields.decode(TokenUsage.self, forKey: .usage)
    }
}
