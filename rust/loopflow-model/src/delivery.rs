use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PrPhase {
    Working,
    Publishing,
    Open,
    Merged,
    Abandoned,
}

impl PrPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Publishing => "publishing",
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Abandoned => "abandoned",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Working | Self::Publishing | Self::Open)
    }

    pub fn is_settled(self) -> bool {
        matches!(self, Self::Merged | Self::Abandoned)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PrLandingDataError {
    #[error("invalid PR landing: {0}")]
    InvalidInvariant(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PrLandingState {
    Watching,
    Repairing,
    Merged,
    Closed,
    Blocked,
}

impl PrLandingState {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Merged | Self::Closed)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Watching => "watching",
            Self::Repairing => "repairing",
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::Blocked => "blocked",
        }
    }
}

impl FromStr for PrLandingState {
    type Err = PrLandingDataError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "watching" => Ok(Self::Watching),
            "repairing" => Ok(Self::Repairing),
            "merged" => Ok(Self::Merged),
            "closed" => Ok(Self::Closed),
            "blocked" => Ok(Self::Blocked),
            _ => Err(PrLandingDataError::InvalidInvariant(format!(
                "invalid stored landing state: {value}"
            ))),
        }
    }
}
