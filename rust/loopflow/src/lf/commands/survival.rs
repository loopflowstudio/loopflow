use std::io::{self, Write};
use std::path::Path;

use anyhow::Result;
use loopflow_execution::ops::survival::{self, HorizonMedian, PrSurvival, SurvivalReport};
use time::OffsetDateTime;

pub fn run(directory: &Path, git_ref: &str, since: Option<&str>, json: bool) -> Result<()> {
    let report = survival::report(directory, git_ref, since)?;
    if report.shallow_clone {
        eprintln!("warning: shallow clone, line survival reflects only available history");
    }
    let mut out = io::stdout().lock();
    if json {
        serde_json::to_writer(&mut out, &report)?;
        writeln!(out)?;
    } else {
        render(&mut out, &report)?;
    }
    Ok(())
}

fn share(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |v| format!("{:.0}%", 100. * v))
}

fn median(h: &HorizonMedian) -> String {
    format!("{} ({})", share(h.median), h.prs)
}

fn fate(pr: &PrSurvival) -> String {
    let Some(fate) = pr.fate else {
        return "—".into();
    };
    let horizon = pr
        .fate_horizon_days
        .map_or_else(|| "tip".into(), |d| format!("{d}d"));
    let by = match (pr.reverted_by_pr, &pr.reverted_by_commit) {
        (Some(n), _) => format!(", #{n}"),
        (_, Some(sha)) => format!(", {:.7}", sha),
        _ => String::new(),
    };
    format!("{fate} ({horizon}{by})")
}

fn render(out: &mut impl Write, report: &SurvivalReport) -> Result<()> {
    let date = |t| OffsetDateTime::from_unix_timestamp(t).map(|dt| dt.date());
    writeln!(
        out,
        "as of {} ({} @ {:.7})",
        date(report.as_of)?,
        report.r#ref,
        report.tip
    )?;
    let counts = &report.commits;
    writeln!(
        out,
        "{} PRs of {} first-parent commits; {} direct or not recorded as PRs on this Machine",
        counts.pull_requests, counts.first_parent, counts.direct
    )?;
    if report.pull_requests.is_empty() {
        writeln!(out, "No merged PRs found.")?;
        return Ok(());
    }
    let coverage = &report.flow_coverage;
    write!(
        out,
        "Flow known for {} of {} PRs",
        coverage.with_flow, counts.pull_requests
    )?;
    if let Some(t) = coverage.runs_since {
        write!(out, " (Runs recorded here since {})", date(t)?)?;
    }
    let mut task_width = 4;
    let mut flow_width = 4;
    for pr in &report.pull_requests {
        if let Some(task) = &pr.task {
            task_width = task_width.max(task.chars().count());
        }
        if let Some(flow) = &pr.flow {
            flow_width = flow_width.max(flow.chars().count());
        }
    }
    let label_width = flow_width.max("(no Run on this Machine)".len());
    writeln!(out, "\n\nMEDIAN BY FLOW")?;
    writeln!(
        out,
        "{:<label_width$} {:>6} {:>12} {:>12} {:>12}",
        "FLOW", "PRS", "7D", "30D", "90D"
    )?;
    for row in &report.by_flow {
        let label = row.flow.as_deref().unwrap_or(if row.has_task {
            "(no Run on this Machine)"
        } else {
            "(no Task)"
        });
        writeln!(
            out,
            "{label:<label_width$} {:>6} {:>12} {:>12} {:>12}",
            row.prs,
            median(&row.days_7),
            median(&row.days_30),
            median(&row.days_90)
        )?;
    }
    writeln!(
        out,
        "\n{:<7} {:<10}  {:<task_width$} {:<flow_width$} {:>7} {:>7} {:>5} {:>5} {:>5}  FATE",
        "PR", "MERGED", "TASK", "FLOW", "ADDED", "EXCL", "7D", "30D", "90D"
    )?;
    for pr in &report.pull_requests {
        writeln!(
            out,
            "#{:<6} {}  {:<task_width$} {:<flow_width$} {:>7} {:>7} {:>5} {:>5} {:>5}  {}",
            pr.number,
            date(pr.merged_at)?,
            pr.task.as_deref().unwrap_or("—"),
            pr.flow.as_deref().unwrap_or("—"),
            pr.added_lines,
            pr.excluded.total(),
            share(pr.days_7),
            share(pr.days_30),
            share(pr.days_90),
            fate(pr)
        )?;
    }
    let x = report.excluded;
    writeln!(out, "\nExcluded non-source added lines: {} total ({} lockfile · {} generated · {} golden · {} fixture)", x.total(), x.lockfile, x.generated, x.golden, x.fixture)?;
    Ok(())
}
