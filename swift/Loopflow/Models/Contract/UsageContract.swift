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

public struct RepositoryUsageSeries: Codable, Equatable, Sendable {
    public let asOf: UnixSeconds
    public let repositories: [RepositoryUsage]
    public let unattributed: UsageMultiScale
    public let machines: [UsageMachineAttribution]
    public let syncError: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case asOf = "as_of"
        case repositories
        case unattributed
        case machines
        case syncError = "sync_error"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        asOf = try fields.decode(UnixSeconds.self, forKey: .asOf)
        repositories = try fields.decode([RepositoryUsage].self, forKey: .repositories)
        unattributed = try fields.decode(UsageMultiScale.self, forKey: .unattributed)
        machines = try fields.decode([UsageMachineAttribution].self, forKey: .machines)
        syncError = try fields.decode(String?.self, forKey: .syncError)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(asOf, forKey: .asOf)
        try fields.encode(repositories, forKey: .repositories)
        try fields.encode(unattributed, forKey: .unattributed)
        try fields.encode(machines, forKey: .machines)
        try fields.encode(syncError, forKey: .syncError)
    }
}

public struct RepositoryUsage: Codable, Equatable, Sendable {
    public let repositoryId: WorkId
    public let lastActivityAt: UnixSeconds?
    public let series: UsageMultiScale

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case repositoryId = "repository_id"
        case lastActivityAt = "last_activity_at"
        case series
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        repositoryId = try fields.decode(WorkId.self, forKey: .repositoryId)
        lastActivityAt = try fields.decode(UnixSeconds?.self, forKey: .lastActivityAt)
        series = try fields.decode(UsageMultiScale.self, forKey: .series)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(repositoryId, forKey: .repositoryId)
        try fields.encode(lastActivityAt, forKey: .lastActivityAt)
        try fields.encode(series, forKey: .series)
    }
}

public struct UsageMultiScale: Codable, Equatable, Sendable {
    public let hours24: UsageScaleSeries
    public let days7: UsageScaleSeries
    public let days30: UsageScaleSeries

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case hours24 = "hours_24"
        case days7 = "days_7"
        case days30 = "days_30"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        hours24 = try fields.decode(UsageScaleSeries.self, forKey: .hours24)
        days7 = try fields.decode(UsageScaleSeries.self, forKey: .days7)
        days30 = try fields.decode(UsageScaleSeries.self, forKey: .days30)
    }
}

public struct UsageScaleSeries: Codable, Equatable, Sendable {
    public let bucketSeconds: UInt64
    public let buckets: [UsageBucket]
    public let totals: UsageBucketTotals

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case bucketSeconds = "bucket_seconds"
        case buckets
        case totals
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        bucketSeconds = try fields.decode(UInt64.self, forKey: .bucketSeconds)
        buckets = try fields.decode([UsageBucket].self, forKey: .buckets)
        totals = try fields.decode(UsageBucketTotals.self, forKey: .totals)
    }
}

/// Rust flattens totals alongside start in each bucket.
public struct UsageBucket: Codable, Equatable, Sendable {
    public let start: UnixSeconds
    public let totals: UsageBucketTotals

    private enum CodingKeys: String, CodingKey { case start }

    public init(from decoder: Decoder) throws {
        let keys = UsageBucketTotals.CodingKeys.allCases.map(\.rawValue) + [CodingKeys.start.rawValue]
        try decoder.rejectUnknownContractFields(except: keys)
        start = try decoder.container(keyedBy: CodingKeys.self).decode(UnixSeconds.self, forKey: .start)
        totals = try UsageBucketTotals(fields: decoder.container(keyedBy: UsageBucketTotals.CodingKeys.self))
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(start, forKey: .start)
        try totals.encode(to: encoder)
    }
}

public struct UsageBucketTotals: Codable, Equatable, Sendable {
    public let turns: UInt64
    public let meteredTurns: UInt64
    public let pricedTurns: UInt64
    public let cachedInputTokens: UInt64?
    public let uncachedInputTokens: UInt64?
    public let outputTokens: UInt64?
    public let costUsd: Double?

    fileprivate enum CodingKeys: String, CodingKey, CaseIterable {
        case turns
        case meteredTurns = "metered_turns"
        case pricedTurns = "priced_turns"
        case cachedInputTokens = "cached_input_tokens"
        case uncachedInputTokens = "uncached_input_tokens"
        case outputTokens = "output_tokens"
        case costUsd = "cost_usd"
    }

    public init(from decoder: Decoder) throws {
        try self.init(fields: decoder.contractFields(CodingKeys.self))
    }

    fileprivate init(fields: KeyedDecodingContainer<CodingKeys>) throws {
        turns = try fields.decode(UInt64.self, forKey: .turns)
        meteredTurns = try fields.decode(UInt64.self, forKey: .meteredTurns)
        pricedTurns = try fields.decode(UInt64.self, forKey: .pricedTurns)
        cachedInputTokens = try fields.decode(UInt64?.self, forKey: .cachedInputTokens)
        uncachedInputTokens = try fields.decode(UInt64?.self, forKey: .uncachedInputTokens)
        outputTokens = try fields.decode(UInt64?.self, forKey: .outputTokens)
        costUsd = try fields.decode(Double?.self, forKey: .costUsd)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(turns, forKey: .turns)
        try fields.encode(meteredTurns, forKey: .meteredTurns)
        try fields.encode(pricedTurns, forKey: .pricedTurns)
        try fields.encode(cachedInputTokens, forKey: .cachedInputTokens)
        try fields.encode(uncachedInputTokens, forKey: .uncachedInputTokens)
        try fields.encode(outputTokens, forKey: .outputTokens)
        try fields.encode(costUsd, forKey: .costUsd)
    }
}

public struct UsageMachineAttribution: Codable, Equatable, Sendable {
    public let machineId: String
    public let status: UsageMachineStatus
    public let dailySyncedAt: UnixSeconds?
    public let hourlySyncedAt: UnixSeconds?
    public let missingHourlyTurns: UInt64

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case machineId = "machine_id"
        case status
        case dailySyncedAt = "daily_synced_at"
        case hourlySyncedAt = "hourly_synced_at"
        case missingHourlyTurns = "missing_hourly_turns"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        machineId = try fields.decode(String.self, forKey: .machineId)
        status = try fields.decode(UsageMachineStatus.self, forKey: .status)
        dailySyncedAt = try fields.decode(UnixSeconds?.self, forKey: .dailySyncedAt)
        hourlySyncedAt = try fields.decode(UnixSeconds?.self, forKey: .hourlySyncedAt)
        missingHourlyTurns = try fields.decode(UInt64.self, forKey: .missingHourlyTurns)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(machineId, forKey: .machineId)
        try fields.encode(status, forKey: .status)
        try fields.encode(dailySyncedAt, forKey: .dailySyncedAt)
        try fields.encode(hourlySyncedAt, forKey: .hourlySyncedAt)
        try fields.encode(missingHourlyTurns, forKey: .missingHourlyTurns)
    }
}

public enum UsageMachineStatus: String, Codable, Sendable {
    case complete
    case hourlyMissing = "hourly_missing"
    case neverReported = "never_reported"
}
