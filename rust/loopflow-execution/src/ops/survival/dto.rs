use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurvivalReport {
    pub r#ref: String,
    pub tip: String,
    pub as_of: i64,
    pub shallow_clone: bool,
    pub commits: CommitCounts,
    pub flow_coverage: FlowCoverage,
    pub excluded: ExcludedLines,
    pub by_flow: Vec<FlowSurvivalSummary>,
    pub pull_requests: Vec<PrSurvival>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitCounts {
    pub first_parent: usize,
    pub pull_requests: usize,
    pub direct: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowCoverage {
    pub prs: usize,
    pub with_task: usize,
    pub with_flow: usize,
    #[serde(deserialize_with = "Option::deserialize")]
    pub runs_since: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowSurvivalSummary {
    #[serde(deserialize_with = "Option::deserialize")]
    pub flow: Option<String>,
    pub has_task: bool,
    pub prs: usize,
    pub days_7: HorizonMedian,
    pub days_30: HorizonMedian,
    pub days_90: HorizonMedian,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HorizonMedian {
    #[serde(deserialize_with = "Option::deserialize")]
    pub median: Option<f64>,
    pub prs: usize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExcludedLines {
    pub lockfile: usize,
    pub generated: usize,
    pub golden: usize,
    pub fixture: usize,
}

impl ExcludedLines {
    pub(super) const ZERO: Self = Self {
        lockfile: 0,
        generated: 0,
        golden: 0,
        fixture: 0,
    };
    pub fn total(&self) -> usize {
        self.lockfile + self.generated + self.golden + self.fixture
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
pub enum PrFate {
    Reverted,
    Rewritten,
    BuiltOn,
    Untouched,
}

impl std::fmt::Display for PrFate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Reverted => "reverted",
            Self::Rewritten => "rewritten",
            Self::BuiltOn => "built_on",
            Self::Untouched => "untouched",
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrSurvival {
    pub number: u64,
    pub merge_commit: String,
    pub merged_at: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub task: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub flow: Option<String>,
    pub added_lines: usize,
    pub excluded: ExcludedLines,
    #[serde(deserialize_with = "Option::deserialize")]
    pub days_7: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub days_30: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub days_90: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub fate: Option<PrFate>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub fate_horizon_days: Option<u32>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub reverted_by_commit: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub reverted_by_pr: Option<u64>,
}

#[test]
fn report_wire_contract() {
    let mut value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/dto/repo_survival.json"
    ))
    .unwrap();
    let report: SurvivalReport = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(report).unwrap(), value);
    value["pull_requests"][0]
        .as_object_mut()
        .unwrap()
        .remove("days_90");
    assert!(serde_json::from_value::<SurvivalReport>(value).is_err());
}
