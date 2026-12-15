use std::path::{Path, PathBuf};

use loopflow_execution::store::default_db_path;
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::WorkId;
use loopflow_storage::reconcile_repository::{
    reconcile_repository, reoffer_spoke_fields, ReconcileOptions,
};

#[derive(Debug, clap::Args)]
pub struct Reconcile {
    /// Offline copy to repair. The current Machine's store is refused
    #[arg(long, value_name = "PATH")]
    db: PathBuf,
    /// Repository ID whose Work will move
    #[arg(long, value_name = "ID")]
    from: RepositoryId,
    /// Canonical repository ID to select
    #[arg(long, value_name = "ID")]
    to: RepositoryId,
    /// Read-only peer copy proving shared Work under --to. Required for a move
    #[arg(long, value_name = "PATH")]
    peer_db: Option<PathBuf>,
    /// Queue corroborated parents, missing ends and link URLs on the spoke. Supply the
    /// hub's pre-repair backup here and the repaired hub as --peer-db
    #[arg(long, value_name = "HUB_BACKUP", requires = "peer_db")]
    reoffer_spoke_fields: Option<PathBuf>,
    /// On the hub, keep this spoke abandonment and reason alongside the
    /// same completion time on both copies. Repeat for each reviewed Work
    #[arg(long, value_name = "WORK_ID", conflicts_with = "reoffer_spoke_fields")]
    preserve_spoke_abandonment: Vec<WorkId>,
    /// Reoffer this Work's recorded cancellation over a planned hub
    /// row with no end. Repeat for each confirmed Work before first sync
    #[arg(long, value_name = "WORK_ID", requires = "reoffer_spoke_fields")]
    confirm_spoke_cancellation: Vec<WorkId>,
    /// Unused rollback path. Defaults to the database filename plus .pre-reconcile
    #[arg(long, value_name = "PATH")]
    backup: Option<PathBuf>,
    /// Check proof and preview counts without writing or backing up
    #[arg(long)]
    dry_run: bool,
}

impl Reconcile {
    pub fn run(&self, cwd: Option<&Path>) -> anyhow::Result<()> {
        let dir = cwd.unwrap_or(Path::new(""));
        let peer = self.peer_db.as_ref().map(|p| dir.join(p));
        let backup = self.backup.as_ref().map(|p| dir.join(p));
        let options = ReconcileOptions {
            db: &dir.join(&self.db),
            from: &self.from,
            to: &self.to,
            peer_db: peer.as_deref(),
            backup: backup.as_deref(),
            dry_run: self.dry_run,
            preserve_spoke_abandonment: &self.preserve_spoke_abandonment,
        };
        if let Some(original) = &self.reoffer_spoke_fields {
            let report = reoffer_spoke_fields(
                &options,
                &dir.join(original),
                &self.confirm_spoke_cancellation,
                &default_db_path(),
            )?;
            let action = if self.dry_run {
                "would queue"
            } else {
                "queued"
            };
            println!(
                "{action}: {} parent_id, {} ended_at, {} end_reason, {} status, {} external_url",
                report.parents, report.ends, report.reasons, report.cancellations, report.link_urls
            );
            return Ok(());
        }
        let report = reconcile_repository(&options, &default_db_path())?;
        let role = if report.spoke { "spoke" } else { "hub" };
        let Some(movement) = report.movement else {
            println!("already reconciled: {} -> {} ({role})", self.from, self.to);
            return Ok(());
        };
        let (status, action, publication) = if self.dry_run {
            ("dry-run", "would move", "would publish")
        } else {
            ("reconciled", "moved", "published")
        };
        let proof = movement.proof;
        println!("{status}: {} -> {} ({role})", self.from, self.to);
        println!(
            "  proof: peer_shared_work ({} shared, {} local-only)",
            proof.shared, proof.local_only
        );
        println!(
            "  {action}: {} tasks, {} work_links, {} workspaces, {} task_creation_intents",
            proof.shared + proof.local_only,
            movement.work_links,
            movement.workspaces,
            movement.task_creation_intents
        );
        println!(
            "  abandonments alongside completion: {}",
            movement.abandonments
        );
        println!("  {publication}: {} plan_changes", movement.published);
        if !self.dry_run {
            println!("  verified: 0 remaining under source, foreign keys ok, triggers restored");
        }
        Ok(())
    }
}
