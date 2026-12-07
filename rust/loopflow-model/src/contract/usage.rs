use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::id::WorkId;

/// Aggregates over one scope and time window. Amounts and shares describe
/// known prices only. Missing prices are never counted as zero.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageReport {
    pub skills: Vec<SkillUsage>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub total_cost_usd: Option<f64>,
    /// At most ten priced Tasks in descending spend order.
    pub top_tasks: Vec<TaskSpend>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub average_task_cost_usd: Option<f64>,
    pub priced_task_count: u64,
    pub task_count: u64,
}

impl UsageReport {
    pub fn empty() -> Self {
        Self {
            skills: Vec::new(),
            total_cost_usd: None,
            top_tasks: Vec::new(),
            average_task_cost_usd: None,
            priced_task_count: 0,
            task_count: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillUsage {
    pub skill: String,
    pub turns: u64,
    pub tokens: u64,
    /// Null when no turn has a recorded route.
    #[serde(deserialize_with = "Option::deserialize")]
    pub fallbacks: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_usd: Option<f64>,
    /// Fraction of known total spend, absent when it cannot be computed.
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_share: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskSpend {
    pub work_id: WorkId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub cost_usd: Option<f64>,
}
