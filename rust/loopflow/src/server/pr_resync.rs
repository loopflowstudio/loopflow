//! Schedule idle Task PR upkeep. Only the child command decides whether a
//! checkout can be changed, including reconciling a stack parent with GitHub.
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime};

use anyhow::{ensure, Context, Result};
use loopflow_execution::ops::pr_resync::{unarmed, Outcome, ResyncReport};
use loopflow_execution::{git, journal, os_process, store};
use loopflow_model::durable::TaskId;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::TaskPrId;

const RESYNC_EVERY: Duration = Duration::from_secs(5 * 60);
const RETRY_AFTER: Duration = Duration::from_secs(60);

pub(super) fn start() {
    let spawned = std::thread::Builder::new()
        .name("pr-resync".into())
        .spawn(|| journal::request::isolate(schedule));
    if let Err(error) = spawned {
        tracing::warn!(%error, "PR re-sync scheduler did not start");
    }
}

fn schedule() {
    let mut settled = HashMap::new();
    loop {
        let start = SystemTime::now();
        let next = match tick(&mut settled) {
            Ok(()) => start + RESYNC_EVERY,
            Err(error) => {
                tracing::warn!(%error, "could not schedule PR re-sync");
                SystemTime::now() + RETRY_AFTER
            }
        };
        while let Ok(wait) = next.duration_since(SystemTime::now()) {
            std::thread::sleep(wait.min(RETRY_AFTER));
        }
    }
}

#[derive(Debug, PartialEq)]
struct Revision {
    number: u32,
    head: String,
    target: String,
    tip: String,
}

impl Revision {
    fn read(
        repo: &Path,
        number: u32,
        parent: Option<String>,
        heads: &HashMap<String, String>,
    ) -> Result<Self> {
        // A deleted parent branch can mean it landed. Watch main until the
        // child reconciles the parent and determines the actual sync base.
        let target = match parent {
            Some(branch) if heads.contains_key(&branch) => branch,
            _ => git::get_default_branch(repo)?,
        };
        Ok(Self {
            number,
            head: git::rev_parse(repo, "HEAD")?,
            tip: heads
                .get(&target)
                .context("missing remote re-sync target")?
                .clone(),
            target,
        })
    }

    fn check(
        mut self,
        previous: Option<&Self>,
        run: impl FnOnce() -> Result<Outcome>,
    ) -> Result<Option<Self>> {
        if previous != Some(&self) {
            match run()? {
                Outcome::Synced { head } => self.head = head,
                Outcome::Clean | Outcome::NeedsJudgment { .. } => {}
                Outcome::Failed { error } => anyhow::bail!("{error}"),
                _ => return Ok(None),
            }
        }
        Ok(Some(self))
    }
}

fn tick(settled: &mut HashMap<TaskPrId, Revision>) -> Result<()> {
    let path = store::default_db_path();
    if !path.exists() {
        return Ok(());
    }
    let db = store::opening::open_read_only_validated(&path)?;
    let mut candidates = Vec::new();
    let rows = db.live_workspace_facts()?;
    for row in &rows {
        let Some(pr) = &row.pr else { continue };
        let Some(number) = pr.github().map(|github| github.number) else {
            continue;
        };
        let Some(work) = &pr.task_id else { continue };
        let ws = &row.workspace;
        if !unarmed(row, pr) || !ws.path.is_dir() || !db.task_claimed_here(work)? {
            continue;
        }
        let parent = recorded_parent(
            &db,
            pr.parent_pr_id.as_ref(),
            ws.stack_parent_branch.as_deref(),
        );
        candidates.push((ws, &pr.id, work, number, parent));
    }
    drop(db);

    let previous = std::mem::take(settled);
    let mut origins = HashMap::new();
    for (ws, id, work, number, parent) in candidates {
        // One bounded ls-remote for all target branches in this repository,
        // including when the remote is down.
        let heads = origins.entry(ws.repo_id.clone()).or_insert_with(|| {
            match git::worktrees::remote_heads(&ws.path) {
                Ok(heads) => Some(heads),
                Err(error) => {
                    tracing::warn!(repo = %ws.repo_id, %error, "cannot read PR re-sync targets");
                    None
                }
            }
        });
        let Some(heads) = heads else { continue };
        let check = || -> Result<Option<Revision>> {
            let revision = Revision::read(&ws.path, number, parent?, heads)?;
            revision.check(previous.get(id), || {
                let command = Command::new(os_process::resolve_lf_binary()?);
                run_command(command, &ws.path, work, number)
            })
        };
        match check() {
            Ok(Some(revision)) => {
                settled.insert(id.clone(), revision);
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(work = %work, %error, "PR re-sync failed"),
        }
    }
    Ok(())
}

fn recorded_parent(
    db: &SqliteStore,
    parent: Option<&TaskPrId>,
    branch: Option<&str>,
) -> Result<Option<String>> {
    let Some(id) = parent else {
        return Ok(branch.map(str::to_owned));
    };
    let parent = db.current_parent_pr(id)?.context("missing stack parent")?;
    Ok(parent.merge_commit.is_none().then_some(parent.branch))
}

fn run_command(mut command: Command, repo: &Path, work: &TaskId, number: u32) -> Result<Outcome> {
    let output = command
        .current_dir(repo)
        .args(["machine", "resync", work.as_str(), "--json"])
        .env_remove("LF_SERVER_STATUS")
        .env_remove(loopflow_execution::transport::STREAM_ENV)
        .output()?;
    ensure!(
        output.status.success(),
        "lf machine resync exited with {}",
        output.status
    );
    let reports: Vec<ResyncReport> = serde_json::from_slice(&output.stdout)?;
    reports
        .into_iter()
        .find(|report| &report.work == work && report.number == number)
        .map(|report| report.outcome)
        .context("missing PR re-sync report")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn revision(head: &str, tip: &str) -> Revision {
        Revision {
            number: 42,
            head: head.into(),
            target: "parent".into(),
            tip: tip.into(),
        }
    }

    #[test]
    fn busy_unknown_and_failed_passes_do_not_settle_the_pair() {
        for reason in ["ineligible", "not_actionable"] {
            let first = revision("a", "b")
                .check(None, || {
                    Ok(Outcome::Skipped {
                        reason: reason.into(),
                    })
                })
                .unwrap();
            assert!(first.is_none());
            let next = revision("a", "b")
                .check(first.as_ref(), || Ok(Outcome::Synced { head: "c".into() }))
                .unwrap();
            assert_eq!(next, Some(revision("c", "b")));
            revision("c", "b")
                .check(next.as_ref(), || panic!("already pushed"))
                .unwrap();
        }
        assert!(revision("a", "b")
            .check(None, || Ok(Outcome::Failed {
                error: "gh unavailable".into()
            }))
            .is_err());
    }

    #[test]
    fn unchanged_stack_skips_until_its_own_target_moves() {
        let repo = loopflow_test_support::TestRepo::new();
        let mut heads = HashMap::from([("main".into(), "a".into()), ("parent".into(), "b".into())]);
        let read = |heads: &HashMap<String, String>| {
            Revision::read(repo.path(), 42, Some("parent".into()), heads).unwrap()
        };
        let settled = read(&heads).check(None, || Ok(Outcome::Clean)).unwrap();
        heads.insert("main".into(), "c".into());
        read(&heads)
            .check(settled.as_ref(), || panic!("unchanged parent"))
            .unwrap();
        heads.insert("parent".into(), "d".into());
        let handed = read(&heads)
            .check(settled.as_ref(), || {
                Ok(Outcome::NeedsJudgment {
                    summary: "choose policy".into(),
                })
            })
            .unwrap();
        assert_eq!(handed.as_ref().unwrap().tip, "d");
        read(&heads)
            .check(handed.as_ref(), || panic!("already handed back"))
            .unwrap();
        heads.remove("parent");
        assert_eq!(read(&heads).target, "main");
        let previous = read(&heads);
        repo.create_file("new", "new head");
        repo.stage_all();
        repo.commit("move checkout");
        assert!(read(&heads)
            .check(Some(&previous), || Ok(Outcome::Skipped {
                reason: "ineligible".into()
            }))
            .unwrap()
            .is_none());
    }

    #[test]
    fn child_runs_in_checkout_and_returns_its_own_report() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("checkout"), "").unwrap();
        let work = TaskId::new();
        let mut command = Command::new("sh");
        command
            .args([
                "-c",
                r#"
            test -f checkout && test "$*" = "machine resync $WORK --json" || exit 1
            printf '[{"work":"%s","number":42,"status":"synced","head":"new"}]' "$WORK"
        "#,
                "lf",
            ])
            .env("WORK", work.as_str());
        assert!(
            matches!(run_command(command, dir.path(), &work, 42).unwrap(), Outcome::Synced {head} if head == "new")
        );
    }
}
