//! First-parent source line survival for merged pull requests.
mod classify;
mod dto;
mod history;
mod tracker;
pub use dto::*;

use anyhow::Result;
use loopflow_storage::sqlite::{pr_attributions::MergedPrAttributions, SqliteStore};
use std::collections::BTreeMap;
use std::path::Path;
use time::OffsetDateTime;

pub fn report(repo: &Path, git_ref: &str, since: Option<&str>) -> Result<SurvivalReport> {
    report_with_database(
        repo,
        git_ref,
        since,
        &crate::store::database_path_from_env()?,
    )
}

fn report_with_database(
    repo: &Path,
    git_ref: &str,
    since: Option<&str>,
    database: &Path,
) -> Result<SurvivalReport> {
    let root = history::git(repo, &["rev-parse", "--show-toplevel"])?;
    let repo = Path::new(&root);
    let tip = history::git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{git_ref}^{{commit}}"),
        ],
    )?;
    let as_of = history::git(repo, &["show", "-s", "--format=%ct", &tip, "--"])?.parse()?;
    let shallow_clone = history::git(repo, &["rev-parse", "--is-shallow-repository"])? == "true";
    let now = OffsetDateTime::from_unix_timestamp(as_of)?;
    let start = since
        .map(|s| crate::output::parse_since(s, now))
        .transpose()?
        .map(|t| t.unix_timestamp())
        .unwrap_or(i64::MIN);
    let attribution = if database.try_exists()? {
        let address = crate::repository::discover(repo)?;
        SqliteStore::open_read_only(database, crate::store::token_key::encryption_key)?
            .merged_pr_attributions(&address.to_string())?
    } else {
        MergedPrAttributions::default()
    };
    let attributes = classify::attributes(repo, &tip)?;
    let mut tracker = tracker::Tracker::default();
    let mut first_parent = 0;
    history::walk(repo, &tip, |mut commit| {
        // Ownership and revert evidence both need the PR number at apply time.
        if let Some(pr) = attribution.by_sha.get(&commit.sha) {
            commit.number = Some(pr.number);
        }
        if commit.time >= start {
            first_parent += 1
        }
        tracker.apply(commit, as_of, &attributes)
    })?;
    let mut pull_requests = tracker.finish(as_of);
    pull_requests.retain(|pr| pr.merged_at >= start);
    let prs = pull_requests.len();
    let mut excluded = ExcludedLines::ZERO;
    for pr in &mut pull_requests {
        if let Some(record) = attribution
            .by_sha
            .get(&pr.merge_commit)
            .or_else(|| attribution.by_number.get(&pr.number))
        {
            pr.task.clone_from(&record.task);
            pr.flow.clone_from(&record.flow);
        }
        excluded.lockfile += pr.excluded.lockfile;
        excluded.generated += pr.excluded.generated;
        excluded.golden += pr.excluded.golden;
        excluded.fixture += pr.excluded.fixture;
    }
    Ok(SurvivalReport {
        r#ref: git_ref.to_owned(),
        tip,
        as_of,
        shallow_clone,
        commits: CommitCounts {
            first_parent,
            pull_requests: prs,
            direct: first_parent - prs,
        },
        flow_coverage: FlowCoverage {
            prs,
            with_task: pull_requests.iter().filter(|pr| pr.task.is_some()).count(),
            with_flow: pull_requests.iter().filter(|pr| pr.flow.is_some()).count(),
            runs_since: attribution.runs_since,
        },
        excluded,
        by_flow: summaries(&pull_requests),
        pull_requests,
    })
}

fn summaries(rows: &[PrSurvival]) -> Vec<FlowSurvivalSummary> {
    let mut groups = BTreeMap::new();
    for pr in rows {
        groups
            .entry((pr.flow.as_deref(), pr.task.is_some()))
            .or_insert_with(Vec::new)
            .push(pr);
    }
    groups
        .into_iter()
        .map(|((flow, has_task), rows)| {
            let horizon = |share: fn(&PrSurvival) -> Option<f64>| {
                let mut values: Vec<_> = rows.iter().filter_map(|pr| share(pr)).collect();
                values.sort_unstable_by(f64::total_cmp);
                let prs = values.len();
                let median = (prs > 0).then(|| (values[(prs - 1) / 2] + values[prs / 2]) / 2.);
                HorizonMedian { median, prs }
            };
            FlowSurvivalSummary {
                flow: flow.map(str::to_owned),
                has_task,
                prs: rows.len(),
                days_7: horizon(|pr| pr.days_7),
                days_30: horizon(|pr| pr.days_30),
                days_90: horizon(|pr| pr.days_90),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
