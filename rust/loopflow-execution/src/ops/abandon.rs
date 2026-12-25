use std::path::Path;
use std::process::Command;

use loopflow_storage::work::task::TaskPr;

use crate::ops::error::{OpsError, OpsResult};

pub(crate) fn close_prs(repo: &Path, branch: &str, recorded: Option<&TaskPr>) -> OpsResult<()> {
    let output = Command::new("gh")
        .args([
            "pr",
            "list",
            "--head",
            branch,
            "--state",
            "all",
            "--json",
            "number,state,headRepository",
            "--limit",
            "1000",
        ])
        .current_dir(repo)
        .output()?;
    if !output.status.success() {
        return Err(OpsError::Message(format!(
            "cannot read PRs for {branch}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    #[derive(serde::Deserialize)]
    struct PullRequest {
        number: u64,
        state: String,
        #[serde(rename = "headRepository")]
        head_repository: Option<Repository>,
    }
    #[derive(serde::Deserialize)]
    struct Repository {
        #[serde(rename = "nameWithOwner")]
        name_with_owner: String,
    }
    let owner = crate::repository::RepoId::discover(repo)
        .map_err(|error| OpsError::Message(error.to_string()))?;
    let mut prs: Vec<PullRequest> = serde_json::from_slice(&output.stdout)
        .map_err(|error| OpsError::Message(format!("invalid GitHub PR response: {error}")))?;
    if prs.len() == 1000 {
        return Err(OpsError::Message(
            "PR history is incomplete; deletion was not attempted".into(),
        ));
    }
    if prs
        .iter()
        .any(|pr| pr.state == "OPEN" && pr.head_repository.is_none())
    {
        return Err(OpsError::Message(
            "open PR has unavailable head repository; deletion was not attempted".into(),
        ));
    }
    prs.retain(|pr| {
        pr.head_repository
            .as_ref()
            .is_some_and(|head| head.name_with_owner.eq_ignore_ascii_case(owner.as_str()))
    });
    if prs.iter().any(|pr| pr.state == "MERGED") {
        if recorded.is_none_or(TaskPr::is_active) {
            return Err(OpsError::Message(format!(
                "{branch} merged outside Loopflow; reconcile its Task before abandoning"
            )));
        }
        if !prs.iter().any(|pr| pr.state == "OPEN") {
            return Err(OpsError::Message(format!(
                "{branch} has a merged PR; use wt delete to remove its checkout while preserving the merge outcome"
            )));
        }
    }
    for PullRequest { number, state, .. } in prs {
        match state.as_str() {
            "OPEN" => {
                let output = Command::new("gh")
                    .args(["pr", "close", &number.to_string()])
                    .current_dir(repo)
                    .output()?;
                if !output.status.success() {
                    return Err(OpsError::Message(format!(
                        "failed to close PR #{number}: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    )));
                }
            }
            "CLOSED" | "MERGED" => {}
            _ => {
                return Err(OpsError::Message(format!(
                    "unknown PR #{number} state {state:?}"
                )))
            }
        }
    }
    Ok(())
}
