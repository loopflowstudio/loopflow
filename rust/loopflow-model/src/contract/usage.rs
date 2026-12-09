use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
