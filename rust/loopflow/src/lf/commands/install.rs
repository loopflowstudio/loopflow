//! `lf install` places private CLIs and authorizes main-Machine promotions.
//!
//! A branch-local build must never silently become the installed command:
//! on 2026-07-17 a `--use` promotion repointed `~/.local/bin/lf` at a binary
//! whose migration registry ended at `0.11.026` while the shared store was at
//! `0.11.027`, and subsequent invocations hit a store their binary could not
//! read.
//!
//! The candidate binary (the one running this command) reads the shared store's
//! applied frontier and its own migration registry, applies its migrations to
//! an isolated snapshot, resolves every placed open Work's
//! executable lifecycle, and renders a verdict. `promote` consumes that verdict
//! under the installation promotion lock, retains the prior build for recovery,
//! and fences the prior server before a planning epoch or reader floor change.
//!
//! Promotion uses the runtime's migration catalogue and also refuses a store
//! with migrations the candidate has yet to learn.

use std::fs;
use std::os::unix::fs::PermissionsExt;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use rusqlite::OpenFlags;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::build_info;
use crate::lf::InstallCommand;
use loopflow_execution::installation::{
    active_install_from_switch, file_sha256, server::EpochFence, tree_sha256, ArtifactRole,
    ServerFence, SwitchReceipt,
};
use loopflow_execution::store::migrations;
use loopflow_execution::{installation, store};

#[cfg(test)]
#[path = "install/epoch_fence_tests.rs"]
mod epoch_fence_tests;
mod published;
mod remote;
pub use published::{parse_release_pin, parse_revision_pin, Selection, Stream};
pub(super) use remote::{bootstrap_rental, install_bare, run_remote, RemoteTarget};

pub fn run(
    selection: Option<Selection<'_>>,
    command: Option<&InstallCommand>,
    hold: bool,
    json: bool,
) -> Result<()> {
    let private_bin = select_private_bin()?;
    if hold && private_bin.is_some() {
        anyhow::bail!(
            "private installs only copy the CLI. Use `lf server hold` in the selected Home"
        );
    }
    let Some(command) = command else {
        return published::install(selection, private_bin.as_deref(), hold);
    };
    let private = private_bin.is_some();
    match command {
        // Server bootstrap supports private Homes. Preflight observes the main store.
        InstallCommand::Server { profile_stdin } => ensure_server(*profile_stdin),
        InstallCommand::Preflight {} => preflight(json),
        InstallCommand::Promote {
            cli_target,
            app_source,
            preview,
            ..
        } if private => {
            // A standalone CLI copy can be used with another Home. An
            // addressed update replaces the CLI for this specific Machine.
            if std::env::var_os(loopflow_execution::machine::ssh::EXPECTED_MACHINE_ID_ENV).is_some()
            {
                crate::lf::commands::machine::validate_expected_machine_process()?;
                anyhow::ensure!(
                    app_source.is_none(),
                    "a private Home can only promote a standalone CLI; update Loopflow.app from its Machine's main Home"
                );
                match read_store_evidence(&store::default_db_path()) {
                    Compatibility::Incompatible { reason }
                    | Compatibility::Unreadable { reason } => {
                        anyhow::bail!("promotion refused; every target is unchanged: {reason}");
                    }
                    Compatibility::Current { .. } | Compatibility::AheadPending { .. } => {}
                }
            }
            if *preview {
                println!("Would install a standalone CLI at {}", cli_target.display());
            } else {
                install_private_cli(&std::env::current_exe()?, cli_target)?;
                println!("Run it with LF_HOME={}", store::lf_home_dir().display());
            }
            Ok(())
        }
        InstallCommand::Schedule { .. } if private => {
            println!(
                "Not scheduling installation or cleanup for private Home {}",
                store::lf_home_dir().display()
            );
            Ok(())
        }
        _ if private => Ok(()),
        InstallCommand::Schedule { frequency } => published::schedule(*frequency),
        InstallCommand::Adopt => published::adopt(),
        InstallCommand::RecoverSwitch { switch } => recover_switch(switch.as_deref()),
        InstallCommand::AdvanceSwitch { switch } => advance_switch(switch),
        InstallCommand::Promote {
            cli_target,
            app_source,
            app_target,
            legacy_app_target,
            sync_skills,
            preview,
        } => promote(
            PromotionArtifacts {
                cli_target,
                app_source: app_source.as_deref(),
                app_target: app_target.as_deref(),
                legacy_app_target: legacy_app_target.as_deref(),
            },
            *sync_skills,
            *preview,
            hold,
        ),
    }
}

/// An alternate HOME selects a private install even with an inherited main LF_HOME.
fn select_private_bin() -> Result<Option<PathBuf>> {
    let account_home = installation::account_home()?;
    let canonical_home = account_home
        .canonicalize()
        .unwrap_or_else(|_| account_home.clone());
    let alternate_home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .filter(|home| {
            *home != account_home && !home.canonicalize().is_ok_and(|path| path == canonical_home)
        });
    let custom_home = store::custom_home_selected();
    if let Some(home) = alternate_home {
        if !custom_home {
            std::env::set_var("LF_HOME", home.join(".lf"));
        }
        return Ok(Some(home.join(".local/bin")));
    }
    Ok(custom_home.then(|| store::lf_home_dir().join("bin")))
}

fn ensure_server(profile_stdin: bool) -> Result<()> {
    installation::server::delegate_selected()?;
    if profile_stdin {
        let profile = std::io::read_to_string(std::io::stdin().lock())?;
        loopflow_execution::config::remote::provision(&profile)?;
    }
    println!(
        "{}",
        serde_json::to_string(&installation::server::ensure()?)?
    );
    Ok(())
}

fn install_private_cli(source: &Path, target: &Path) -> Result<()> {
    let target = std::env::current_dir()?.join(target);
    let directory = target.parent().context("CLI target must name a file")?;
    fs::create_dir_all(directory)?;
    let temporary = tempfile::tempdir_in(directory)?;
    let staged = temporary.path().join("lf");
    fs::copy(source, &staged)?;
    fs::rename(&staged, &target).with_context(|| format!("install CLI at {}", target.display()))?;
    println!("Installed to {}", target.display());
    Ok(())
}

/// The candidate binary's identity. The process running `lf install` *is* the
/// candidate, so every field comes from its own compiled-in build metadata.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct CandidateIdentity {
    pub source_revision: String,
    pub source_identity: String,
    pub package_version: String,
    pub build_version: Option<String>,
    /// An unreleased build's provenance, e.g. `build e9b2c2eac on v0.14.16`.
    pub build_label: Option<String>,
    pub latest_known_migration: String,
}

impl CandidateIdentity {
    pub fn current() -> Self {
        Self {
            source_revision: build_info::source_revision().to_string(),
            source_identity: build_info::source_identity(),
            package_version: build_info::BUILD_VERSION
                .split_once('+')
                .map_or(build_info::BUILD_VERSION, |(base, _)| base)
                .to_string(),
            build_version: Some(build_info::BUILD_VERSION.to_string()),
            build_label: build_info::label().map(str::to_string),
            latest_known_migration: migrations::latest_known_version(),
        }
    }

    fn display_version(&self) -> &str {
        self.build_label
            .as_deref()
            .or(self.build_version.as_deref())
            .unwrap_or(&self.package_version)
    }
}

/// How the candidate's migration registry relates to the shared store's applied
/// frontier. Refusals name the schema or history that prevented promotion.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Compatibility {
    /// The store has applied exactly the migrations the candidate knows.
    Current { frontier: String },
    /// The candidate knows migrations the store has not applied. Safe to
    /// advance when origin/main carries every one of them.
    AheadPending {
        applied_frontier: String,
        latest_known: String,
        /// Pending migrations origin/main has not added.
        unmerged: Vec<String>,
    },
    /// The store carries a migration, checksum, or schema the candidate does not
    /// recognize.
    Incompatible { reason: String },
    /// Evidence could not be read at all; promotion fails closed.
    Unreadable { reason: String },
}

/// One persisted executable reference the candidate cannot resolve through the
/// effective builtin and repository-local catalog.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ExecutableFailure {
    pub work_kind: String,
    pub work_id: String,
    pub graph: String,
    pub catalog_root: String,
    pub reason: String,
}

/// Whether the candidate can execute every phase still reachable by placed,
/// nonterminal Work after applying its migrations to an isolated store copy.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExecutableCompatibility {
    Compatible { references: usize },
    Incompatible { failures: Vec<ExecutableFailure> },
    Unreadable { reason: String },
}

/// The promotion decision. `Reject` carries every failing reason at once so one
/// preflight names all blockers, not just the first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Verdict {
    Promote,
    PromoteAndMigrate,
    Reject { reasons: Vec<String> },
}

/// The structured, read-only promotion preview the installer renders.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PromotionPreview {
    pub candidate: CandidateIdentity,
    pub database_path: String,
    pub compatibility: Compatibility,
    pub executable_compatibility: ExecutableCompatibility,
    pub verdict: Verdict,
}

#[derive(Serialize)]
struct PromotionPreviewWire<'a> {
    #[serde(flatten)]
    preview: &'a PromotionPreview,
    // 0.12.13 must parse a candidate before it can replace itself. Keep its
    // retired field empty at that upgrade boundary; promotion no longer reads
    // or decides from live Run state.
    active_runs: [String; 0],
}

#[derive(Debug)]
struct PreparedArtifacts {
    cli_binary: PathBuf,
    staged_app: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy)]
struct PromotionArtifacts<'a> {
    cli_target: &'a Path,
    app_source: Option<&'a Path>,
    app_target: Option<&'a Path>,
    legacy_app_target: Option<&'a Path>,
}

impl PromotionArtifacts<'_> {
    fn activation(&self) -> installation::ActivationTargets {
        installation::ActivationTargets {
            cli: self.cli_target.to_path_buf(),
            daemon: None,
            app: self.app_target.map(Path::to_path_buf),
            legacy_app: self.legacy_app_target.map(Path::to_path_buf),
        }
    }
}

/// The pure promotion decision. Given the candidate's compatibility with the
/// store, decide whether the global command may be replaced. Pure over its
/// inputs — no I/O — so every branch is unit-tested below.
///
/// A candidate must know the applied frontier. It advances the store only
/// with migrations origin/main carries.
pub fn decide(
    compatibility: &Compatibility,
    executable_compatibility: &ExecutableCompatibility,
) -> Verdict {
    let mut reasons = Vec::new();
    let mut migrate = false;

    match compatibility {
        Compatibility::Unreadable { reason } => reasons.push(format!(
            "shared store evidence is unreadable, so promotion fails closed: {reason}"
        )),
        Compatibility::Incompatible { reason } => reasons.push(format!(
            "candidate cannot operate the shared store: {reason}"
        )),
        Compatibility::Current { .. } => {}
        Compatibility::AheadPending { unmerged, .. } if !unmerged.is_empty() => {
            reasons.push(format!(
                "candidate carries migrations origin/main has not added ({}); the shared store applies only merged migrations — install a main build with `lf install --dev`",
                unmerged.join(", ")
            ))
        }
        Compatibility::AheadPending { .. } => migrate = true,
    }

    match executable_compatibility {
        ExecutableCompatibility::Compatible { .. } => {}
        ExecutableCompatibility::Incompatible { failures } => {
            let first = failures
                .first()
                .map(|failure| {
                    format!(
                        "{} {} graph {:?} in {}: {}",
                        failure.work_kind,
                        failure.work_id,
                        failure.graph,
                        failure.catalog_root,
                        failure.reason
                    )
                })
                .unwrap_or_else(|| "no failure detail was recorded".to_string());
            reasons.push(format!(
                "candidate cannot execute {} persisted lifecycle reference(s) after migration; first failure: {first}",
                failures.len()
            ));
        }
        ExecutableCompatibility::Unreadable { reason } => reasons.push(reason.clone()),
    }

    if !reasons.is_empty() {
        Verdict::Reject { reasons }
    } else if migrate {
        Verdict::PromoteAndMigrate
    } else {
        Verdict::Promote
    }
}

fn store_is_exact(verdict: &Verdict) -> bool {
    matches!(verdict, Verdict::Promote)
}

/// Classify the candidate against the store's applied history, reusing the
/// store's own migration functions. `validate_sqlite` is read-only: it validates
/// the applied prefix, checksums, and schema without advancing anything, so its
/// error *is* the incompatibility. A recognized-but-shorter frontier is
/// `AheadPending`; an exact match is `Current`.
fn classify_compatibility(conn: &rusqlite::Connection) -> Compatibility {
    let frontier = match migrations::latest_applied_version_sqlite(conn) {
        Ok(frontier) => frontier,
        Err(error) => {
            return Compatibility::Unreadable {
                reason: error.to_string(),
            }
        }
    };
    // Refuse a newer ledger before scanning the store's schema and foreign keys.
    match migrations::pending_install_migrations(conn).and_then(|pending| {
        migrations::validate_sqlite(conn)?;
        Ok(pending)
    }) {
        Ok([]) => Compatibility::Current {
            frontier: frontier.unwrap_or_default(),
        },
        Ok(pending) => Compatibility::AheadPending {
            applied_frontier: frontier.unwrap_or_else(|| "(uninitialized)".to_string()),
            latest_known: migrations::latest_known_version(),
            unmerged: pending
                .iter()
                .filter(|migration| !migration.merged)
                .map(|migration| migration.version())
                .collect(),
        },
        Err(error) => Compatibility::Incompatible {
            reason: error.to_string(),
        },
    }
}

/// Read only the schema evidence promotion consumes. An absent store is an
/// uninitialized frontier; an existing unreadable store still fails closed.
fn read_store_evidence(store_path: &Path) -> Compatibility {
    if !store_path.exists() {
        return Compatibility::AheadPending {
            applied_frontier: "(uninitialized)".to_string(),
            latest_known: migrations::latest_known_version(),
            unmerged: migrations::unmerged_migrations()
                .into_iter()
                .map(str::to_string)
                .collect(),
        };
    }
    let connection = rusqlite::Connection::open_with_flags(
        store_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    );
    // Keep the frontier and schema validation on the same ledger revision.
    connection
        .and_then(|conn| {
            let snapshot = conn.unchecked_transaction()?;
            Ok(classify_compatibility(&snapshot))
        })
        .unwrap_or_else(|error| Compatibility::Unreadable {
            reason: error.to_string(),
        })
}

fn _read_executable_references(
    conn: &rusqlite::Connection,
) -> rusqlite::Result<Vec<(String, String, String, String)>> {
    let mut statement = conn.prepare(
        "SELECT 'wave', w.id, 'wave/operate', w.repo
         FROM waves w
         WHERE w.work_state='ready'
           AND w.retired_at IS NULL
         ORDER BY 1, 2, 3, 4",
    )?;
    let references = statement
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect();
    references
}

fn _validate_executable_skill(skill: &loopflow_execution::graph::Skill) -> Result<()> {
    if skill.content.is_none() {
        return Err(anyhow!("skill not found: {}", skill.name));
    }
    Ok(())
}

fn _validate_executable_steps(steps: &[loopflow_execution::graph::ConcreteStep]) -> Result<()> {
    for step in steps {
        match step {
            loopflow_execution::graph::ConcreteStep::Skill(skill) => {
                _validate_executable_skill(&skill.skill)?;
            }
            loopflow_execution::graph::ConcreteStep::Breakpoint(_)
            | loopflow_execution::graph::ConcreteStep::Command(_) => {}
            loopflow_execution::graph::ConcreteStep::Xor(branch) => {
                _validate_executable_skill(&branch.router)?;
                for path in branch.paths.values() {
                    _validate_executable_steps(&path.steps)?;
                }
            }
        }
    }
    Ok(())
}

/// Validate installed-state semantics against the schema this candidate will
/// run on. A migration may repair a persisted graph name, so checking the
/// pre-migration rows would reject the candidate the migration makes valid:
/// a pending frontier is migrated in a private snapshot, never the live
/// database. Preference-file cutovers wait for real promotion; copied rows can
/// still refer to live checkout paths. Only an ahead candidate needs a copy.
/// Reading the rest in place avoids a multi-gigabyte copy for every preflight.
fn _read_executable_compatibility(
    store_path: &Path,
    compatibility: &Compatibility,
) -> ExecutableCompatibility {
    if !matches!(compatibility, Compatibility::AheadPending { .. }) {
        return match rusqlite::Connection::open_with_flags(
            store_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            Ok(connection) => _executable_compatibility(&connection),
            Err(error) => ExecutableCompatibility::Unreadable {
                reason: format!("open shared store for candidate validation: {error}"),
            },
        };
    }
    let directory = match tempfile::tempdir() {
        Ok(directory) => directory,
        Err(error) => {
            return ExecutableCompatibility::Unreadable {
                reason: format!("create candidate validation directory: {error}"),
            }
        }
    };
    let candidate_path = directory.path().join("candidate.db");
    let copied = match store_path.exists() {
        true => loopflow_storage::copy::snapshot(store_path, &candidate_path),
        false => Ok(()),
    };
    if let Err(error) = copied {
        return ExecutableCompatibility::Unreadable {
            reason: format!("copy shared store for candidate validation: {error}"),
        };
    }
    let connection = match rusqlite::Connection::open(&candidate_path) {
        Ok(connection) => connection,
        Err(error) => {
            return ExecutableCompatibility::Unreadable {
                reason: format!("open candidate validation store: {error}"),
            }
        }
    };
    if let Err(error) = migrations::apply_sqlite_preview(&connection) {
        return ExecutableCompatibility::Unreadable {
            reason: format!("Migration preview failed: {error}"),
        };
    }
    _executable_compatibility(&connection)
}

fn _executable_compatibility(connection: &rusqlite::Connection) -> ExecutableCompatibility {
    let references = match _read_executable_references(connection) {
        Ok(references) => references,
        Err(error) => {
            return ExecutableCompatibility::Unreadable {
                reason: format!("read placed Work lifecycle references: {error}"),
            }
        }
    };
    let mut failures = Vec::new();
    let mut validated = 0usize;
    let mut absent = 0usize;
    for (work_kind, work_id, graph, catalog_root) in &references {
        let catalog_path = Path::new(catalog_root);
        // A placed ref whose catalog root is gone — the worktree or checkout was
        // cleaned up, but the durable Work row was never retired — can never run
        // its graph again under *any* binary. It therefore says nothing about
        // whether this candidate is safe, so it is out of scope for candidate
        // compatibility. Excluding it (rather than failing the whole promotion)
        // is not a loosening of the safety intent: every ref whose catalog root
        // still exists is validated exactly as before, so a build that dropped or
        // renamed a graph is still caught by every live worktree. We only stop
        // treating "the world moved on" as "the candidate is broken."
        if !catalog_path.is_dir() {
            absent += 1;
            continue;
        }
        let result = loopflow_execution::graph::load_graph(graph, catalog_path)
            .map_err(anyhow::Error::from)
            .and_then(|loaded| {
                loopflow_execution::graph::compile_graph(&loaded, catalog_path)
                    .map_err(anyhow::Error::from)
                    .and_then(|steps| _validate_executable_steps(&steps))
            });
        match result {
            Ok(()) => validated += 1,
            Err(error) => failures.push(ExecutableFailure {
                work_kind: work_kind.clone(),
                work_id: work_id.clone(),
                graph: graph.clone(),
                catalog_root: catalog_root.clone(),
                reason: error.to_string(),
            }),
        }
    }
    if absent > 0 {
        // Never silent: a large count is a signal the registry has drifted from
        // the filesystem.
        eprintln!(
            "note: skipped {absent} placed Work reference(s) whose catalog root is gone \
             (dead worktrees); they cannot run and do not gate promotion"
        );
    }
    if failures.is_empty() {
        ExecutableCompatibility::Compatible {
            references: validated,
        }
    } else {
        ExecutableCompatibility::Incompatible { failures }
    }
}

/// Assemble the read-only promotion preview for `store_path`, pairing the store
/// evidence with this candidate's identity and the resulting verdict.
pub fn build_preview(store_path: &Path) -> PromotionPreview {
    let candidate = CandidateIdentity::current();
    let database_path = store_path.display().to_string();
    let compatibility = read_store_evidence(store_path);
    let executable_compatibility = _read_executable_compatibility(store_path, &compatibility);
    let verdict = decide(&compatibility, &executable_compatibility);
    PromotionPreview {
        candidate,
        database_path,
        compatibility,
        executable_compatibility,
        verdict,
    }
}

fn render_human(preview: &PromotionPreview) {
    let candidate = &preview.candidate;
    println!(
        "Promotion preflight (candidate {})",
        candidate.display_version()
    );
    println!("  shared store   {}", preview.database_path);
    println!(
        "  candidate      knows through {}",
        candidate.latest_known_migration
    );
    match &preview.compatibility {
        Compatibility::Current { frontier } => {
            println!("  store frontier {frontier} (nothing to apply)")
        }
        Compatibility::AheadPending {
            applied_frontier,
            latest_known,
            unmerged,
        } => {
            println!(
                "  store frontier {applied_frontier}; candidate is ahead through {latest_known}"
            );
            if !unmerged.is_empty() {
                println!("  unmerged       {}", unmerged.join(", "));
            }
        }
        Compatibility::Incompatible { reason } => println!("  INCOMPATIBLE: {reason}"),
        Compatibility::Unreadable { reason } => println!("  UNREADABLE: {reason}"),
    }
    match &preview.executable_compatibility {
        ExecutableCompatibility::Compatible { references } => {
            println!("  lifecycles     {references} executable reference(s) resolve")
        }
        ExecutableCompatibility::Incompatible { failures } => {
            println!(
                "  lifecycles     {} executable reference(s) do not resolve",
                failures.len()
            );
            for failure in failures.iter().take(10) {
                println!(
                    "    - {} {} graph {:?} in {}: {}",
                    failure.work_kind,
                    failure.work_id,
                    failure.graph,
                    failure.catalog_root,
                    failure.reason
                );
            }
            if failures.len() > 10 {
                println!("    - ... and {} more", failures.len() - 10);
            }
        }
        // Migration refusals can stop validation before we read any lifecycles.
        // The verdict below already includes the full recovery instructions.
        ExecutableCompatibility::Unreadable { .. } => {}
    }
    match &preview.verdict {
        Verdict::Promote => println!("  VERDICT: promote (no migration to apply)"),
        Verdict::PromoteAndMigrate => println!("  VERDICT: promote and apply pending migration"),
        Verdict::Reject { reasons } => {
            println!("  VERDICT: REFUSED");
            for reason in reasons {
                println!("    - {reason}");
            }
        }
    }
}

/// Validate through a read-only preview. The CLI may append its Process to an
/// existing compatible process ledger, but observation never initializes or
/// migrates it. A frontier-incompatible candidate still reaches this refusal.
/// Exits non-zero on refusal so a caller can gate on it.
fn preflight(json: bool) -> Result<()> {
    let preview = build_preview(&loopflow_execution::store::production_database_path());
    if json {
        println!("{}", promotion_preview_json(&preview)?);
    } else {
        render_human(&preview);
    }
    match preview.verdict {
        Verdict::Reject { .. } => Err(anyhow!("promotion preflight refused")),
        Verdict::Promote | Verdict::PromoteAndMigrate => Ok(()),
    }
}

fn promotion_preview_json(preview: &PromotionPreview) -> Result<String> {
    Ok(serde_json::to_string(&PromotionPreviewWire {
        preview,
        active_runs: [],
    })?)
}

#[cfg(test)]
mod compatibility_tests {
    use super::{
        build_preview, decide, promotion_preview_json, read_store_evidence, store_is_exact,
        Compatibility, ExecutableCompatibility, Verdict,
    };

    fn executable() -> ExecutableCompatibility {
        ExecutableCompatibility::Compatible { references: 0 }
    }

    #[test]
    fn preview_reports_the_outstanding_upload_as_a_migration_refusal() {
        use crate::work_shadow::{seed, ROOT};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let conn = seed(&path, false);
        conn.execute(
            "INSERT INTO plan_outgoing(repository_id,hub_id,seq,page) VALUES(?1,'original',2,'{}')",
            [ROOT],
        )
        .unwrap();
        drop(conn);

        let preview = build_preview(&path);
        super::render_human(&preview);
        let Verdict::Reject { reasons } = preview.verdict else {
            panic!("preview accepted an outstanding upload");
        };
        assert!(
            reasons.iter().any(|reason| {
                reason.starts_with("Migration preview failed")
                    && reason.contains(&format!("repository {ROOT}, hub original, sequence 2"))
                    && reason.contains("lf task sync")
            }),
            "{reasons:?}"
        );
    }

    #[test]
    fn work_shadow_preview_refuses_a_collision_with_task_owned_data() {
        use crate::work_shadow::{seed, WAVE};
        use loopflow_execution::store::opening::open_for_promotion;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let conn = seed(&path, true);
        conn.execute("UPDATE tasks SET branch='local-branch' WHERE id=?1", [WAVE])
            .unwrap();
        drop(conn);
        let before = std::fs::read(&path).unwrap();

        let preview = build_preview(&path);
        let Verdict::Reject { reasons } = preview.verdict else {
            panic!("preview should refuse the collision: {preview:?}");
        };
        let explains_collision = |reason: &str| {
            reason.contains(WAVE)
                && reason.contains("Task-owned")
                && reason.contains("The store is unchanged")
                && reason.contains("The installed lf can still open the store")
        };
        assert!(
            reasons.iter().any(|reason| explains_collision(reason)),
            "{reasons:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let Err(error) = open_for_promotion(&path) else {
            panic!("promotion opened a store with an ambiguous Work shadow");
        };
        let error = error.to_string();
        assert!(explains_collision(&error), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn work_shadow_preview_and_promotion_keep_an_unaffected_hub_at_its_translated_cursor() {
        use crate::work_shadow::{seed, REPO};
        use loopflow_execution::store::opening::open_for_promotion;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loopflow.db");
        let conn = seed(&path, false);
        conn.execute(
            "INSERT INTO plan_carriers(repo,carrier,peer,seen_seq,bootstrapped)
             VALUES(?1,'hub','hub',31,1)",
            [REPO],
        )
        .unwrap();
        drop(conn);
        let before = std::fs::read(&path).unwrap();
        let preview = build_preview(&path);
        assert_eq!(
            preview.executable_compatibility,
            executable(),
            "{preview:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let store = open_for_promotion(&path).unwrap();
        let carrier = store.plan_carrier(REPO).unwrap().unwrap();
        assert_eq!(carrier.seen_seq, Some(63));
        assert!(carrier.may_upload());
    }

    #[test]
    fn promotion_wire_keeps_the_retired_active_run_field_empty() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("loopflow.db");
        let connection = rusqlite::Connection::open(&store).unwrap();
        loopflow_execution::store::migrations::apply_sqlite(&connection).unwrap();

        let json: serde_json::Value =
            serde_json::from_str(&promotion_preview_json(&build_preview(&store)).unwrap()).unwrap();

        assert_eq!(json["active_runs"], serde_json::json!([]));
    }

    #[test]
    fn a_candidate_advances_the_store_only_with_merged_migrations() {
        let pending = |unmerged: &[&str]| Compatibility::AheadPending {
            applied_frontier: "older".to_string(),
            latest_known: "current".to_string(),
            unmerged: unmerged.iter().map(|name| name.to_string()).collect(),
        };
        assert_eq!(
            decide(&pending(&[]), &executable()),
            Verdict::PromoteAndMigrate
        );
        assert!(matches!(
            decide(&pending(&["wave_colour"]), &executable()),
            Verdict::Reject { reasons } if reasons.len() == 1 && reasons[0].contains("wave_colour")
        ));
    }

    #[test]
    fn a_build_promotes_onto_its_exact_frontier() {
        let current = Compatibility::Current {
            frontier: "current".to_string(),
        };
        assert_eq!(decide(&current, &executable()), Verdict::Promote);
    }

    #[test]
    fn exact_store_needs_no_candidate_protocol() {
        assert!(store_is_exact(&Verdict::Promote));
        assert!(!store_is_exact(&Verdict::PromoteAndMigrate));
    }

    #[test]
    fn absent_store_is_an_uninitialized_frontier() {
        let directory = tempfile::tempdir().unwrap();
        let preview = build_preview(&directory.path().join("missing.db"));
        assert!(matches!(
            &preview.compatibility,
            Compatibility::AheadPending { applied_frontier, .. }
                if applied_frontier == "(uninitialized)"
        ));
        let preflight: super::BinaryPreflight =
            serde_json::from_str(&promotion_preview_json(&preview).unwrap()).unwrap();
        assert!(matches!(
            preflight.compatibility,
            super::BinaryCompatibility::AheadPending
        ));
    }

    #[test]
    fn repeated_previews_leave_settings_for_the_real_promotion() {
        let home = tempfile::tempdir().unwrap();
        let repo = loopflow_test_support::TestRepo::new();
        let store = home.path().join("loopflow.db");
        let conn = rusqlite::Connection::open(&store).unwrap();
        loopflow_execution::store::migrations::apply_before_migration(&conn, "settings_authority");
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../loopflow-storage/tests/fixtures/migrations/settings_authority_released.sql"
        )))
        .unwrap();
        conn.execute(
            "UPDATE repository_plans SET repo=?1",
            [repo.path().to_str().unwrap()],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO scope_settings(scope_kind,scope_id,key,value,set_at) VALUES
             ('global','','agent','codex',3),
             ('repository','repo_00000000000040008000000000000001','agent','claude',4);",
        )
        .unwrap();
        let frontier =
            loopflow_execution::store::migrations::latest_applied_version_sqlite(&conn).unwrap();
        let global = home.path().join("config.yaml");
        let private = loopflow_execution::config::files::private_file(repo.path())
            .unwrap()
            .path;
        std::fs::create_dir_all(private.parent().unwrap()).unwrap();
        let original = "# personal\nchrome: false\n";
        std::fs::write(&global, original).unwrap();

        // The installer previews both the CLI and its bundled app helper.
        for _ in 0..2 {
            let preview = build_preview(&store);
            // Promotion eligibility depends on the build's Git history; preview
            // validation must preserve preferences even for unmerged migrations.
            assert!(
                matches!(preview.compatibility, Compatibility::AheadPending { .. }),
                "{preview:?}"
            );
            assert_eq!(
                preview.executable_compatibility,
                executable(),
                "{preview:?}"
            );
            assert_eq!(std::fs::read_to_string(&global).unwrap(), original);
            assert!(!private.exists());
            assert!(!private.with_extension("yaml.lock").exists());
            assert!(!home.path().join("settings-cutover.json").exists());
            assert_eq!(
                loopflow_execution::store::migrations::latest_applied_version_sqlite(&conn)
                    .unwrap(),
                frontier
            );
        }

        loopflow_execution::store::migrations::apply_sqlite(&conn).unwrap();
        let personal = loopflow_execution::config::files::read(&global).unwrap();
        assert_eq!(personal["agent"], "codex");
        assert_eq!(personal["chrome"], false);
        assert!(std::fs::read_to_string(&global)
            .unwrap()
            .contains("# personal"));
        assert_eq!(
            loopflow_execution::config::files::read(&private).unwrap()["agent"],
            "claude"
        );
        assert!(home.path().join("settings-cutover.json").exists());
    }

    #[test]
    fn existing_empty_store_fails_closed() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("empty.db");
        rusqlite::Connection::open(&store).unwrap();
        assert!(matches!(
            read_store_evidence(&store),
            Compatibility::Incompatible { .. } | Compatibility::Unreadable { .. }
        ));
    }

    #[test]
    fn executable_references_include_ready_unretired_waves() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE waves(id TEXT,name TEXT,repo TEXT,work_state TEXT,retired_at INTEGER);
            INSERT INTO waves VALUES('ready','ready','/repo','ready',NULL),
                ('retired','retired','/repo','ready',1);",
        )
        .unwrap();
        assert_eq!(
            super::_read_executable_references(&conn).unwrap(),
            vec![(
                "wave".into(),
                "ready".into(),
                "wave/operate".into(),
                "/repo".into()
            )]
        );
    }

    #[test]
    fn a_ref_whose_catalog_root_is_gone_does_not_block_promotion() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("loopflow.db");
        loopflow_execution::store::opening::open_for_promotion(&store).unwrap();

        // A ready wave whose repo (its catalog root) was deleted: the
        // durable row outlived the checkout. Before the fix this failed the whole
        // promotion with "catalog root does not exist"; it must not, because the
        // ref can never execute again regardless of which binary is installed.
        let conn = rusqlite::Connection::open(&store).unwrap();
        let gone = directory.path().join("deleted-worktree");
        conn.execute(
            "INSERT INTO waves (id, name, repo, created_at, work_state)
             VALUES ('w-gone', 'gone', ?1, 0, 'ready')",
            [gone.to_str().unwrap()],
        )
        .unwrap();
        // Fold the write into the main db file so the backup-API copy sees it.
        conn.pragma_update(None, "wal_checkpoint", "TRUNCATE")
            .unwrap();
        drop(conn);

        let connection = rusqlite::Connection::open(&store).unwrap();
        let compatibility = super::_executable_compatibility(&connection);
        assert!(
            matches!(compatibility, ExecutableCompatibility::Compatible { .. }),
            "a dead-worktree ref must be skipped, not fail promotion: {compatibility:?}"
        );
    }

    #[test]
    fn promotion_refuses_a_store_a_newer_build_migrated() {
        let directory = tempfile::tempdir().unwrap();
        for (index, sql) in [
            "ALTER TABLE waves ADD COLUMN colour TEXT;",
            "ALTER TABLE waves DROP COLUMN promoted_at;",
        ]
        .into_iter()
        .enumerate()
        {
            // A fresh path per case: Linux reuses a deleted file's inode, and two
            // stores at one path, inode and schema cookie share a cached schema.
            let store = directory.path().join(format!("loopflow-{index}.db"));
            let connection = rusqlite::Connection::open(&store).unwrap();
            loopflow_execution::store::migrations::apply_sqlite(&connection).unwrap();
            let newer =
                loopflow_execution::store::migrations::apply_newer_migration(&connection, sql)
                    .unwrap();
            let preview = build_preview(&store);
            assert!(
                matches!(
                    preview.compatibility,
                    Compatibility::Incompatible { reason } if reason.contains(&newer)
                ),
                "{sql}"
            );
            assert!(matches!(preview.verdict, Verdict::Reject { .. }), "{sql}");
        }
    }

    #[test]
    fn an_exact_store_is_validated_in_place() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("loopflow.db");
        // An exact installation has the canonical frontier, without local drafts.
        let connection = rusqlite::Connection::open(&store).unwrap();
        loopflow_execution::store::migrations::apply_sqlite(&connection).unwrap();
        let compatibility = super::read_store_evidence(&store);
        assert!(
            matches!(compatibility, Compatibility::Current { .. }),
            "{compatibility:?}"
        );

        let executable = super::_read_executable_compatibility(&store, &compatibility);

        assert_eq!(
            executable,
            ExecutableCompatibility::Compatible { references: 0 }
        );
    }
}

// -- Promotion publication ----------------------------------------------------

/// The installation’s content-addressed binary store.
fn lf_bin_dir() -> PathBuf {
    loopflow_execution::installation::account_home()
        .expect("resolve OS account home directory for immutable install artifacts")
        .join(".lf/bin")
}

/// Copy `source` into `bin_dir` under its byte digest and return the path.
/// An existing digest path is reused after a byte-for-byte check; a mismatch is
/// refused rather than overwrite a retained artifact. The
/// staged file is read-only (`0o555`), fsynced, digested from the copied bytes,
/// and published by atomic rename.
fn stage_binary(source: &Path, bin_dir: &Path) -> Result<PathBuf> {
    if !fs::metadata(source)
        .with_context(|| format!("inspect {}", source.display()))?
        .is_file()
    {
        return Err(anyhow!(
            "{} does not point to a regular file",
            source.display()
        ));
    }
    fs::create_dir_all(bin_dir).with_context(|| format!("create {}", bin_dir.display()))?;
    let temporary = tempfile::tempdir_in(bin_dir)?;
    let staged = temporary.path().join("lf");
    fs::copy(source, &staged).with_context(|| format!("stage {}", source.display()))?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o555))?;
    let digest = file_sha256(&staged)?;
    let dest = bin_dir.join(format!("lf-{digest}"));
    if dest.exists() {
        if file_sha256(&dest)? != digest {
            return Err(anyhow!(
                "content-addressed binary {} exists with different bytes; refusing to overwrite a retained artifact",
                dest.display()
            ));
        }
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o555))?;
        fs::File::open(&dest)?.sync_all()?;
        return Ok(dest);
    }

    fs::File::open(&staged)?.sync_all()?;
    fs::rename(&staged, &dest)
        .with_context(|| format!("publish staged binary {}", dest.display()))?;
    fs::File::open(bin_dir)?.sync_all()?;
    Ok(dest)
}

fn prepare_artifacts(
    artifacts: &PromotionArtifacts<'_>,
    candidate_binary: &Path,
    preview: &PromotionPreview,
) -> Result<PreparedArtifacts> {
    let bin_dir = lf_bin_dir();
    let cli_binary = stage_binary(candidate_binary, &bin_dir)?;
    let staged_cli = read_binary_preflight(&cli_binary)?;
    if staged_cli.candidate != preview.candidate {
        return Err(anyhow!(
            "staged CLI {} does not match the preflighted candidate revision {}",
            cli_binary.display(),
            preview.candidate.source_revision
        ));
    }
    let staged_app = match (artifacts.app_source, artifacts.app_target) {
        // A bundle already at its target (Sparkle updated it in place) is the candidate.
        (Some(source), Some(target)) if source == target => {
            validate_staged_app_helper(target, &preview.candidate, &preview.verdict)?;
            None
        }
        (Some(source), Some(target)) => Some(stage_app_bundle(
            source,
            target,
            &preview.candidate,
            &preview.verdict,
        )?),
        (None, None) if artifacts.legacy_app_target.is_none() => None,
        _ => {
            return Err(anyhow!(
                "--app-source and --app-target must be supplied together; --legacy-app-target requires both"
            ));
        }
    };
    Ok(PreparedArtifacts {
        cli_binary,
        staged_app,
    })
}

/// Point `cli_target` at `dest_binary` by an atomic temp-symlink + rename, so the
/// target is never absent (unlike an unlink-then-symlink).
fn commit_cli_symlink(cli_target: &Path, dest_binary: &Path) -> Result<()> {
    let parent = cli_target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    let name = cli_target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("lf");
    let tmp = cli_target.with_file_name(format!(".{name}.promote.{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    std::os::unix::fs::symlink(dest_binary, &tmp)
        .with_context(|| format!("stage symlink {}", tmp.display()))?;
    if let Err(error) = fs::rename(&tmp, cli_target) {
        let _ = fs::remove_file(&tmp);
        return Err(error).with_context(|| {
            format!(
                "commit {} -> {}",
                cli_target.display(),
                dest_binary.display()
            )
        });
    }
    fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .with_context(|| format!("persist CLI commit in {}", parent.display()))?;
    Ok(())
}

/// Where the public `lf` links: the app's bundled `lf` when the install includes
/// Loopflow.app, so Desktop and the terminal run one build, else the selected CLI.
fn public_cli_target(
    cli_source: &Path,
    activation: &loopflow_execution::installation::ActivationTargets,
) -> PathBuf {
    activation
        .app
        .as_deref()
        .map(|app| app.join("Contents/MacOS/lf"))
        .unwrap_or_else(|| cli_source.to_path_buf())
}

/// Link the public `lf` to the selected build. The entry gate is refreshed too:
/// scheduled jobs pin it and Graph steps resolve through it.
fn activate_cli_targets(
    root: &Path,
    cli_source: &Path,
    activation: &loopflow_execution::installation::ActivationTargets,
) -> Result<()> {
    loopflow_execution::installation::install_entry_gate(
        root,
        &loopflow_execution::installation::ArtifactRole::Cli,
        cli_source,
    )?;
    commit_cli_symlink(&activation.cli, &public_cli_target(cli_source, activation))?;
    verify_cli_target(cli_source, activation)
}

fn verify_cli_target(
    cli_source: &Path,
    activation: &loopflow_execution::installation::ActivationTargets,
) -> Result<()> {
    let target = &activation.cli;
    let expected = public_cli_target(cli_source, activation);
    let linked = fs::read_link(target)
        .with_context(|| format!("public CLI target {} is not a link", target.display()))?;
    if linked != expected || !expected.is_file() {
        return Err(anyhow!(
            "public CLI target {} links to {}, not the selected {}",
            target.display(),
            linked.display(),
            expected.display()
        ));
    }
    Ok(())
}

fn verify_selected_app_bundle(
    app: &Path,
    artifact_set: &loopflow_execution::installation::ArtifactSet,
) -> Result<()> {
    let expected = artifact_set
        .artifact(&loopflow_execution::installation::ArtifactRole::App)
        .ok_or_else(|| anyhow!("artifact set {} has no app executable", artifact_set.id))?;
    expected.verify()?;
    let active = loopflow_execution::installation::ArtifactIdentity::capture(
        loopflow_execution::installation::ArtifactRole::App,
        &app.join("Contents/MacOS/Loopflow"),
    )?;
    if active.sha256 != expected.sha256 {
        return Err(anyhow!(
            "installed app {} does not match artifact set {}",
            app.display(),
            artifact_set.id
        ));
    }
    let retained = bundle_for_app_artifact(&expected.path)?;
    let retained_digest = loopflow_execution::installation::tree_sha256(retained)?;
    let active_digest = loopflow_execution::installation::tree_sha256(app)?;
    if active_digest != retained_digest {
        return Err(anyhow!(
            "installed app {} resources do not match artifact set {}",
            app.display(),
            artifact_set.id
        ));
    }
    Ok(())
}

fn activate_switch_targets(
    root: &Path,
    receipt: &mut SwitchReceipt,
    staged_app: Option<&Path>,
) -> Result<()> {
    if let (Some(staged), Some(target)) = (staged_app, receipt.activation.app.as_deref()) {
        commit_app_bundle(staged, target)?;
    }
    activate_cli_targets(root, &receipt.candidate.path, &receipt.activation)?;
    if let Some(app) = receipt.activation.app.as_deref() {
        verify_selected_app_bundle(app, &receipt.target.artifact_set)?;
    }
    receipt.phase = installation::SwitchPhase::Activated;
    installation::write_switch(root, receipt)
}

fn remove_path(path: &Path) -> Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("inspect {}", path.display())),
    };
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        fs::remove_dir_all(path).with_context(|| format!("remove directory {}", path.display()))
    } else {
        fs::remove_file(path).with_context(|| format!("remove file {}", path.display()))
    }
}

/// Copy one directory tree without following symlinks. Every copied file and
/// directory is fsynced before the staged bundle may become global.
fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(source)
        .with_context(|| format!("inspect app source {}", source.display()))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(anyhow!(
            "app source {} is not a directory",
            source.display()
        ));
    }
    fs::create_dir(destination)
        .with_context(|| format!("create staged app directory {}", destination.display()))?;
    fs::set_permissions(destination, metadata.permissions())?;

    for entry in fs::read_dir(source).with_context(|| format!("read {}", source.display()))? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let metadata = fs::symlink_metadata(&from)?;
        if metadata.file_type().is_symlink() {
            let target = fs::read_link(&from)?;
            std::os::unix::fs::symlink(target, &to)?;
        } else if metadata.is_dir() {
            copy_tree(&from, &to)?;
        } else if metadata.is_file() {
            fs::copy(&from, &to)
                .with_context(|| format!("copy app file {} -> {}", from.display(), to.display()))?;
            fs::set_permissions(&to, metadata.permissions())?;
            fs::File::open(&to).and_then(|file| file.sync_all())?;
        } else {
            return Err(anyhow!("unsupported app entry {}", from.display()));
        }
    }
    fs::File::open(destination).and_then(|directory| directory.sync_all())?;
    Ok(())
}

fn app_bundle_name(target: &Path) -> &str {
    target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Loopflow.app")
}

/// Where promotion stages and retires bundles for `target`: one hidden
/// `.noindex` directory beside it, so a commit stays a same-volume rename while
/// Spotlight never indexes the copies. Retired bundles keep their `.app` name
/// inside a unique subdirectory (`<uuid>/Loopflow.app`) so macOS can display
/// "Loopflow" in permission prompts while older processes finish.
fn install_scratch(target: &Path) -> PathBuf {
    target.with_file_name(format!(".{}.noindex", app_bundle_name(target)))
}

fn retire_app_bundle(app: &Path, target: &Path) -> Result<PathBuf> {
    let slot = install_scratch(target).join(Uuid::new_v4().to_string());
    fs::create_dir(&slot).with_context(|| format!("create {}", slot.display()))?;
    let retired = slot.join(app_bundle_name(target));
    if let Err(error) = fs::rename(app, &retired) {
        let _ = fs::remove_dir(&slot);
        return Err(error)
            .with_context(|| format!("move {} to {}", app.display(), retired.display()));
    }
    Ok(retired)
}

fn stage_app_copy(source: &Path, target: &Path) -> Result<PathBuf> {
    let scratch = install_scratch(target);
    fs::create_dir_all(&scratch).with_context(|| format!("create {}", scratch.display()))?;
    let staged = scratch.join(format!("promote.{}-{}", std::process::id(), Uuid::new_v4()));
    let result = copy_tree(source, &staged).and_then(|()| verify_matching_bundles(source, &staged));
    if result.is_err() {
        let _ = remove_path(&staged);
    }
    result.map(|()| staged)
}

fn stage_app_bundle(
    source: &Path,
    target: &Path,
    candidate: &CandidateIdentity,
    verdict: &Verdict,
) -> Result<PathBuf> {
    let staged = stage_app_copy(source, target)?;
    let result = validate_staged_app_helper(&staged, candidate, verdict);
    if result.is_err() {
        let _ = remove_path(&staged);
    }
    result.map(|()| staged)
}

/// Commit a fully staged app by rename. The old app first moves to a unique
/// sidecar; a failed staged rename restores it, while a crash leaves either the
/// old target or the sidecar recoverable and never a partially copied bundle.
fn commit_app_bundle(staged: &Path, target: &Path) -> Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let retired = if fs::symlink_metadata(target).is_ok() {
        Some(retire_app_bundle(target, target)?)
    } else {
        None
    };

    if let Err(error) = fs::rename(staged, target) {
        if let Some(retired) = retired {
            let _ = fs::rename(&retired, target);
            if let Some(slot) = retired.parent() {
                let _ = fs::remove_dir(slot);
            }
        }
        return Err(error).with_context(|| {
            format!(
                "commit staged app {} -> {}",
                staged.display(),
                target.display()
            )
        });
    }
    fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .with_context(|| format!("persist app commit in {}", parent.display()))?;

    Ok(())
}

fn remove_retired_app(path: &Path, registered: bool) -> Result<()> {
    if registered {
        lsregister("-u", path);
    }
    let paths = ["Loopflow", "lf"].map(|name| path.join("Contents/MacOS").join(name));
    match running_app_processes(&paths) {
        Ok(processes) if processes.is_empty() => remove_path(path),
        Ok(processes) => {
            tracing::info!(path = %path.display(), count = processes.len(), "retaining bundle used by running processes");
            Ok(())
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "retaining bundle with unknown process ownership");
            Ok(())
        }
    }
}

// architecture-shim: retired-app-replacement
fn settle_legacy_app(
    activation: &loopflow_execution::installation::ActivationTargets,
) -> Result<()> {
    let Some(path) = activation.legacy_app.as_deref() else {
        return Ok(());
    };
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("inspect legacy app {}", path.display()))
        }
    }
    remove_retired_app(
        path,
        activation
            .app
            .as_deref()
            .is_some_and(in_applications_folder),
    )?;
    if let Some(parent) = path.parent() {
        fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .with_context(|| format!("persist app settlement in {}", parent.display()))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// One release app for Launch Services
// ---------------------------------------------------------------------------

fn clean_scratch_entry(target: &Path, entry: &fs::DirEntry, registered: bool) -> Result<()> {
    let path = entry.path();
    if !entry.file_type()?.is_dir() {
        return remove_retired_app(&path, registered);
    }
    let nested = path.join(app_bundle_name(target));
    let app = if fs::symlink_metadata(&nested).is_ok() {
        nested
    } else if fs::symlink_metadata(path.join("Contents")).is_err() {
        // A crash before retirement can leave an empty slot.
        let _ = fs::remove_dir(&path);
        return Ok(());
    } else if entry.file_name().to_string_lossy().starts_with("promote.")
        || !path.join("Contents").is_dir()
    {
        return remove_retired_app(&path, registered);
    } else {
        if registered {
            lsregister("-u", &path);
        }
        // A live helper follows the old flat bundle into its named slot in one rename.
        retire_app_bundle(&path, target)?
    };
    remove_retired_app(&app, registered)?;
    if let Some(slot) = app.parent() {
        let _ = fs::remove_dir(slot);
    }
    Ok(())
}

/// Leave `target` the only release app Spotlight, Finder and `open -b` reach:
/// unregister old copies, remove those no process uses, then register `target`
/// afresh. Callers settle the legacy target. Runs under the promotion lock with
/// no switch in flight; the install is already committed, so failures are logged.
fn converge_release_app(target: &Path) {
    let registered = in_applications_folder(target);
    let mut stale = sibling_promotion_copies(target);
    if registered {
        stale.extend(earlier_release_installs(target));
    }
    for app in stale {
        if let Err(error) = remove_retired_app(&app, registered) {
            tracing::warn!(%error, "superseded app was not removed");
        }
    }
    let scratch = install_scratch(target);
    match fs::read_dir(&scratch) {
        Ok(entries) => {
            // Snapshot the entries before moving any flat bundle into a new slot.
            let entries: Vec<_> = entries.filter_map(Result::ok).collect();
            for entry in entries {
                if let Err(error) = clean_scratch_entry(target, &entry, registered) {
                    tracing::warn!(path = %entry.path().display(), %error, "retired app cleanup failed");
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(%error, "superseded app copies could not be read"),
    }
    // Remove the container only once every retained image has exited.
    let _ = fs::remove_dir(&scratch);
    if registered && target.exists() {
        lsregister("-f", target);
    }
}

/// Copies earlier lf staged beside the target (`.Loopflow.app.promote.*`,
/// `.Loopflow.app.superseded.*`), which Spotlight indexed and Launch Services
/// registered under the release bundle id.
fn sibling_promotion_copies(target: &Path) -> Vec<PathBuf> {
    let (Some(parent), Some(name)) = (target.parent(), target.file_name().and_then(|n| n.to_str()))
    else {
        return Vec::new();
    };
    let prefixes = [format!(".{name}.promote."), format!(".{name}.superseded.")];
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|entry| prefixes.iter().any(|prefix| entry.starts_with(prefix)))
        })
        .map(|entry| entry.path())
        .collect()
}

/// Launch Services registration belongs to real application folders; staging
/// and test targets elsewhere stay out of the account's database.
fn in_applications_folder(target: &Path) -> bool {
    let Some(parent) = target.parent() else {
        return false;
    };
    cfg!(target_os = "macos")
        && (parent == Path::new("/Applications")
            || loopflow_execution::installation::account_home()
                .is_ok_and(|home| parent == home.join("Applications")))
}

/// Release installs from earlier installer locations (0.10 used `~/Applications`;
/// Concerto was the app's earlier name), told apart from dev builds by bundle id.
fn earlier_release_installs(target: &Path) -> Vec<PathBuf> {
    let Ok(home) = loopflow_execution::installation::account_home() else {
        return Vec::new();
    };
    let release_ids = [super::open::DESKTOP_BUNDLE, "com.loopflow.concerto"];
    ["Loopflow.app", "Concerto.app"]
        .into_iter()
        .map(|name| home.join("Applications").join(name))
        .filter(|app| app != target)
        .filter(|app| {
            published::app_info(app).is_some_and(|info| {
                release_ids
                    .iter()
                    .any(|id| info["CFBundleIdentifier"] == *id)
            })
        })
        .collect()
}

fn lsregister(flag: &str, app: &Path) {
    let output = Command::new(loopflow_execution::work::link_receiver::LSREGISTER)
        .arg(flag)
        .arg(app)
        .output();
    match output {
        Ok(output) if output.status.success() => {}
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            tracing::warn!(app = %app.display(), flag, status = %output.status, stdout = stdout.trim(), stderr = stderr.trim(), "Launch Services registration failed");
        }
        Err(error) => {
            tracing::warn!(app = %app.display(), flag, %error, "Launch Services registration failed");
        }
    }
}

#[derive(Debug, Deserialize)]
struct BinaryPreflight {
    candidate: CandidateIdentity,
    compatibility: BinaryCompatibility,
    verdict: Verdict,
}

/// The compatibility field emitted by both current and older released candidates.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum BinaryCompatibility {
    #[serde(alias = "exact")]
    Current {
        frontier: String,
    },
    Behind {
        applied_frontier: String,
    },
    AheadPending,
    Incompatible,
    Unreadable,
}

impl BinaryPreflight {
    fn require_promotable(&self) -> Result<()> {
        if let Verdict::Reject { reasons } = &self.verdict {
            anyhow::bail!(
                "promotion preflight refused:\n  - {}",
                reasons.join("\n  - ")
            );
        }
        let known = &self.candidate.latest_known_migration;
        // v0.16.0 can report the same unknown tail older releases called behind as current.
        let frontier = match &self.compatibility {
            BinaryCompatibility::Behind { applied_frontier } => applied_frontier,
            BinaryCompatibility::Current { frontier } if frontier != known => frontier,
            _ => return Ok(()),
        };
        anyhow::bail!("store is at {frontier}, candidate knows through {known}");
    }

    fn is_exact(&self) -> bool {
        matches!(&self.compatibility, BinaryCompatibility::Current { frontier }
            if frontier == &self.candidate.latest_known_migration)
            && store_is_exact(&self.verdict)
    }
}

fn read_binary_preflight(binary: &Path) -> Result<BinaryPreflight> {
    let mut command = Command::new(binary);
    isolate_candidate_command(&mut command);
    let output = command
        .args(["install", "preflight", "--json"])
        .output()
        .with_context(|| format!("run binary {} preflight", binary.display()))?;
    serde_json::from_slice(&output.stdout).with_context(|| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        format!(
            "binary {} did not return a promotion preflight ({}): {}",
            binary.display(),
            output.status,
            stderr.trim()
        )
    })
}

fn isolate_candidate_command(command: &mut Command) {
    for name in [
        loopflow_execution::installation::INSTALL_SWITCH_ENV,
        loopflow_execution::session_record::CAPTURE_KEY_ENV,
        "LF_BIN",
        "LF_HOME",
    ] {
        command.env_remove(name);
    }
}

fn read_binary_preview(binary: &Path) -> Result<PromotionPreview> {
    let mut command = Command::new(binary);
    isolate_candidate_command(&mut command);
    let output = command
        .args(["install", "preflight", "--json"])
        .output()
        .with_context(|| format!("run binary {} preflight", binary.display()))?;
    serde_json::from_slice(&output.stdout).with_context(|| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        format!(
            "binary {} did not return a promotion preview: {}",
            binary.display(),
            stderr.trim()
        )
    })
}

fn validate_staged_app_helper(
    staged_app: &Path,
    expected_candidate: &CandidateIdentity,
    expected_verdict: &Verdict,
) -> Result<()> {
    let helper = staged_app.join("Contents/MacOS/lf");
    let preflight = read_binary_preflight(&helper)
        .with_context(|| format!("validate bundled helper {}", helper.display()))?;
    if preflight.candidate != *expected_candidate || preflight.verdict != *expected_verdict {
        return Err(anyhow!(
            "bundled helper {} is not the promoted candidate: expected revision {} with {:?}, got revision {} with {:?}",
            helper.display(),
            expected_candidate.source_revision,
            expected_verdict,
            preflight.candidate.source_revision,
            preflight.verdict
        ));
    }
    Ok(())
}

fn validate_fallback_verdict(verdict: &Verdict) -> Result<()> {
    match verdict {
        Verdict::Promote => Ok(()),
        Verdict::PromoteAndMigrate => Err(anyhow!(
            "published fallback requires pending store migrations"
        )),
        Verdict::Reject { reasons } => Err(anyhow!(
            "published fallback cannot serve the current store:\n  - {}",
            reasons.join("\n  - ")
        )),
    }
}

fn desktop_executable_paths(
    selection: &loopflow_execution::installation::InstallSelection,
    app_target: Option<&Path>,
) -> Vec<PathBuf> {
    let Some(bundle) = app_target else {
        return Vec::new();
    };
    let mut paths = selection
        .artifact_set
        .artifacts
        .iter()
        .filter(|artifact| artifact.role == loopflow_execution::installation::ArtifactRole::App)
        .map(|artifact| artifact.path.clone())
        .collect::<Vec<_>>();
    paths.push(bundle.join("Contents/MacOS/Loopflow"));
    paths.sort();
    paths.dedup();
    paths
}

/// Every process as `(pid, launched name, executable path)`. The path is absent
/// when the kernel refuses it.
#[cfg(target_os = "macos")]
fn process_executables() -> Result<Vec<(libc::pid_t, String, Option<PathBuf>)>> {
    let output = Command::new("/bin/ps")
        .args(["-wwaxo", "pid=,comm="])
        .output()
        .context("enumerate macOS processes")?;
    if !output.status.success() {
        return Err(anyhow!(
            "enumerate macOS processes: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let mut processes = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.trim().splitn(2, char::is_whitespace);
        let Some(pid) = fields
            .next()
            .and_then(|value| value.parse::<libc::pid_t>().ok())
        else {
            continue;
        };
        let Some(command) = fields
            .next()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let executable = loopflow_execution::process::OsProcess::executable(pid as u32);
        // SAFETY: signal zero does not mutate the process and only probes
        // whether the pid observed above still exists.
        if executable.is_none() && unsafe { libc::kill(pid, 0) } != 0 {
            continue;
        }
        processes.push((pid, command.to_string(), executable));
    }
    Ok(processes)
}

#[cfg(target_os = "macos")]
fn running_app_processes(paths: &[PathBuf]) -> Result<Vec<(libc::pid_t, PathBuf)>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let names = paths
        .iter()
        .filter_map(|path| path.file_name())
        .collect::<std::collections::HashSet<_>>();
    // The kernel reports resolved paths; a target spelled through a symlink
    // (`/tmp`, a linked Applications folder) must still find its processes.
    let resolved = paths
        .iter()
        .map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
        .collect::<Vec<_>>();
    let mut matches = Vec::new();
    for (pid, command, executable) in process_executables()? {
        let Some(executable) = executable else {
            // Deleted development binaries can keep running after proc_pidpath
            // loses their path. An unrelated absolute launch path is not an app
            // helper merely because it shares the name `lf`. Never signal a
            // process from this hint alone.
            let launched = Path::new(&command);
            let could_be_app = if launched.is_absolute() {
                paths.iter().any(|path| path == launched)
            } else {
                launched
                    .file_name()
                    .is_some_and(|name| names.contains(name))
            };
            if could_be_app {
                return Err(anyhow!(
                    "cannot prove executable identity for live app/helper process {pid} ({command})"
                ));
            }
            continue;
        };
        if resolved.iter().any(|path| path == &executable) {
            matches.push((pid, executable));
        }
    }
    Ok(matches)
}

#[cfg(all(test, target_os = "macos"))]
mod app_process_tests {
    use super::{
        commit_app_bundle, converge_release_app, desktop_executable_paths, quiesce_app_processes,
        running_app_processes, stage_app_copy,
    };
    use loopflow_execution::installation::{ArtifactSet, InstallSelection, InstallSource};
    use loopflow_execution::process::OsProcess;
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    struct TestProcess(Child);

    impl TestProcess {
        fn start(executable: &Path) -> Self {
            let mut child = TestProcess(
                Command::new(executable)
                    .args([
                        "--ignored",
                        "--nocapture",
                        "--exact",
                        "lf::commands::install::app_process_tests::app_process_fixture",
                    ])
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let mut output = BufReader::new(child.0.stdout.take().unwrap());
            loop {
                let mut line = String::new();
                assert_ne!(
                    output.read_line(&mut line).unwrap(),
                    0,
                    "fixture exited before startup"
                );
                if line.trim_end().ends_with("ready") {
                    break;
                }
            }
            child
        }
    }

    impl Drop for TestProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    #[ignore = "entry point for the process-discovery fixture"]
    fn app_process_fixture() {
        println!("ready");
        std::thread::sleep(Duration::from_secs(60));
    }

    fn assert_retired_helper(child: &mut TestProcess, scratch: &Path) {
        let mut entries = fs::read_dir(scratch).unwrap();
        let slot = entries.next().unwrap().unwrap();
        assert!(
            entries.next().is_none(),
            "expected only the live bundle's slot"
        );
        assert!(uuid::Uuid::parse_str(&slot.file_name().to_string_lossy()).is_ok());
        let helper = slot.path().join("Loopflow.app/Contents/MacOS/lf");
        assert!(helper.is_file());
        assert_eq!(
            OsProcess::executable(child.0.id()),
            Some(helper.canonicalize().unwrap())
        );
        assert!(child.0.try_wait().unwrap().is_none());
    }

    #[test]
    fn bundle_replacement_stops_desktop_and_preserves_a_live_session_helper() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let app = root.join("Applications/Loopflow.app");
        let helper = app.join("Contents/MacOS/lf");
        let desktop = app.join("Contents/MacOS/Loopflow");
        fs::create_dir_all(helper.parent().unwrap()).unwrap();
        fs::copy(std::env::current_exe().unwrap(), &helper).unwrap();
        fs::copy(&helper, &desktop).unwrap();
        let mut child = TestProcess::start(&helper);
        let mut app_process = TestProcess::start(&desktop);
        let selection = InstallSelection {
            installation_id: "fixture".into(),
            source: InstallSource::Published,
            store: root.join("store"),
            artifact_set: ArtifactSet {
                id: "fixture".into(),
                source: InstallSource::Published,
                source_revision: "fixture".into(),
                source_identity: "fixture".into(),
                build_label: None,
                content_sha256: "fixture".into(),
                artifacts: vec![],
            },
        };
        quiesce_app_processes(&desktop_executable_paths(&selection, Some(&app))).unwrap();
        assert!(!app_process.0.wait().unwrap().success());
        assert!(child.0.try_wait().unwrap().is_none());
        let source = root.join("candidate/Loopflow.app");
        fs::create_dir_all(source.join("Contents/MacOS")).unwrap();
        fs::write(source.join("Contents/MacOS/lf"), "replacement").unwrap();
        let staged = stage_app_copy(&source, &app).unwrap();
        commit_app_bundle(&staged, &app).unwrap();
        converge_release_app(&app);
        let scratch = root.join("Applications/.Loopflow.app.noindex");
        assert_retired_helper(&mut child, &scratch);
        assert_eq!(
            fs::read_to_string(app.join("Contents/MacOS/lf")).unwrap(),
            "replacement"
        );
        drop(child);
        converge_release_app(&app);
        assert!(!scratch.exists());
    }

    #[test]
    fn convergence_nests_a_flat_retired_bundle_with_a_live_helper() {
        let directory = tempfile::tempdir().unwrap();
        // macOS temp paths resolve through `/var` -> `/private/var`; the kernel
        // reports the resolved path of the live helper.
        let applications = directory.path().join("Applications");
        let app = applications.join("Loopflow.app");
        let scratch = applications.join(".Loopflow.app.noindex");
        let flat = scratch.join("superseded.switch-legacy");
        let helper = flat.join("Contents/MacOS/lf");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(helper.parent().unwrap()).unwrap();
        fs::copy(std::env::current_exe().unwrap(), &helper).unwrap();
        let mut child = TestProcess::start(&helper);

        converge_release_app(&app);

        assert!(!flat.exists());
        assert_retired_helper(&mut child, &scratch);

        drop(child);
        converge_release_app(&app);
        assert!(!scratch.exists());
    }

    #[test]
    fn deleted_cli_does_not_block_app_upgrade() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let cli = root.join("lf");
        // A copied Apple platform binary is killed under the network sandbox.
        // Use this test executable so the fixture also runs in isolated CI.
        fs::copy(std::env::current_exe().unwrap(), &cli).unwrap();
        let mut child = TestProcess::start(&cli);
        let pid = child.0.id() as libc::pid_t;
        let app_helper = root.join("Loopflow.app/Contents/MacOS/lf");

        // A known helper must still be found by its exact executable path.
        assert!(running_app_processes(std::slice::from_ref(&cli))
            .unwrap()
            .contains(&(pid, cli.clone())));
        fs::remove_file(&cli).unwrap();

        assert!(running_app_processes(&[app_helper]).unwrap().is_empty());
        // An unresolved process launched from the actual target still blocks;
        // its launch name alone never grants permission to signal it.
        assert!(running_app_processes(&[cli])
            .unwrap_err()
            .to_string()
            .contains(&pid.to_string()));
        assert!(child.0.try_wait().unwrap().is_none());
    }
}

#[cfg(not(target_os = "macos"))]
fn running_app_processes(_paths: &[PathBuf]) -> Result<Vec<(libc::pid_t, PathBuf)>> {
    Ok(Vec::new())
}

#[cfg(target_os = "macos")]
fn quiesce_app_processes(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let force_at = Instant::now() + Duration::from_secs(5);
    loop {
        let running = running_app_processes(paths)?;
        if running.is_empty() {
            return Ok(());
        }
        let signal = if Instant::now() >= force_at {
            libc::SIGKILL
        } else {
            libc::SIGTERM
        };
        for (pid, _) in &running {
            // SAFETY: pids were re-read from the OS in this iteration; ESRCH
            // is an expected race with a process exiting cooperatively.
            let result = unsafe { libc::kill(*pid, signal) };
            if result != 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(anyhow!("stop Desktop process {pid}: {error}"));
                }
            }
        }
        if Instant::now() >= deadline {
            let paths = running
                .iter()
                .map(|(_, path)| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(anyhow!(
                "old Desktop processes remained live after 10s: {paths}"
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(not(target_os = "macos"))]
fn quiesce_app_processes(_paths: &[PathBuf]) -> Result<()> {
    Ok(())
}

fn quiesce_switch_app(
    root: &Path,
    receipt: &mut loopflow_execution::installation::SwitchReceipt,
) -> Result<()> {
    let paths = receipt
        .prior
        .as_ref()
        .map(|prior| desktop_executable_paths(prior, receipt.activation.app.as_deref()))
        .unwrap_or_default();
    receipt.app_was_running = !running_app_processes(&paths)?.is_empty();
    loopflow_execution::installation::write_switch(root, receipt)?;
    quiesce_app_processes(&paths)
}

#[cfg(target_os = "macos")]
fn resume_switch_app(receipt: &loopflow_execution::installation::SwitchReceipt) -> Result<()> {
    if !receipt.app_was_running {
        return Ok(());
    }
    let home = switch_home(&receipt.target.store)?;
    if installation::server::start_mode(home)? == installation::server::StartMode::Held {
        return Ok(());
    }
    let app = receipt
        .activation
        .app
        .as_deref()
        .ok_or_else(|| anyhow!("install receipt lost the app activation target"))?;
    let selection = if receipt.active_selection_committed {
        &receipt.target
    } else {
        receipt.prior.as_ref().context("no prior app to resume")?
    };
    verify_selected_app_bundle(app, &selection.artifact_set)?;
    let status = Command::new("/usr/bin/open")
        .args(["-g"])
        .arg(app)
        .status()
        .with_context(|| format!("restart installed app {}", app.display()))?;
    if !status.success() {
        return Err(anyhow!("restart installed app {}: {status}", app.display()));
    }
    let expected = [app.join("Contents/MacOS/Loopflow")];
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if !running_app_processes(&expected)?.is_empty() {
            verify_selected_app_bundle(app, &selection.artifact_set)?;
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(anyhow!(
        "installed app {} did not report the expected executable within 10s",
        app.display()
    ))
}

#[cfg(not(target_os = "macos"))]
fn resume_switch_app(_receipt: &loopflow_execution::installation::SwitchReceipt) -> Result<()> {
    Ok(())
}

fn required_installation_artifact_roles(
    has_app: bool,
) -> Vec<loopflow_execution::installation::ArtifactRole> {
    let mut roles = vec![loopflow_execution::installation::ArtifactRole::Cli];
    if has_app {
        roles.extend([
            loopflow_execution::installation::ArtifactRole::App,
            loopflow_execution::installation::ArtifactRole::AppHelper("lf".to_string()),
        ]);
    }
    roles
}

fn retain_bundle_artifacts(
    source: Option<&Path>,
    root: &Path,
    set_id: &str,
    candidate: &CandidateIdentity,
) -> Result<Vec<loopflow_execution::installation::ArtifactIdentity>> {
    let Some(source) = source else {
        return Ok(Vec::new());
    };
    if !source.is_dir() {
        return Err(anyhow!(
            "installed app fallback {} is missing",
            source.display()
        ));
    }
    let parent = root.join("artifacts").join(set_id);
    fs::create_dir_all(&parent)
        .with_context(|| format!("create retained artifact directory {}", parent.display()))?;
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700))?;
    let destination = parent.join("Loopflow.app");
    let source_digest = tree_sha256(source)?;
    if !destination.exists() {
        let temporary = parent.join(format!(".Loopflow.app.{}", Uuid::new_v4().simple()));
        copy_tree(source, &temporary)?;
        fs::rename(&temporary, &destination).with_context(|| {
            format!(
                "retain installed app {} as {}",
                source.display(),
                destination.display()
            )
        })?;
        fs::File::open(&parent)?.sync_all()?;
    }
    let retained_digest = tree_sha256(&destination)?;
    if retained_digest != source_digest {
        return Err(anyhow!(
            "retained app {} digest mismatch for artifact set {set_id}",
            destination.display()
        ));
    }
    capture_bundle_artifacts(&destination, candidate)
}

fn capture_bundle_artifacts(
    bundle: &Path,
    candidate: &CandidateIdentity,
) -> Result<Vec<loopflow_execution::installation::ArtifactIdentity>> {
    let app = bundle.join("Contents/MacOS/Loopflow");
    let cli = bundle.join("Contents/MacOS/lf");
    let helper = read_binary_preflight(&cli)
        .with_context(|| format!("validate retained app helper {}", cli.display()))?;
    if helper.candidate != *candidate {
        return Err(anyhow!(
            "retained app helper {} is not revision {}",
            cli.display(),
            candidate.source_revision
        ));
    }
    Ok(vec![
        loopflow_execution::installation::ArtifactIdentity::capture(
            loopflow_execution::installation::ArtifactRole::App,
            &app,
        )?,
        loopflow_execution::installation::ArtifactIdentity::capture(
            loopflow_execution::installation::ArtifactRole::AppHelper("lf".to_string()),
            &cli,
        )?,
    ])
}

fn verify_matching_bundles(source: &Path, target: &Path) -> Result<()> {
    let source_digest = tree_sha256(source)?;
    let target_digest = tree_sha256(target)?;
    if source_digest != target_digest {
        return Err(anyhow!(
            "activated app {} does not match retained artifact {}",
            target.display(),
            source.display()
        ));
    }
    Ok(())
}

fn installation_artifact_set(
    root: &Path,
    source: loopflow_execution::installation::InstallSource,
    candidate: &CandidateIdentity,
    cli: &Path,
    app: Option<&Path>,
) -> Result<loopflow_execution::installation::ArtifactSet> {
    let digest = installation::artifact_set_sha256(cli, None, app)?;
    let label = source.as_str();
    let id = format!("{label}-{digest}");
    let mut artifacts = vec![loopflow_execution::installation::ArtifactIdentity::capture(
        loopflow_execution::installation::ArtifactRole::Cli,
        cli,
    )?];
    artifacts.extend(retain_bundle_artifacts(app, root, &id, candidate)?);
    let set = loopflow_execution::installation::ArtifactSet {
        id,
        source,
        source_revision: candidate.source_revision.clone(),
        source_identity: candidate.source_identity.clone(),
        build_label: candidate.build_label.clone(),
        content_sha256: digest,
        artifacts,
    };
    set.verify(&required_installation_artifact_roles(app.is_some()))?;
    Ok(set)
}

fn bootstrap_published_install(
    root: &Path,
    artifacts: &PromotionArtifacts<'_>,
) -> Result<loopflow_execution::installation::ActiveInstall> {
    let repair = "run `lf install`";
    let store = loopflow_execution::store::production_database_path();
    if !store.is_file() {
        return Err(anyhow!(
            "the reliable published store {} is missing; {repair}",
            store.display()
        ));
    }
    let cli = stage_binary(artifacts.cli_target, &lf_bin_dir()).with_context(|| {
        format!(
            "retain published CLI fallback at {}; {repair}",
            artifacts.cli_target.display()
        )
    })?;
    let preflight = read_binary_preflight(&cli)
        .with_context(|| format!("validate published CLI fallback; {repair}"))?;
    validate_fallback_verdict(&preflight.verdict).with_context(|| {
        format!("the published fallback does not recognize its store; {repair}")
    })?;
    let fallback = installation_artifact_set(
        root,
        loopflow_execution::installation::InstallSource::Published,
        &preflight.candidate,
        &cli,
        artifacts.app_target,
    )
    .with_context(|| format!("retain the complete published fallback; {repair}"))?;
    if let Some(app_target) = artifacts.app_target {
        let retained_app = fallback
            .artifact(&loopflow_execution::installation::ArtifactRole::App)
            .expect("complete published fallback has an app");
        verify_matching_bundles(bundle_for_app_artifact(&retained_app.path)?, app_target)?;
    }
    let selection = loopflow_execution::installation::InstallSelection {
        installation_id: format!("published-{}", &fallback.id[fallback.id.len() - 16..]),
        source: loopflow_execution::installation::InstallSource::Published,
        artifact_set: fallback.clone(),
        store,
    };
    let active = loopflow_execution::installation::ActiveInstall {
        schema_version: 1,
        selection,
        published_fallback: fallback.clone(),
        retained_published_sets: vec![fallback],
    };
    loopflow_execution::installation::write_active(root, &active)?;
    Ok(active)
}

fn active_selection_has_settled_receipt(
    root: &Path,
    selection: &loopflow_execution::installation::InstallSelection,
) -> Result<bool> {
    let receipts = match fs::read_dir(root.join("receipts")) {
        Ok(receipts) => receipts,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).context("read settled install receipts"),
    };
    for entry in receipts {
        let entry = entry?;
        if !entry.file_type()?.is_file()
            || entry.path().extension().and_then(|value| value.to_str()) != Some("json")
        {
            continue;
        }
        let bytes = fs::read(entry.path())?;
        let receipt: loopflow_execution::installation::SwitchReceipt =
            serde_json::from_slice(&bytes).with_context(|| {
                format!("parse settled install receipt {}", entry.path().display())
            })?;
        if receipt.phase == loopflow_execution::installation::SwitchPhase::Settled
            && receipt.active_selection_committed
            && receipt.target == *selection
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Only promotion verifies artifact bytes. A stream check can skip fetching
/// them when the requested revision is already settled and still linked.
fn published_revision_is_active(
    root: &Path,
    revision: &str,
    activation: &installation::ActivationTargets,
    store: &Path,
) -> bool {
    let Ok(installation::InstallationState::Settled(active)) = installation::read_state(root)
    else {
        return false;
    };
    active.selection.artifact_set.source_revision == revision
        && published_selection_is_active(root, &active.selection, activation, store)
            .unwrap_or(false)
}

fn published_selection_is_active(
    root: &Path,
    selection: &installation::InstallSelection,
    activation: &installation::ActivationTargets,
    store: &Path,
) -> Result<bool> {
    let set = &selection.artifact_set;
    if selection.source != installation::InstallSource::Published
        || selection.store != store
        || !active_selection_has_settled_receipt(root, selection)?
        || set.artifact(&ArtifactRole::App).is_some() != activation.app.is_some()
    {
        return Ok(false);
    }
    let cli = set
        .artifact(&ArtifactRole::Cli)
        .expect("validated installation has a CLI");
    let gate = installation::entry_gate_path(root, &ArtifactRole::Cli)?;
    if !gate.is_file() || verify_cli_target(&cli.path, activation).is_err() {
        return Ok(false);
    }
    if let Some(legacy_app) = &activation.legacy_app {
        match fs::symlink_metadata(legacy_app) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("inspect legacy app {}", legacy_app.display()))
            }
        }
    }
    Ok(true)
}

fn active_install_matches_candidate(
    root: &Path,
    active: &loopflow_execution::installation::ActiveInstall,
    artifacts: &PromotionArtifacts<'_>,
    candidate_binary: &Path,
    candidate: &CandidateIdentity,
    store: &Path,
) -> Result<bool> {
    let set = &active.selection.artifact_set;
    if !published_selection_is_active(root, &active.selection, &artifacts.activation(), store)?
        || set.source_revision != candidate.source_revision
        || set.source_identity != candidate.source_identity
    {
        return Ok(false);
    }
    let digest = installation::artifact_set_sha256(candidate_binary, None, artifacts.app_source)?;
    if set.content_sha256 != digest {
        return Ok(false);
    }
    set.verify(&required_installation_artifact_roles(
        artifacts.app_source.is_some(),
    ))?;
    if let Some(app) = artifacts.app_target {
        if verify_selected_app_bundle(app, set).is_err() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn restore_switch(root: &Path, receipt: &SwitchReceipt, fence: Option<EpochFence>) -> Result<()> {
    installation::clear_switch(root, &receipt.id)?;
    let server = match fence {
        Some(fence) if receipt.server_fence.as_ref().is_some_and(|f| f.was_running) => {
            let prior = receipt
                .prior
                .as_ref()
                .and_then(|prior| prior.artifact_set.lf_helper())
                .unwrap_or(&receipt.coordinator);
            fence.resume_prior(prior).context("resume the prior server")
        }
        _ => Ok(()),
    };
    let app = resume_switch_app(receipt);
    server.and(app)
}

fn restore_after_error(
    root: &Path,
    receipt: &SwitchReceipt,
    fence: Option<EpochFence>,
    error: anyhow::Error,
) -> anyhow::Error {
    match restore_switch(root, receipt, fence) {
        Ok(()) => error,
        Err(restore) => anyhow!("{error:#}; could not restore the prior install: {restore:#}"),
    }
}

fn advance_fenced_store(
    root: &Path,
    receipt: &mut SwitchReceipt,
    mut fence: EpochFence,
    revalidate: impl FnOnce(&SwitchReceipt) -> Result<Verdict>,
) -> Result<EpochFence> {
    // The prior server could change Work after the initial preview.
    let result = fence.stop_server().and_then(|()| {
        let verdict = revalidate(receipt)?;
        advance_switch_store(root, receipt, &verdict)
    });
    match result {
        Ok(()) => Ok(fence),
        Err(error) => Err(restore_after_error(root, receipt, Some(fence), error)),
    }
}

fn switch_home(store: &Path) -> Result<&Path> {
    store.parent().context("switch store has no Machine home")
}

fn lock_switch_server(store: &Path) -> Result<EpochFence> {
    EpochFence::lock(switch_home(store)?)
}

fn hold_installation(store: &Path) -> Result<EpochFence> {
    let mut fence = lock_switch_server(store)?;
    fence.hold()?;
    eprintln!("Machine held for verification. Run `lf server resume` after verification.");
    Ok(fence)
}

fn plan_switch_fence(receipt: &mut SwitchReceipt, hold: bool) -> Result<Option<EpochFence>> {
    let store = &receipt.target.store;
    let held = hold.then(|| hold_installation(store)).transpose()?;
    let Some(upgrade) = installation::pending_server_upgrade(store)? else {
        return Ok(held);
    };
    let fence = match held {
        Some(fence) => fence,
        None => lock_switch_server(store)?,
    };
    receipt.server_fence = Some(ServerFence {
        upgrade,
        // Never restore an older executable that may ignore the marker.
        was_running: !hold && fence.was_running()?,
    });
    receipt.recovery_owner = installation::RecoveryOwner::Candidate;
    Ok(Some(fence))
}

fn bundle_for_app_artifact(path: &Path) -> Result<&Path> {
    path.parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .ok_or_else(|| {
            anyhow!(
                "app artifact {} is not inside an app bundle",
                path.display()
            )
        })
}

fn recover_switch_targets(
    root: &Path,
    receipt: &mut SwitchReceipt,
    candidate: &CandidateIdentity,
) -> Result<()> {
    receipt.candidate.verify()?;
    if let Some(target) = receipt.activation.app.as_deref() {
        if let Err(error) = verify_selected_app_bundle(target, &receipt.target.artifact_set) {
            let app = receipt
                .target
                .artifact_set
                .artifact(&loopflow_execution::installation::ArtifactRole::App)
                .ok_or_else(|| anyhow!("install switch {} target has no app", receipt.id))?;
            app.verify()?;
            let source = bundle_for_app_artifact(&app.path)?;
            if source == target {
                return Err(error);
            }
            let verdict = read_binary_preflight(&receipt.candidate.path)?.verdict;
            let staged = stage_app_bundle(source, target, candidate, &verdict)?;
            return activate_switch_targets(root, receipt, Some(&staged));
        }
    }
    activate_switch_targets(root, receipt, None)
}

fn delegate_switch_recovery(
    receipt: &loopflow_execution::installation::SwitchReceipt,
) -> Result<()> {
    let recovery = receipt.recovery_artifact();
    recovery.verify()?;
    let current = fs::canonicalize(
        std::env::current_exe().context("resolve running install recovery coordinator")?,
    )?;
    if current == recovery.path {
        return recover_switch(Some(&receipt.id));
    }
    if receipt.target_store_advance_started && receipt.server_fence.is_none() {
        preflight_switch_candidate(receipt)?;
    }
    // The pinned owner can predate the machine rename; resolve the operation
    // without coupling recovery to its command group.
    let status = Command::new(&recovery.path)
        .args(["install", "recover-switch", "--switch", &receipt.id])
        .status()
        .with_context(|| {
            format!(
                "run receipt-pinned install recovery owner {}",
                recovery.path.display()
            )
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!("install switch recovery candidate exited {status}"))
    }
}

fn advance_switch(switch_id: &str) -> Result<()> {
    // The initiating promotion checked Task ownership before writing this
    // receipt. Continuation uses its pinned authority, not ordinary selection:
    // a first installation has no selected runtime until this operation finishes.
    loopflow_execution::promotion_lock::require_exclusive_holder()
        .context("verify the receipt-pinned promotion coordinator")?;
    let root = loopflow_execution::installation::root()?;
    let mut receipt = match loopflow_execution::installation::read_state(&root)? {
        loopflow_execution::installation::InstallationState::Switching(receipt)
            if receipt.id == switch_id =>
        {
            *receipt
        }
        loopflow_execution::installation::InstallationState::Switching(receipt) => {
            return Err(anyhow!(
                "install switch {} is active, not {switch_id}",
                receipt.id
            ))
        }
        _ => return Err(anyhow!("install switch {switch_id} is not active")),
    };
    let current = fs::canonicalize(
        std::env::current_exe().context("resolve receipt-pinned install candidate")?,
    )?;
    if current != receipt.candidate.path {
        return Err(anyhow!(
            "install switch {} must advance with candidate {}",
            receipt.id,
            receipt.candidate.path.display()
        ));
    }
    receipt.candidate.verify()?;
    loopflow_execution::installation::authorize_current_for_switch(
        &loopflow_execution::installation::ArtifactRole::Cli,
        Some(&receipt.id),
    )?;
    if receipt.phase != loopflow_execution::installation::SwitchPhase::Advancing
        || receipt.recovery_owner != loopflow_execution::installation::RecoveryOwner::Candidate
        || !receipt.target_store_advance_started
    {
        return Err(anyhow!(
            "install switch {} has not handed target-store advance to its candidate",
            receipt.id
        ));
    }
    if receipt.target_store_advanced {
        return Ok(());
    }
    let candidate = CandidateIdentity::current();
    if candidate.source_revision != receipt.target.artifact_set.source_revision
        || candidate.source_identity != receipt.target.artifact_set.source_identity
    {
        return Err(anyhow!(
            "install switch {} candidate build identity does not match its receipt",
            receipt.id
        ));
    }
    anyhow::ensure!(
        receipt.server_fence.is_none(),
        "a fenced store advances inside its promotion coordinator"
    );
    advance_published_store(&root, &mut receipt)
}

fn advance_published_store(root: &Path, receipt: &mut SwitchReceipt) -> Result<()> {
    match receipt.target.source {
        loopflow_execution::installation::InstallSource::Development => {
            return Err(anyhow!("development installations are retired; install a published release with `lf install`"));
        }
        loopflow_execution::installation::InstallSource::Published => {
            loopflow_execution::store::opening::open_for_promotion(&receipt.target.store)
                .map_err(|error| anyhow!("advance reliable published store: {error}"))?;
        }
        source => return Err(anyhow!("unsupported installation source: {source:?}")),
    }
    receipt.target_store_advanced = true;
    installation::write_switch(root, receipt)
}

fn run_switch_candidate(receipt: &loopflow_execution::installation::SwitchReceipt) -> Result<()> {
    receipt.candidate.verify()?;
    let status = Command::new(&receipt.candidate.path)
        .args(["install", "advance-switch", "--switch", &receipt.id])
        .env(
            loopflow_execution::installation::INSTALL_SWITCH_ENV,
            receipt.id.as_str(),
        )
        .status()
        .with_context(|| {
            format!(
                "run receipt-pinned install candidate {}",
                receipt.candidate.path.display()
            )
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!("install switch candidate exited {status}"))
    }
}

fn advance_switch_store(root: &Path, receipt: &mut SwitchReceipt, verdict: &Verdict) -> Result<()> {
    if receipt.target_store_advanced {
        return Ok(());
    }
    receipt.recovery_owner = loopflow_execution::installation::RecoveryOwner::Candidate;
    receipt.target_store_advance_started = true;
    receipt.target_store_advanced = store_is_exact(verdict);
    receipt.phase = loopflow_execution::installation::SwitchPhase::Advancing;
    installation::write_switch(root, receipt)?;

    if receipt.target_store_advanced {
        return Ok(());
    }
    if receipt.server_fence.is_some() {
        // A child migrator could outlive the process holding the Machine locks.
        return advance_published_store(root, receipt);
    }
    run_switch_candidate(receipt)?;
    match installation::read_state(root)? {
        loopflow_execution::installation::InstallationState::Switching(current)
            if current.id == receipt.id && current.target_store_advanced =>
        {
            *receipt = *current;
            Ok(())
        }
        _ => Err(anyhow!(
            "install switch {} candidate returned without committing target-store evidence",
            receipt.id
        )),
    }
}

fn advance_installation(
    root: &Path,
    switch: &mut SwitchReceipt,
    fence: Option<EpochFence>,
    in_place: bool,
    verdict: &Verdict,
) -> Result<Option<EpochFence>> {
    installation::write_switch(root, switch)?;
    if !in_place {
        if let Err(error) = quiesce_switch_app(root, switch) {
            return Err(restore_after_error(root, switch, fence, error));
        }
    }
    if switch.server_fence.is_some() {
        let fence =
            fence.context("a planning epoch or reader floor change requires a server fence")?;
        return advance_fenced_store(root, switch, fence, fenced_switch_verdict).map(Some);
    }
    advance_switch_store(root, switch, verdict)?;
    Ok(fence)
}

fn fenced_switch_verdict(receipt: &SwitchReceipt) -> Result<Verdict> {
    let preview = build_preview(&receipt.target.store);
    if let Verdict::Reject { reasons } = &preview.verdict {
        anyhow::bail!(
            "install switch {} candidate validation refused:\n  - {}",
            receipt.id,
            reasons.join("\n  - ")
        );
    }
    anyhow::ensure!(
        !receipt.target_store_advanced || store_is_exact(&preview.verdict),
        "install switch {} candidate still has pending migrations",
        receipt.id
    );
    Ok(preview.verdict)
}

fn preflight_switch_candidate(
    receipt: &loopflow_execution::installation::SwitchReceipt,
) -> Result<BinaryPreflight> {
    receipt.candidate.verify()?;
    let preflight = read_binary_preflight(&receipt.candidate.path)?;
    if preflight.candidate.source_revision != receipt.target.artifact_set.source_revision
        || preflight.candidate.source_identity != receipt.target.artifact_set.source_identity
    {
        return Err(anyhow!(
            "install switch {} candidate preflight does not match its target receipt",
            receipt.id
        ));
    }
    preflight
        .require_promotable()
        .with_context(|| format!("install switch {} cannot recover its candidate", receipt.id))?;
    if receipt.target_store_advanced && !preflight.is_exact() {
        anyhow::bail!(
            "install switch {} candidate still has pending migrations",
            receipt.id
        );
    }
    Ok(preflight)
}

fn finish_switch(
    root: &Path,
    receipt: &mut SwitchReceipt,
    bin_dir: &Path,
    fence: Option<EpochFence>,
    start: impl FnOnce(&SwitchReceipt) -> Result<()>,
) -> Result<()> {
    let active = commit_installation_switch(root, receipt)?;
    prune_superseded_artifacts(root, bin_dir, &active);
    settle_migration_backups(
        &active.selection.store,
        crate::lf::commands::binaries::inventory(),
    );
    drop(fence);
    let server = if receipt.server_fence.as_ref().is_some_and(|f| f.was_running) {
        start(receipt).context(
            "Loopflow was updated, but its server is unavailable. Run `lf server status` for readiness and `lf install server` to retry startup",
        )
    } else {
        Ok(())
    };
    // The switch is settled: reopen the app promotion quit even when the server failed.
    let app = resume_switch_app(receipt);
    server.and(app)
}

fn commit_installation_switch(
    root: &Path,
    receipt: &mut loopflow_execution::installation::SwitchReceipt,
) -> Result<loopflow_execution::installation::ActiveInstall> {
    settle_legacy_app(&receipt.activation)?;
    // The settled selection retains the fallback this switch replaces.
    let active = active_install_from_switch(receipt);
    if !receipt.active_selection_committed {
        receipt.published_fallback = Some(active.published_fallback.clone());
        receipt.phase = loopflow_execution::installation::SwitchPhase::Settled;
        receipt.active_selection_committed = true;
        loopflow_execution::installation::write_switch(root, receipt)?;
    }
    loopflow_execution::installation::settle_switch(root, receipt, &active)?;
    if let Some(target) = receipt.activation.app.as_deref() {
        converge_release_app(target);
    }
    Ok(active)
}

/// The pre-migration clone outlives settlement while any process still runs an
/// older build: those processes read the live store, and the clone is the restore
/// point for the generation they were written against, the only copy once a
/// migration dropped something. With none left, the settled lf opens the store
/// and nothing restores the clone, so it goes.
fn settle_migration_backups(
    store: &Path,
    inventory: Result<crate::lf::commands::binaries::BinaryInventory>,
) {
    match inventory {
        Ok(inventory) if inventory.superseded().next().is_some() => {}
        Ok(_) => loopflow_execution::store::migrations::prune_migration_backups(store, 0),
        Err(error) => {
            tracing::warn!(%error, "pre-migration clone kept: live lf processes are unknown")
        }
    }
}

fn is_content_addressed(name: &str, labels: &[&str]) -> bool {
    name.split_once('-').is_some_and(|(label, digest)| {
        labels.contains(&label)
            && digest.len() == 64
            && digest
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Every install stages a CLI and an app bundle under their content address,
/// and nothing removed them. Once a switch settles, only the active install's
/// own sets can be selected again, so the rest goes: staged binaries (and the
/// retired daemon's) and retained bundles that no set names and no live process
/// executes. Other names are left alone. Failure leaves files for the next
/// settlement and never fails the install.
fn prune_superseded_artifacts(
    root: &Path,
    bin_dir: &Path,
    active: &loopflow_execution::installation::ActiveInstall,
) {
    let running = match running_executables() {
        Ok(running) => running,
        Err(error) => {
            tracing::warn!(%error, "superseded install artifacts were kept: live executables are unknown");
            return;
        }
    };
    let kept: Vec<PathBuf> = [&active.selection.artifact_set, &active.published_fallback]
        .into_iter()
        .chain(&active.retained_published_sets)
        .flat_map(|set| &set.artifacts)
        .map(|artifact| artifact.path.clone())
        .chain(running)
        .map(|path| fs::canonicalize(&path).unwrap_or(path))
        .collect();
    for (directory, labels) in [
        (bin_dir.to_path_buf(), ["lf", "lfd"]),
        (root.join("artifacts"), ["published", "development"]),
    ] {
        let Ok(directory) = fs::canonicalize(&directory) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let superseded = entry
                .file_name()
                .to_str()
                .is_some_and(|name| is_content_addressed(name, &labels))
                && !kept.iter().any(|kept| kept.starts_with(&path));
            if !superseded {
                continue;
            }
            match remove_path(&path) {
                Ok(()) => {
                    tracing::info!(path = %path.display(), "removed superseded install artifact")
                }
                Err(error) => {
                    tracing::warn!(%error, "superseded install artifact was not removed")
                }
            }
        }
    }
}

/// Executable paths of every live process this account can see.
#[cfg(target_os = "macos")]
fn running_executables() -> Result<Vec<PathBuf>> {
    Ok(process_executables()?
        .into_iter()
        // A process whose path the kernel withholds keeps the name it was launched as.
        .map(|(_, command, executable)| executable.unwrap_or_else(|| PathBuf::from(command)))
        .collect())
}

#[cfg(not(target_os = "macos"))]
fn running_executables() -> Result<Vec<PathBuf>> {
    let mut running = Vec::new();
    for entry in fs::read_dir("/proc").context("enumerate processes")? {
        if let Ok(executable) = fs::read_link(entry?.path().join("exe")) {
            running.push(executable);
        }
    }
    Ok(running)
}

fn recover_switch(switch_id: Option<&str>) -> Result<()> {
    let Some(switch_id) = switch_id else {
        if let loopflow_execution::installation::InstallationState::Switching(receipt) =
            loopflow_execution::installation::read_state(&loopflow_execution::installation::root()?)?
        {
            delegate_switch_recovery(&receipt)?;
        }
        return Ok(());
    };
    let _lock = loopflow_execution::promotion_lock::acquire_exclusive()
        .context("acquire the exclusive promotion lock for install recovery")?;
    let root = loopflow_execution::installation::root()?;
    let mut receipt = match loopflow_execution::installation::read_state(&root)? {
        loopflow_execution::installation::InstallationState::Switching(receipt)
            if receipt.id == switch_id =>
        {
            *receipt
        }
        loopflow_execution::installation::InstallationState::Switching(receipt) => {
            return Err(anyhow!(
                "install switch {} is active, not {switch_id}",
                receipt.id
            ))
        }
        _ => return Ok(()),
    };
    let current = fs::canonicalize(
        std::env::current_exe().context("resolve running install recovery owner")?,
    )?;
    let expected = receipt.recovery_artifact();
    if receipt.server_fence.is_some() {
        anyhow::ensure!(
            current == expected.path,
            "install switch {} must recover with {}",
            receipt.id,
            expected.path.display()
        );
        expected.verify()?;
        return recover_fenced_switch(&root, &mut receipt, &lf_bin_dir(), start_fenced_server);
    }
    let exact_candidate = if receipt.target_store_advance_started || current != expected.path {
        let preflight = preflight_switch_candidate(&receipt)?;
        (receipt.target.source == loopflow_execution::installation::InstallSource::Published
            && preflight.is_exact())
        .then_some(preflight.candidate)
    } else {
        None
    };
    if current != expected.path && exact_candidate.is_none() {
        return Err(anyhow!(
            "install switch {} must recover with {}",
            receipt.id,
            expected.path.display()
        ));
    }
    expected.verify()?;

    if receipt.phase == loopflow_execution::installation::SwitchPhase::Settled
        && receipt.active_selection_committed
    {
        let active = commit_installation_switch(&root, &mut receipt)?;
        prune_superseded_artifacts(&root, &lf_bin_dir(), &active);
        return Ok(());
    }

    if !receipt.target_store_advance_started {
        return restore_switch(&root, &receipt, None);
    }

    if !receipt.target_store_advanced {
        if exact_candidate.is_some() {
            receipt.target_store_advanced = true;
            installation::write_switch(&root, &receipt)?;
        } else {
            installation::authorize_current_for_switch(&ArtifactRole::Cli, Some(&receipt.id))?;
            advance_published_store(&root, &mut receipt)?;
        }
    }
    quiesce_recovering_app(&receipt)?;
    let candidate = exact_candidate.unwrap_or_else(CandidateIdentity::current);
    recover_switch_targets(&root, &mut receipt, &candidate)?;
    finish_switch(
        &root,
        &mut receipt,
        &lf_bin_dir(),
        None,
        start_fenced_server,
    )
}

fn recover_fenced_switch(
    root: &Path,
    receipt: &mut SwitchReceipt,
    bin_dir: &Path,
    start: impl FnOnce(&SwitchReceipt) -> Result<()>,
) -> Result<()> {
    if receipt.active_selection_committed {
        return finish_switch(root, receipt, bin_dir, None, start);
    }
    let fence = lock_switch_server(&receipt.target.store)?;
    if !receipt.target_store_advance_started {
        return restore_switch(root, receipt, Some(fence));
    }
    quiesce_recovering_app(receipt)?;
    let fence = advance_fenced_store(root, receipt, fence, fenced_switch_verdict)?;
    recover_switch_targets(root, receipt, &CandidateIdentity::current())?;
    finish_switch(root, receipt, bin_dir, Some(fence), start)
}

fn quiesce_recovering_app(receipt: &SwitchReceipt) -> Result<()> {
    let mut paths = receipt
        .prior
        .as_ref()
        .map(|prior| desktop_executable_paths(prior, receipt.activation.app.as_deref()))
        .unwrap_or_default();
    paths.extend(desktop_executable_paths(
        &receipt.target,
        receipt.activation.app.as_deref(),
    ));
    paths.sort();
    paths.dedup();
    quiesce_app_processes(&paths)
}

/// What a promotion left behind, for the lines `promote` prints after everything
/// else so a `tail` of the install output still shows them.
#[derive(Debug)]
struct PromotedBuild {
    summary: String,
    replaced_app: bool,
    store: PathBuf,
    fenced: bool,
}

fn promote_from_installation(
    artifacts: PromotionArtifacts<'_>,
    candidate_binary: &Path,
    preview_only: bool,
    hold: bool,
) -> Result<Option<PromotedBuild>> {
    let lock = loopflow_execution::promotion_lock::acquire_exclusive()
        .context("acquire the exclusive promotion lock")?;
    let app = installed_app(artifacts.cli_target);
    let artifacts = include_installed_app(artifacts, &app);
    let root = loopflow_execution::installation::root()?;
    let mut prior = match loopflow_execution::installation::read_state(&root)? {
        loopflow_execution::installation::InstallationState::Settled(active) => Some(*active),
        loopflow_execution::installation::InstallationState::Switching(receipt) => {
            return Err(anyhow!(
                "install switch {} is unfinished. Recover that switch before starting a new promotion",
                receipt.id
            ))
        }
        loopflow_execution::installation::InstallationState::Legacy => None,
        state => return Err(anyhow!("unsupported installation state: {state:?}")),
    };
    if let Some(prior) = &prior {
        prior
            .selection
            .artifact_set
            .verify(&[loopflow_execution::installation::ArtifactRole::Cli])?;
        prior
            .published_fallback
            .verify(&[loopflow_execution::installation::ArtifactRole::Cli])?;
    }
    let store_path = loopflow_execution::store::production_database_path();
    let preview = read_binary_preview(candidate_binary)?;
    // Newcomers see only the outcome; a refusal lists its reasons below.
    if preview_only {
        render_human(&preview);
    }
    if let Some(prior) = &prior {
        if prior.selection.store != store_path {
            eprintln!(
                "Published installation would select database {} in place of {}. Tasks and history in the previous database remain there; they are not transferred. Retained installation: {}.",
                store_path.display(),
                prior.selection.store.display(),
                prior.selection.installation_id,
            );
        }
    }
    if let Verdict::Reject { reasons } = &preview.verdict {
        return Err(anyhow!(
            "promotion refused; every target is unchanged:\n  - {}",
            reasons.join("\n  - ")
        ));
    }
    // Validate the pair once before either preview or the already-installed path.
    // Preparation still validates the copied bytes before activation.
    match (artifacts.app_source, artifacts.app_target) {
        (Some(app), Some(_)) => {
            validate_staged_app_helper(app, &preview.candidate, &preview.verdict).with_context(|| {
                format!(
                    "{} and the CLI must update together; run `lf install` to acquire the complete signed build",
                    app.display()
                )
            })?;
        }
        (None, None) if artifacts.legacy_app_target.is_none() => {}
        _ => {
            return Err(anyhow!(
                "--app-source and --app-target must be supplied together; --legacy-app-target requires both"
            ));
        }
    }
    if preview_only {
        println!("  (preview only: no target changed)");
        return Ok(None);
    }
    if prior.is_none() && store_path.exists() {
        prior = Some(bootstrap_published_install(&root, &artifacts)?);
    }
    if let Some(prior) = &prior {
        if matches!(preview.verdict, Verdict::Promote)
            && active_install_matches_candidate(
                &root,
                prior,
                &artifacts,
                candidate_binary,
                &preview.candidate,
                &store_path,
            )?
        {
            // A matching executable can still be serving in normal mode.
            if hold {
                hold_installation(&store_path)?;
            }
            if let Some(app) = artifacts.app_target {
                converge_release_app(app);
            }
            println!(
                "{} is already installed (store {})",
                preview.candidate.display_version(),
                prior.selection.store.display()
            );
            return Ok(None);
        }
    }
    // Visibility before anything changes; the install proceeds either way.
    if let Compatibility::AheadPending {
        applied_frontier,
        latest_known,
        ..
    } = &preview.compatibility
    {
        println!("this install advances the store from {applied_frontier} to {latest_known}");
    }
    let switch_id = format!("switch-{}", Uuid::new_v4().simple());
    let prepared = prepare_artifacts(&artifacts, candidate_binary, &preview)?;
    let target_set = installation_artifact_set(
        &root,
        loopflow_execution::installation::InstallSource::Published,
        &preview.candidate,
        &prepared.cli_binary,
        artifacts.app_source,
    )?;
    let target = loopflow_execution::installation::InstallSelection {
        installation_id: format!("published-{}", Uuid::new_v4().simple()),
        source: loopflow_execution::installation::InstallSource::Published,
        artifact_set: target_set,
        store: store_path.clone(),
    };
    let mut switch = SwitchReceipt {
        schema_version: 1,
        id: switch_id,
        prior: prior.as_ref().map(|prior| prior.selection.clone()),
        published_fallback: prior.as_ref().map(|prior| prior.published_fallback.clone()),
        target_published_fallback: Some(target.artifact_set.clone()),
        phase: loopflow_execution::installation::SwitchPhase::Planned,
        recovery_owner: installation::RecoveryOwner::Coordinator,
        target_store_advance_started: false,
        target_store_advanced: false,
        active_selection_committed: false,
        coordinator: prior
            .as_ref()
            .map(|prior| &prior.selection)
            .unwrap_or(&target)
            .artifact_set
            .artifact(&loopflow_execution::installation::ArtifactRole::Cli)
            .expect("validated installation has a CLI")
            .clone(),
        candidate: target
            .artifact_set
            .artifact(&loopflow_execution::installation::ArtifactRole::Cli)
            .expect("validated published candidate has a CLI")
            .clone(),
        target,
        activation: artifacts.activation(),
        app_was_running: false,
        disposable_store_owned: false,
        server_fence: None,
    };
    // Probe live binaries before taking the server install lock.
    let live = crate::lf::commands::binaries::inventory()
        .inspect_err(|error| eprintln!("warning: could not list live lf processes ({error:#})"))
        .ok();
    let fence = plan_switch_fence(&mut switch, hold)?;
    let floor = switch
        .server_fence
        .as_ref()
        .and_then(|fence| fence.upgrade.target_reader_floor.as_deref());
    print!(
        "{}",
        crate::lf::commands::binaries::promotion_report(live.as_ref(), floor)
    );
    let in_place = artifacts.app_source.is_some() && artifacts.app_source == artifacts.app_target;
    let fence = advance_installation(&root, &mut switch, fence, in_place, &preview.verdict)?;
    activate_switch_targets(&root, &mut switch, prepared.staged_app.as_deref())?;
    finish_switch(
        &root,
        &mut switch,
        &lf_bin_dir(),
        fence,
        start_fenced_server,
    )?;
    drop(lock);
    Ok(Some(PromotedBuild {
        summary: format!(
            "promoted {}: {} -> {} (store {})",
            preview.candidate.display_version(),
            switch.activation.cli.display(),
            public_cli_target(&switch.candidate.path, &switch.activation).display(),
            store_path.display()
        ),
        replaced_app: switch.activation.app.is_some(),
        store: store_path,
        fenced: switch.server_fence.is_some(),
    }))
}

/// Find the installed bundle even when the next update names another destination.
fn installed_app(cli: &Path) -> PathBuf {
    if let Ok(cli) = fs::canonicalize(cli) {
        if let Some(app) = cli.ancestors().nth(3) {
            if app.file_name().is_some_and(|name| name == "Loopflow.app") {
                return app.to_path_buf();
            }
        }
    }
    std::env::var_os("LF_APPLICATIONS_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/Applications"))
        .join("Loopflow.app")
}

fn include_installed_app<'a>(
    mut artifacts: PromotionArtifacts<'a>,
    app: &'a Path,
) -> PromotionArtifacts<'a> {
    if artifacts.app_source.is_none() && artifacts.app_target.is_none() && app.exists() {
        artifacts.app_source = Some(app);
        artifacts.app_target = Some(app);
    }
    artifacts
}

fn refresh_after_promotion() -> Result<()> {
    let database = store::production_database_path();
    if let Some(socket) = listening_server(switch_home(&database)?)? {
        probe_promoted_server(&socket, None)?;
    }
    Ok(())
}

fn listening_server(home: &Path) -> Result<Option<PathBuf>> {
    use loopflow_execution::machine::{client::status_at, socket_path_at};

    let socket = socket_path_at(home)?;
    Ok(status_at(&socket)?.listening.then_some(socket))
}

fn start_fenced_server(receipt: &SwitchReceipt) -> Result<()> {
    let home = switch_home(&receipt.target.store)?;
    let socket = loopflow_execution::machine::socket_path_at(home)?;
    let expected = if receipt.activation.app.is_some() {
        receipt
            .target
            .artifact_set
            .lf_helper()
            .context("activated app has no pinned lf helper")?
    } else {
        &receipt.candidate
    };
    probe_promoted_server(&socket, Some(&expected.sha256))
}

fn probe_promoted_server(socket: &Path, expected_sha256: Option<&str>) -> Result<()> {
    let mut command = Command::new(installation::installed_cli()?);
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"LF_") {
            command.env_remove(key);
        }
    }
    let output = command.args(["install", "server"]).output()?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let ready = serde_json::from_slice(&output.stdout)
        .context("read readiness from the installed Loopflow CLI")?;
    verify_promoted_server(socket, &ready, expected_sha256)
}

fn verify_promoted_server(
    socket: &Path,
    ready: &loopflow_execution::machine::client::Status,
    expected_sha256: Option<&str>,
) -> Result<()> {
    use loopflow_execution::machine::client::{Connection, HANDSHAKE};

    let mut connection = Connection::open_at(socket)?;
    let sha256 = &connection.welcome().executable_sha256;
    anyhow::ensure!(
        ready.ready
            && ready.executable_sha256.as_deref() == Some(sha256)
            && expected_sha256.is_none_or(|expected| expected == sha256),
        "another Loopflow server build answered after startup"
    );
    connection.set_read_timeout(Some(HANDSHAKE))?;
    connection.query(crate::server::wire::Operation::Read(
        super::read::Read::ConfigCatalog {},
    ))?;
    Ok(())
}

fn promote(
    artifacts: PromotionArtifacts<'_>,
    sync_skills: bool,
    preview_only: bool,
    hold: bool,
) -> Result<()> {
    // An unrelated interrupted switch can advance a different candidate before
    // this one is validated. A held promotion requires a settled installation.
    if !hold {
        recover_switch(None)?;
    }
    let current = fs::canonicalize(std::env::current_exe()?)?;
    let app_target = artifacts.app_target;
    let promoted = promote_from_installation(artifacts, &current, preview_only, hold)?;
    if !preview_only && !promoted.as_ref().is_some_and(|build| build.fenced) {
        if let Err(error) = refresh_after_promotion() {
            eprintln!("warning: installed Loopflow server is unavailable ({error:#}); `lf server status` reports readiness");
        }
    }
    if sync_skills && !preview_only {
        if promoted.is_some() {
            if let Err(error) = crate::lf::commands::ops::run_sync_skills(true, false, false) {
                eprintln!("warning: binaries installed, but skill sync failed ({error:#})");
            }
        }
        install_link_receiver(app_target);
    }
    if let Some(promoted) = promoted {
        println!("{}", promoted.summary);
        crate::lf::commands::binaries::report_after_promote(promoted.replaced_app, &promoted.store);
    }
    Ok(())
}

/// Keep `loopflow:` links clickable without Desktop; failure leaves `lf open URL`.
fn install_link_receiver(desktop: Option<&Path>) {
    use loopflow_execution::work::link_receiver::{self, Receiver};
    let located = loopflow_execution::installation::account_home()
        .and_then(|home| Ok((home, loopflow_execution::os_process::resolve_lf_binary()?)));
    let (home, lf) = match located {
        Ok(located) => located,
        Err(error) => {
            eprintln!("warning: link receiver installation failed ({error:#}); `lf open URL` still opens links");
            return;
        }
    };
    match link_receiver::install(&home, &lf, desktop) {
        Ok(Receiver::Installed(path)) => {
            println!("loopflow: links open through {}", path.display());
        }
        Ok(Receiver::Desktop) => {}
        Ok(Receiver::Other(handler)) => println!(
            "loopflow: links stay with {handler}; `lf open URL` opens them from a terminal"
        ),
        Err(error) => eprintln!(
            "warning: link receiver installation failed ({error:#}); `lf open URL` still opens links"
        ),
    }
    if let Err(error) = link_receiver::install_herdr(&home, &lf) {
        eprintln!("warning: Herdr link handler installation failed ({error:#})");
    }
}

#[cfg(test)]
mod settle_tests {
    use super::settle_migration_backups;
    use crate::lf::commands::binaries::{BinaryInventory, RunningBinary, RunningLfProcess};
    use loopflow_model::id::LfProcessId;
    use std::path::PathBuf;

    fn inventory(binaries: Vec<RunningBinary>) -> BinaryInventory {
        BinaryInventory {
            selected: None,
            binaries,
        }
    }

    fn older_build() -> RunningBinary {
        RunningBinary {
            path: Some(PathBuf::from("/home/.lf/bin/lf-d49c57c")),
            version: Some("0.15.1".into()),
            selected: false,
            processes: vec![RunningLfProcess {
                id: LfProcessId::new(),
                pid: 1,
                label: "lf session serve".into(),
                started_at: 1,
            }],
        }
    }

    #[test]
    fn a_settled_install_keeps_its_clone_while_an_older_build_runs() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("loopflow.db");
        let clone = directory
            .path()
            .join("loopflow.db.backup-settings_authority-0123456789abcdef");
        std::fs::write(&store, b"store").unwrap();
        std::fs::write(&clone, b"generation").unwrap();

        settle_migration_backups(&store, Ok(inventory(vec![older_build()])));
        assert!(
            clone.exists(),
            "a running older build still reads this generation"
        );

        settle_migration_backups(&store, Err(anyhow::anyhow!("ps failed")));
        assert!(clone.exists(), "unknown processes keep the clone");

        settle_migration_backups(&store, Ok(inventory(Vec::new())));
        assert!(
            !clone.exists(),
            "nothing restores a clone no older build needs"
        );
    }
}

#[cfg(test)]
mod artifact_tests {
    use super::{
        activate_cli_targets, commit_app_bundle, commit_cli_symlink, converge_release_app,
        copy_tree, desktop_executable_paths, include_installed_app, prune_superseded_artifacts,
        stage_app_copy, stage_binary, tree_sha256, verify_cli_target, CandidateIdentity,
        PromotionArtifacts,
    };
    use loopflow_execution::installation::{
        active_install_from_switch, entry_gate_path, read_state, retained_published_sets,
        write_switch, ActivationTargets, ActiveInstall, ArtifactIdentity, ArtifactRole,
        ArtifactSet, InstallSelection, InstallSource, InstallationState, RecoveryOwner,
        SwitchPhase, SwitchReceipt,
    };
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn published_set(id: &str, paths: &[&Path]) -> ArtifactSet {
        ArtifactSet {
            id: id.to_string(),
            source: InstallSource::Published,
            source_revision: id.to_string(),
            source_identity: "release".to_string(),
            build_label: None,
            content_sha256: id.to_string(),
            artifacts: paths
                .iter()
                .map(|path| ArtifactIdentity {
                    role: ArtifactRole::Cli,
                    path: path.to_path_buf(),
                    sha256: String::new(),
                })
                .collect(),
        }
    }

    #[test]
    fn partial_promotion_keeps_the_installed_bundle() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("Loopflow.app");
        let cli = temp.path().join("lf");
        let partial = PromotionArtifacts {
            cli_target: &cli,
            app_source: None,
            app_target: None,
            legacy_app_target: None,
        };
        assert!(include_installed_app(partial, &app).app_source.is_none());
        let helper = app.join("Contents/MacOS/lf");
        fs::create_dir_all(helper.parent().unwrap()).unwrap();
        fs::write(&helper, "installed helper").unwrap();
        let paired = include_installed_app(partial, &app);
        assert_eq!(paired.app_source, Some(app.as_path()));
        assert_eq!(paired.app_target, Some(app.as_path()));
        std::os::unix::fs::symlink(&helper, &cli).unwrap();
        assert_eq!(super::installed_app(&cli), app.canonicalize().unwrap());
    }

    #[test]
    fn app_replacement_leaves_session_helpers_running() {
        let retained_app = Path::new("/retained/Loopflow.app/Contents/MacOS/Loopflow");
        let retained_helper = Path::new("/retained/Loopflow.app/Contents/MacOS/lf");
        let mut artifacts = published_set("prior", &[retained_app, retained_helper]);
        artifacts.artifacts[0].role = ArtifactRole::App;
        artifacts.artifacts[1].role = ArtifactRole::AppHelper("lf".into());
        let selection = InstallSelection {
            installation_id: "published-prior".into(),
            source: InstallSource::Published,
            artifact_set: artifacts,
            store: "/store/loopflow.db".into(),
        };

        assert!(desktop_executable_paths(&selection, None).is_empty());
        let paths =
            desktop_executable_paths(&selection, Some(Path::new("/Applications/Loopflow.app")));
        assert_eq!(
            paths,
            [
                Path::new("/Applications/Loopflow.app/Contents/MacOS/Loopflow"),
                retained_app,
            ]
        );
    }

    #[test]
    fn a_settled_install_keeps_only_what_it_can_select_or_is_running() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("install");
        let bin = home.path().join("bin");
        let artifacts = root.join("artifacts");
        fs::create_dir_all(&bin).unwrap();
        let binary = |label: &str, digit: char| {
            let path = bin.join(format!("{label}-{}", digit.to_string().repeat(64)));
            fs::write(&path, label).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).unwrap();
            path
        };
        let bundle = |label: &str, digit: char| {
            let path = artifacts.join(format!("{label}-{}", digit.to_string().repeat(64)));
            let helper = path.join("Loopflow.app/Contents/MacOS/lf");
            fs::create_dir_all(helper.parent().unwrap()).unwrap();
            fs::write(&helper, label).unwrap();
            (path, helper)
        };
        let (selected, previous, superseded) =
            (binary("lf", '1'), binary("lf", '2'), binary("lf", '3'));
        let daemon = binary("lfd", '4');
        let (selected_app, selected_helper) = bundle("published", '5');
        let (superseded_app, _) = bundle("development", '6');
        let running = bin.join(format!("lf-{}", "7".repeat(64)));
        fs::copy(std::env::current_exe().unwrap(), &running).unwrap();
        let mut process = std::process::Command::new(&running)
            .args([
                "--ignored",
                "--exact",
                "lf::commands::install::artifact_tests::artifact_keepalive",
                "--nocapture",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // Spawn acceptance alone does not prove the child is observable at its
        // new executable. Keep that exact executable running before pruning.
        assert!(BufReader::new(process.stdout.take().unwrap())
            .lines()
            .any(|line| line.unwrap() == "ready"));
        let unfinished = artifacts.join("published-partial");
        fs::create_dir_all(&unfinished).unwrap();

        let fallback = published_set("new", &[&selected, &selected_helper]);
        let prior = published_set("prior", &[&previous]);
        let active = ActiveInstall {
            schema_version: 1,
            selection: InstallSelection {
                installation_id: "published-new".to_string(),
                source: InstallSource::Published,
                artifact_set: fallback.clone(),
                store: home.path().join("loopflow.db"),
            },
            retained_published_sets: retained_published_sets(&fallback, Some(&prior)),
            published_fallback: fallback,
        };
        prune_superseded_artifacts(&root, &bin, &active);
        let survived = running.exists();
        process.kill().unwrap();
        process.wait().unwrap();

        assert!(selected.exists() && previous.exists() && selected_app.exists());
        assert!(survived, "a binary a live process executes was removed");
        assert!(unfinished.exists());
        assert!(!superseded.exists() && !daemon.exists() && !superseded_app.exists());
    }

    #[test]
    #[ignore = "entry point for the artifact-retention fixture"]
    fn artifact_keepalive() {
        // A copied system shell is killed by macOS under network isolation.
        println!("ready");
        std::io::stdin().read_line(&mut String::new()).unwrap();
    }

    #[test]
    fn a_reinstalled_fallback_is_retained_once() {
        let fallback = published_set("new", &[]);
        assert_eq!(
            retained_published_sets(&fallback, Some(&fallback)),
            [fallback]
        );
    }

    #[test]
    fn staging_is_content_addressed_and_rejects_replaced_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let candidate = directory.path().join("candidate");
        let store = directory.path().join("store");
        fs::write(&candidate, b"first").unwrap();
        fs::set_permissions(&candidate, fs::Permissions::from_mode(0o755)).unwrap();
        let staged = stage_binary(&candidate, &store).unwrap();
        assert_eq!(fs::read(&staged).unwrap(), b"first");

        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(&staged, b"replaced").unwrap();
        assert!(stage_binary(&candidate, &store)
            .unwrap_err()
            .to_string()
            .contains("content-addressed binary"));
    }

    #[test]
    fn staging_the_published_link_retains_independent_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let cli = directory.path().join("lf");
        let helper = directory.path().join("bundled-lf");
        fs::write(&helper, b"old build").unwrap();
        std::os::unix::fs::symlink("bundled-lf", &cli).unwrap();

        let retained = stage_binary(&cli, &directory.path().join("store")).unwrap();
        fs::remove_file(&helper).unwrap();
        assert_eq!(fs::read(&retained).unwrap(), b"old build");
    }

    #[test]
    fn entry_symlink_switches_to_the_complete_target() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        let target = directory.path().join("lf");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();
        commit_cli_symlink(&target, &first).unwrap();
        commit_cli_symlink(&target, &second).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second");
    }

    #[test]
    fn public_lf_is_the_apps_lf_when_the_install_includes_the_app() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("install");
        let cli = directory.path().join("bin/lf-selected");
        let app = directory.path().join("Applications/Loopflow.app");
        let public = directory.path().join(".local/bin/lf");
        fs::create_dir_all(cli.parent().unwrap()).unwrap();
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(&cli, b"selected").unwrap();
        fs::write(app.join("Contents/MacOS/lf"), b"app").unwrap();
        let mut activation = ActivationTargets {
            cli: public.clone(),
            daemon: None,
            app: Some(app.clone()),
            legacy_app: None,
        };

        activate_cli_targets(&root, &cli, &activation).unwrap();
        assert_eq!(
            fs::read_link(&public).unwrap(),
            app.join("Contents/MacOS/lf")
        );
        assert_eq!(
            fs::read(entry_gate_path(&root, &ArtifactRole::Cli).unwrap()).unwrap(),
            b"selected"
        );

        activation.app = None;
        assert!(verify_cli_target(&cli, &activation).is_err());
        activate_cli_targets(&root, &cli, &activation).unwrap();
        assert_eq!(fs::read_link(&public).unwrap(), cli);
        assert_eq!(fs::read(&public).unwrap(), b"selected");
    }

    pub(super) fn advancing_switch(
        target: InstallSelection,
        activation: ActivationTargets,
    ) -> SwitchReceipt {
        let set = target.artifact_set.clone();
        let candidate = set.artifact(&ArtifactRole::Cli).unwrap().clone();
        SwitchReceipt {
            schema_version: 1,
            id: "switch-fixture".into(),
            prior: None,
            target,
            published_fallback: None,
            target_published_fallback: Some(set),
            phase: SwitchPhase::Advancing,
            recovery_owner: RecoveryOwner::Candidate,
            target_store_advance_started: true,
            target_store_advanced: true,
            active_selection_committed: false,
            coordinator: candidate.clone(),
            candidate,
            activation,
            app_was_running: false,
            disposable_store_owned: false,
            server_fence: None,
        }
    }

    #[test]
    fn recovery_checks_the_legacy_candidates_frontier_after_store_advance_starts() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let cli = home.join("candidate");
        let delegated = home.join("delegated");
        let candidate = CandidateIdentity::current();
        let mut preview = serde_json::json!({
            "candidate": candidate,
            "compatibility": {"kind": "current", "frontier": candidate.latest_known_migration},
            "verdict": {"kind": "promote"},
        });
        for frontier in [candidate.latest_known_migration.as_str(), "newer_migration"] {
            preview["compatibility"]["frontier"] = serde_json::json!(frontier);
            fs::write(
                &cli,
                format!(
                    "#!/bin/sh\ncase \"$2\" in\npreflight) echo '{preview}' ;;\nrecover-switch) touch '{}' ;;\nesac\n",
                    delegated.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
            let artifact_set = super::installation_artifact_set(
                &home,
                InstallSource::Published,
                &candidate,
                &cli,
                None,
            )
            .unwrap();
            let mut receipt = advancing_switch(
                InstallSelection {
                    installation_id: "published-fixture".into(),
                    source: InstallSource::Published,
                    artifact_set,
                    store: home.join("loopflow.db"),
                },
                ActivationTargets {
                    cli: home.join("lf"),
                    daemon: None,
                    app: None,
                    legacy_app: None,
                },
            );
            if frontier != candidate.latest_known_migration {
                let error = super::delegate_switch_recovery(&receipt).unwrap_err();
                assert!(format!("{error:#}").contains("store is at newer_migration"));
                assert!(!delegated.exists());

                receipt.target_store_advance_started = false;
                receipt.target_store_advanced = false;
                receipt.recovery_owner = RecoveryOwner::Coordinator;
                receipt.phase = SwitchPhase::Planned;
            }
            super::delegate_switch_recovery(&receipt).unwrap();
            assert!(delegated.exists());
            fs::remove_file(&delegated).unwrap();
        }
    }

    #[test]
    fn interrupted_switch_uses_the_receipts_bundle_targets_through_settlement() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_APPLICATIONS_DIR"]);
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().canonicalize().unwrap();
        let root = home.join("install");
        let source = home.join("source/Loopflow.app");
        let app = home.join("Custom Tools/Loopflow.app");
        let legacy = app.with_file_name("Concerto.app");
        // Recovery honors the receipt even if the next request supplies a new target.
        std::env::set_var("LF_APPLICATIONS_DIR", directory.path().join("Other Tools"));
        let public = directory.path().join("bin/lf");
        let candidate = CandidateIdentity::current();
        let preview = serde_json::json!({
            "candidate": candidate,
            "compatibility": {"kind": "current", "frontier": candidate.latest_known_migration},
            "verdict": {"kind": "promote"},
        });
        fs::create_dir_all(source.join("Contents/MacOS")).unwrap();
        let helper = source.join("Contents/MacOS/lf");
        let program = directory.path().join("candidate.c");
        let json = serde_json::to_string(&preview.to_string()).unwrap();
        fs::write(
            &program,
            format!("#include <stdio.h>\nint main(void) {{ puts({json}); return 0; }}\n"),
        )
        .unwrap();
        let output = std::process::Command::new("cc")
            .arg(&program)
            .arg("-o")
            .arg(&helper)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        fs::write(source.join("Contents/MacOS/Loopflow"), "new Desktop").unwrap();
        let cli = stage_binary(&helper, &directory.path().join("retained")).unwrap();
        let set = super::installation_artifact_set(
            &root,
            InstallSource::Published,
            &candidate,
            &cli,
            Some(&source),
        )
        .unwrap();
        let target = InstallSelection {
            installation_id: "published-fixture".into(),
            source: InstallSource::Published,
            artifact_set: set.clone(),
            store: home.join("loopflow.db"),
        };
        let mut receipt = advancing_switch(
            target,
            ActivationTargets {
                cli: public.clone(),
                daemon: None,
                app: Some(app.clone()),
                legacy_app: Some(legacy.clone()),
            },
        );
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(app.join("Contents/MacOS/lf"), "old helper").unwrap();
        fs::write(app.join("Contents/MacOS/Loopflow"), "old Desktop").unwrap();
        commit_cli_symlink(&public, &cli).unwrap();
        // The store advanced, but the bundle and public link still name old files.
        // Recovery and its retry both use the complete receipt-pinned artifact set.
        for _ in 0..2 {
            super::recover_switch_targets(&root, &mut receipt, &candidate).unwrap();
            assert_eq!(
                fs::read_link(&public).unwrap(),
                app.join("Contents/MacOS/lf")
            );
            assert_eq!(
                fs::read_to_string(app.join("Contents/MacOS/Loopflow")).unwrap(),
                "new Desktop"
            );
            assert_eq!(
                fs::read(entry_gate_path(&root, &ArtifactRole::Cli).unwrap()).unwrap(),
                fs::read(&cli).unwrap()
            );
            super::verify_selected_app_bundle(&app, &set).unwrap();
        }

        // Simulate a stop after the final phase was written but before cleanup.
        let scratch = super::install_scratch(&app);
        fs::create_dir(&legacy).unwrap();
        fs::create_dir_all(scratch.join("superseded.switch-old/Contents")).unwrap();
        receipt.phase = SwitchPhase::Settled;
        receipt.active_selection_committed = true;
        receipt.published_fallback = Some(set.clone());
        write_switch(&root, &receipt).unwrap();
        let active = active_install_from_switch(&receipt);
        super::commit_installation_switch(&root, &mut receipt).unwrap();

        assert_eq!(
            read_state(&root).unwrap(),
            InstallationState::Settled(Box::new(active))
        );
        assert!(!legacy.exists());
        assert!(!scratch.exists());
        super::verify_selected_app_bundle(&app, &set).unwrap();
    }

    #[test]
    fn app_tree_copy_preserves_content_and_modes() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        let target = directory.path().join("target");
        fs::create_dir(&source).unwrap();
        let executable = source.join("helper");
        fs::write(&executable, b"helper").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        copy_tree(&source, &target).unwrap();
        assert_eq!(tree_sha256(&source).unwrap(), tree_sha256(&target).unwrap());
        assert_eq!(
            fs::metadata(target.join("helper"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
    }

    #[test]
    fn repeated_installs_leave_one_bundle_in_the_applications_folder() {
        let directory = tempfile::tempdir().unwrap();
        let applications = directory.path().join("Applications");
        let target = applications.join("Loopflow.app");
        // Earlier lf staged beside the target and retired flat entries inside
        // `.Loopflow.app.noindex/`; both are cleaned up alongside the nested layout.
        let orphan = applications.join(".Loopflow.app.superseded.4242-old");
        fs::create_dir_all(orphan.join("Contents")).unwrap();
        let legacy_flat = applications.join(".Loopflow.app.noindex/superseded.switch-legacy");
        fs::create_dir_all(legacy_flat.join("Contents")).unwrap();
        fs::create_dir(applications.join(".Loopflow.app.noindex/empty-slot")).unwrap();
        // A link in scratch never makes another directory's bundle disposable.
        let outside = directory.path().join("other/Loopflow.app");
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(
            outside.parent().unwrap(),
            applications.join(".Loopflow.app.noindex/linked-slot"),
        )
        .unwrap();
        for version in ["1", "2"] {
            let source = directory.path().join(version).join("Loopflow.app");
            fs::create_dir_all(source.join("Contents")).unwrap();
            fs::write(source.join("Contents/Info.plist"), version).unwrap();
            // An interrupted promotion leaves its staged copy behind.
            stage_app_copy(&source, &target).unwrap();
            let staged = stage_app_copy(&source, &target).unwrap();
            commit_app_bundle(&staged, &target).unwrap();
            converge_release_app(&target);
        }
        let names: Vec<_> = fs::read_dir(&applications)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["Loopflow.app"]);
        assert!(outside.is_dir());
        assert_eq!(
            fs::read_to_string(target.join("Contents/Info.plist")).unwrap(),
            "2"
        );
    }
}
