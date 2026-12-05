//! The Machine's record of failed-CI recovery.

use super::{Error, ErrorCode, Result};
use crate::ops::ci::CiReportDto;

/// `repo.ci`: how failed CI was detected, repaired and landed since
/// `since` (`7d`, `24h`, or an RFC 3339 instant), as `lf repo ci` does.
pub fn ci(since: &str, wave: Option<&str>, repo: Option<&str>) -> Result<CiReportDto> {
    crate::ops::ci::report(since, wave, repo)
        .map_err(|error| Error::refused(&error, ErrorCode::Unavailable))
}

#[cfg(test)]
mod tests {
    use super::CiReportDto;

    #[test]
    fn ci_report_matches_the_shared_fixture_without_defaults() {
        let ci: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/dto/server/repo_ci_report.json"
        ))
        .unwrap();
        let report: CiReportDto = serde_json::from_value(ci["result"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&report).unwrap(), ci["result"]);
        assert_eq!(report.summary.incidents, report.incidents.len());
        assert!(
            serde_json::from_str::<CiReportDto>(r#"{"since":"2026-11-01T00:00:00Z"}"#).is_err()
        );
    }
}
