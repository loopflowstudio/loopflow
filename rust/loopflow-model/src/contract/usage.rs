use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::UnixSeconds;
use crate::durable::{MachineId, RepositoryId};
use crate::id::WorkId;

/// Reported token counts and known cost. Missing measurements are null.
/// Input includes uncached tokens, cache reads, and cache writes. Cached
/// input is the subset read from cache.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenUsage {
    #[serde(deserialize_with = "Option::deserialize")]
    pub input_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cached_input_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub output_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_usd: Option<f64>,
}

impl TokenUsage {
    pub const UNREPORTED: Self = Self {
        input_tokens: None,
        cached_input_tokens: None,
        output_tokens: None,
        cost_usd: None,
    };
}

/// Aggregates over one scope and time window. Amounts and shares describe
/// known prices only. Missing prices are never counted as zero.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageReport {
    pub skills: Vec<SkillUsage>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub total_cost_usd: Option<f64>,
    /// At most ten priced Work entries in descending spend order.
    pub top_works: Vec<WorkUsage>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub average_work_cost_usd: Option<f64>,
    pub priced_work_count: u64,
    pub work_count: u64,
}

impl UsageReport {
    pub fn empty() -> Self {
        Self {
            skills: Vec::new(),
            total_cost_usd: None,
            top_works: Vec::new(),
            average_work_cost_usd: None,
            priced_work_count: 0,
            work_count: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillUsage {
    pub skill: String,
    pub turns: u64,
    /// Null when no turn has a recorded route.
    #[serde(deserialize_with = "Option::deserialize")]
    pub fallbacks: Option<u64>,
    pub usage: TokenUsage,
    /// Fraction of known total spend, absent when it cannot be computed.
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_share: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkUsage {
    pub work_id: WorkId,
    pub usage: TokenUsage,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepositoryUsageSeries {
    pub as_of: UnixSeconds,
    pub repositories: Vec<RepositoryUsage>,
    pub unattributed: UsageMultiScale,
    pub machines: Vec<UsageMachineAttribution>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub sync_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepositoryUsage {
    pub repository_id: RepositoryId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub last_activity_at: Option<UnixSeconds>,
    pub series: UsageMultiScale,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageMultiScale {
    pub hours_24: UsageScaleSeries,
    pub days_7: UsageScaleSeries,
    pub days_30: UsageScaleSeries,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageScaleSeries {
    pub bucket_seconds: u64,
    pub buckets: Vec<UsageBucket>,
    pub totals: UsageBucketTotals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageBucket {
    pub start: UnixSeconds,
    pub turns: u64,
    pub metered_turns: u64,
    pub priced_turns: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cached_input_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub uncached_input_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub output_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageBucketTotals {
    pub turns: u64,
    pub metered_turns: u64,
    pub priced_turns: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cached_input_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub uncached_input_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub output_tokens: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageMachineAttribution {
    pub machine_id: MachineId,
    pub status: UsageMachineStatus,
    #[serde(deserialize_with = "Option::deserialize")]
    pub daily_synced_at: Option<UnixSeconds>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub hourly_synced_at: Option<UnixSeconds>,
    pub missing_hourly_turns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UsageMachineStatus {
    Complete,
    HourlyMissing,
    NeverReported,
}
