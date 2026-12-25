//! Machine-local repository membership. Reading never registers Work or starts Sessions.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use loopflow_model::durable::RepositoryId;
use loopflow_storage::sqlite::SqliteStore;
use serde::{Deserialize, Serialize};

use crate::git::worktree_root;
use crate::git::worktrees::main_repo_root;
use crate::repository::{location, CanonicalRepo};

#[derive(schemars::JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortfolioMode {
    Folder,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PortfolioRepo {
    pub path: String,
    pub explicitly_added: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Portfolio {
    pub configured: bool,
    pub mode: PortfolioMode,
    pub root: String,
    pub repos: Vec<PortfolioRepo>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub error: Option<String>,
}

#[derive(schemars::JsonSchema, Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    mode: PortfolioMode,
    paths: BTreeSet<PathBuf>,
}

/// Folder discovery registers authored Waves. In manual mode, unlisted
/// checkouts are outside this Machine's portfolio.
/// Served as the `portfolio.set` write's `change`, tagged by `action`.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum PortfolioCommand {
    /// Discover immediate main checkouts in a folder (defaults to the saved folder)
    Folder {
        #[serde(deserialize_with = "Option::deserialize")]
        path: Option<PathBuf>,
    },
    /// Use only explicitly selected repositories
    Manual,
    /// Add repositories to the saved selection
    Add { paths: Vec<PathBuf> },
    /// Drop explicit membership and forget a missing checkout on this Machine
    Remove { path: PathBuf },
    /// Reconnect retained Work to a checkout on this Machine
    Relocate {
        repository: RepositoryId,
        path: PathBuf,
    },
}

fn absolute(path: &Path, directory: &Path) -> Result<PathBuf> {
    let path = if let Ok(rest) = path.strip_prefix("~") {
        dirs::home_dir()
            .context("Home directory unavailable")?
            .join(rest)
    } else if path.is_absolute() {
        path.to_path_buf()
    } else {
        directory.join(path)
    };
    Ok(path.canonicalize().unwrap_or(path))
}

fn main_repository(path: &Path, directory: &Path) -> Result<PathBuf> {
    let path = absolute(path, directory)?;
    if worktree_root(&path)?.canonicalize()? != path {
        bail!("{} is not a repository root", path.display());
    }
    let main = main_repo_root(&path)?.canonicalize()?;
    if worktree_root(&main)?.canonicalize()? != main {
        bail!("{} has no main checkout", path.display());
    }
    Ok(main)
}

fn selection(config: &serde_yaml_ng::Value) -> Result<Option<Selection>> {
    config
        .get("portfolio")
        .cloned()
        .map(serde_yaml_ng::from_value)
        .transpose()
        .context("Invalid portfolio configuration")
}

/// Manual membership is independent of discovery. A failed config read
/// gives no evidence for setting a registration aside.
pub(crate) fn manual_paths(home: &Path) -> Option<BTreeSet<PathBuf>> {
    let config = crate::config::files::read(&home.join("config.yaml")).ok()?;
    let Selection {
        mode: PortfolioMode::Manual,
        mut paths,
    } = selection(&config).ok()??
    else {
        return None;
    };
    let resolved = paths
        .iter()
        .filter_map(|path| crate::observe::try_canonicalize(path).ok().flatten())
        .collect::<Vec<_>>();
    paths.extend(resolved);
    Some(paths)
}

fn reading(config: &serde_yaml_ng::Value, directory: &Path) -> Result<Portfolio> {
    let selected = selection(config)?;
    let root: PathBuf = config
        .get("repo_root")
        .cloned()
        .map(serde_yaml_ng::from_value)
        .transpose()?
        .unwrap_or(
            dirs::home_dir()
                .context("Home directory unavailable")?
                .join("src"),
        );
    let root = absolute(&root, directory)?;
    let mode = selected.as_ref().map_or(PortfolioMode::Folder, |s| s.mode);
    let mut result = Portfolio {
        configured: selected.is_some(),
        mode,
        root: root.to_string_lossy().into_owned(),
        repos: vec![],
        error: None,
    };
    if let Some(selected) = selected {
        for path in selected.paths {
            let (path, error) = match main_repository(&path, directory) {
                Ok(main) => (main, None),
                Err(error) => (absolute(&path, directory)?, Some(error.to_string())),
            };
            result.repos.push(PortfolioRepo {
                path: path.to_string_lossy().into_owned(),
                explicitly_added: true,
                error,
            });
        }
    }
    if mode == PortfolioMode::Folder {
        match crate::observe::read_dir(&root) {
            Ok(entries) => {
                for path in entries {
                    if let Some(repo) = discovered_repo(path, directory)? {
                        result.repos.push(repo);
                    }
                }
            }
            Err(error) => result.error = Some(format!("Read {}: {error}", root.display())),
        }
    }
    // Stable sort keeps the explicit row when discovery finds the same checkout.
    result.repos.sort_by(|a, b| a.path.cmp(&b.path));
    result.repos.dedup_by(|a, b| a.path == b.path);
    Ok(result)
}

fn discovered_repo(path: PathBuf, directory: &Path) -> Result<Option<PortfolioRepo>> {
    if path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('.'))
    {
        return Ok(None);
    }
    let checkout = match crate::observe::try_exists(&path.join(".git")) {
        Ok(false) => return Ok(None),
        Ok(true) => main_repository(&path, directory),
        Err(error) => Err(error.into()),
    };
    let (path, error) = match checkout {
        Ok(main) if path.canonicalize()? == main => (main, None),
        Ok(_) => return Ok(None), // Linked worktrees join only by explicit selection.
        Err(error) => (path, Some(error.to_string())),
    };
    Ok(Some(PortfolioRepo {
        path: path.to_string_lossy().into_owned(),
        explicitly_added: false,
        error,
    }))
}

pub fn read_in(directory: &Path) -> Result<Portfolio> {
    reading(
        &crate::config::files::read(&crate::store::lf_home_dir().join("config.yaml"))?,
        directory,
    )
}

pub fn change(command: &PortfolioCommand, directory: &Path) -> Result<Portfolio> {
    let store = crate::runtime::block_on(crate::ops::planning_sync::planning_store())?;
    change_at(
        &store.sqlite,
        &crate::store::lf_home_dir(),
        command,
        directory,
    )
}

fn reconnect(
    store: &SqliteStore,
    path: &Path,
    repository: Option<&RepositoryId>,
) -> Result<Option<PathBuf>> {
    let repo = CanonicalRepo::from_canonical_path(path.to_owned());
    let result = location::reconcile(store, &repo, None, repository)?;
    location::export_settings(store, path, &result.id);
    Ok(result.moved_from)
}

fn import_waves(store: &SqliteStore, repo: &str) {
    if let Err(error) = crate::work::wave::bootstrap::register_authored_waves(store, repo) {
        tracing::warn!(%repo, %error, "authored Waves were not registered");
    }
}

/// Explicit paths join even without Waves. Discovery leaves registration to Wave import.
pub(crate) fn register_joined(config: &serde_yaml_ng::Value, directory: &Path) -> Result<()> {
    let portfolio = reading(config, directory)?;
    if portfolio.repos.iter().all(|repo| repo.error.is_some()) {
        return Ok(());
    }
    let store = crate::runtime::block_on(crate::ops::planning_sync::planning_store())?;
    register_checkouts(&store.sqlite, &portfolio, &BTreeSet::new())
}

fn register_checkouts(
    store: &SqliteStore,
    portfolio: &Portfolio,
    joined: &BTreeSet<PathBuf>,
) -> Result<()> {
    for repo in portfolio.repos.iter().filter(|repo| repo.error.is_none()) {
        let path = Path::new(&repo.path);
        if repo.explicitly_added && !joined.contains(path) {
            reconnect(store, path, None)?;
        }
        import_waves(store, &repo.path);
    }
    Ok(())
}

fn membership_path(path: &Path, directory: &Path) -> Result<PathBuf> {
    main_repository(path, directory).or_else(|_| absolute(path, directory))
}

impl Selection {
    fn remove(&mut self, paths: &BTreeSet<PathBuf>, directory: &Path) -> bool {
        if paths.is_empty() {
            return false;
        }
        let before = self.paths.len();
        self.paths.retain(|saved| {
            !paths.contains(saved)
                && !membership_path(saved, directory).is_ok_and(|path| paths.contains(&path))
        });
        self.paths.len() != before
    }
}

fn change_at(
    store: &SqliteStore,
    home: &Path,
    command: &PortfolioCommand,
    directory: &Path,
) -> Result<Portfolio> {
    let file = home.join("config.yaml");
    // Repair Git outside the config lock. A refused copy must never enter
    // the list, or block every subsequent scan.
    let (paths, repository) = match command {
        PortfolioCommand::Add { paths } => (paths.as_slice(), None),
        PortfolioCommand::Relocate { repository, path } => {
            (std::slice::from_ref(path), Some(repository))
        }
        _ => (&[][..], None),
    };
    let joined = paths
        .iter()
        .map(|path| main_repository(path, directory))
        .collect::<Result<BTreeSet<_>>>()?;
    let mut previous = BTreeSet::new();
    for path in &joined {
        previous.extend(reconnect(store, path, repository)?);
    }

    let config = crate::config::files::update(&file, |config| {
        let configured = selection(config)?;
        let keep_unconfigured = configured.is_none()
            && matches!(
                command,
                PortfolioCommand::Relocate { .. } | PortfolioCommand::Remove { .. }
            );
        let mut selected = configured.unwrap_or(Selection {
            mode: PortfolioMode::Folder,
            paths: BTreeSet::new(),
        });
        match command {
            PortfolioCommand::Folder { path } => {
                if let Some(path) = path {
                    config["repo_root"] = serde_yaml_ng::to_value(absolute(path, directory)?)?;
                }
                selected.mode = PortfolioMode::Folder;
            }
            PortfolioCommand::Manual => selected.mode = PortfolioMode::Manual,
            PortfolioCommand::Add { .. } | PortfolioCommand::Relocate { .. } => {
                let explicit = selected.remove(&previous, directory);
                if repository.is_none() || explicit || selected.mode == PortfolioMode::Manual {
                    selected.paths.extend(joined.iter().cloned());
                }
            }
            PortfolioCommand::Remove { path } => {
                let path = membership_path(path, directory)?;
                let explicit = selected.remove(&BTreeSet::from([path.clone()]), directory);
                if crate::observe::try_canonicalize(&path)?.is_none() {
                    if !store.remove_registration(&path.to_string_lossy())? && !explicit {
                        bail!(
                            "No checkout registered at {} on this Machine.",
                            path.display()
                        );
                    }
                } else if !explicit {
                    bail!("Cannot remove {} while it is shown through folder mode; switch to a manual list first.", path.display());
                }
            }
        }
        if !keep_unconfigured {
            config["portfolio"] = serde_yaml_ng::to_value(selected)?;
        }
        Ok(config.clone())
    })?;
    let portfolio = reading(&config, directory)?;
    match command {
        PortfolioCommand::Remove { .. } => {}
        PortfolioCommand::Relocate { .. } => {
            for path in joined {
                import_waves(store, &path.to_string_lossy());
            }
        }
        _ => register_checkouts(store, &portfolio, &joined)?,
    }
    Ok(portfolio)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::{change_at, reading, Portfolio, PortfolioCommand, PortfolioMode};

    fn git(path: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn repo(path: &Path) -> PathBuf {
        fs::create_dir_all(path).unwrap();
        git(path, &["init", "-q"]);
        git(
            path,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "commit",
                "--allow-empty",
                "-qm",
                "fixture",
            ],
        );
        path.canonicalize().unwrap()
    }

    #[test]
    fn portfolio_modes_share_root_and_preserve_manual_membership() {
        let fixture = tempfile::tempdir().unwrap();
        let store =
            crate::store::opening::open_ephemeral(&fixture.path().join("state.db")).unwrap();
        let home = fixture.path().join("home");
        let root = fixture.path().join("src");
        let first = repo(&root.join("first"));
        let second = repo(&root.join("second"));
        let nested = repo(&root.join("group/nested"));
        let outside = repo(&fixture.path().join("elsewhere/repo"));
        let linked = root.join("linked");
        git(
            &first,
            &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
        );
        let alias = fixture.path().join("alias");
        std::os::unix::fs::symlink(&first, &alias).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("config.yaml"), "agent: codex\n").unwrap();
        let folder = change_at(
            &store,
            &home,
            &PortfolioCommand::Folder {
                path: Some(root.clone()),
            },
            &home,
        )
        .unwrap();
        assert_eq!(
            folder
                .repos
                .iter()
                .map(|r| PathBuf::from(&r.path))
                .collect::<Vec<_>>(),
            [first.clone(), second]
        );
        let added = change_at(
            &store,
            &home,
            &PortfolioCommand::Add {
                paths: vec![
                    first.clone(),
                    linked,
                    alias,
                    nested.clone(),
                    outside.clone(),
                ],
            },
            &home,
        )
        .unwrap();
        assert_eq!(added.repos.len(), 4);
        assert!(
            added
                .repos
                .iter()
                .find(|r| Path::new(&r.path) == first)
                .unwrap()
                .explicitly_added
        );
        let manual = change_at(&store, &home, &PortfolioCommand::Manual, &home).unwrap();
        assert_eq!(manual.repos.len(), 3);
        assert!(manual.repos.iter().any(|r| Path::new(&r.path) == nested));
        let changed = change_at(
            &store,
            &home,
            &PortfolioCommand::Folder {
                path: Some(fixture.path().join("elsewhere")),
            },
            &home,
        )
        .unwrap();
        assert_eq!(changed.repos.len(), 3);
        assert_eq!(
            change_at(&store, &home, &PortfolioCommand::Manual, &home)
                .unwrap()
                .repos
                .len(),
            3
        );
        fs::remove_dir_all(&outside).unwrap();
        let unavailable = reading(
            &crate::config::files::read(&home.join("config.yaml")).unwrap(),
            &home,
        )
        .unwrap();
        assert!(unavailable.repos.iter().all(|r| r.explicitly_added));
        assert!(unavailable
            .repos
            .iter()
            .find(|r| Path::new(&r.path) == outside)
            .unwrap()
            .error
            .is_some());
        assert_eq!(
            change_at(
                &store,
                &home,
                &PortfolioCommand::Remove { path: outside },
                &home
            )
            .unwrap()
            .repos
            .len(),
            2
        );
        change_at(
            &store,
            &home,
            &PortfolioCommand::Folder { path: Some(root) },
            &home,
        )
        .unwrap();
        let removed = change_at(
            &store,
            &home,
            &PortfolioCommand::Remove {
                path: first.clone(),
            },
            &home,
        )
        .unwrap();
        assert!(
            !removed
                .repos
                .iter()
                .find(|r| Path::new(&r.path) == first)
                .unwrap()
                .explicitly_added
        );
        assert!(first.exists());
        assert_eq!(
            crate::config::files::read(&home.join("config.yaml")).unwrap()["agent"],
            "codex"
        );
    }

    #[test]
    fn missing_discovery_folder_preserves_explicit_selection() {
        let fixture = tempfile::tempdir().unwrap();
        let store =
            crate::store::opening::open_ephemeral(&fixture.path().join("state.db")).unwrap();
        let home = fixture.path().join("home");
        let missing = fixture.path().join("missing");
        let empty = reading(
            &crate::config::files::read(&home.join("config.yaml")).unwrap(),
            &home,
        )
        .unwrap();
        assert!(!empty.configured);
        assert_eq!(empty.mode, PortfolioMode::Folder);
        assert!(!home.exists());
        let outside = repo(&fixture.path().join("outside"));
        change_at(
            &store,
            &home,
            &PortfolioCommand::Add {
                paths: vec![outside.clone()],
            },
            &home,
        )
        .unwrap();
        let broken_folder = change_at(
            &store,
            &home,
            &PortfolioCommand::Folder {
                path: Some(missing),
            },
            &home,
        )
        .unwrap();
        assert!(broken_folder.error.is_some());
        assert_eq!(broken_folder.repos.len(), 1);
        assert_eq!(Path::new(&broken_folder.repos[0].path), outside);
    }

    #[test]
    fn add_and_relocate_follow_the_same_work_and_replace_manual_paths() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.join("state.db")).unwrap();
        let change = |command| change_at(&store, &home, &command, &home);
        let add = |path: &Path| {
            change(PortfolioCommand::Add {
                paths: vec![path.to_owned()],
            })
        };
        let first = repo(&home.join("first"));
        change(PortfolioCommand::Manual).unwrap();
        add(&first).unwrap();
        let id = store
            .repository_id(first.to_str().unwrap())
            .unwrap()
            .unwrap();
        let second = home.join("second");
        fs::rename(&first, &second).unwrap();
        let moved = add(&second).unwrap();
        assert_eq!(moved.repos.len(), 1);
        assert_eq!(Path::new(&moved.repos[0].path), second);
        assert_eq!(
            store.repository_path(&id).unwrap().unwrap(),
            moved.repos[0].path
        );

        let third = home.join("third");
        fs::rename(&second, &third).unwrap();
        let locate = || {
            change(PortfolioCommand::Relocate {
                repository: id.clone(),
                path: third.clone(),
            })
        };
        let moved = locate().unwrap();
        assert_eq!(moved.repos.len(), 1);
        assert_eq!(Path::new(&moved.repos[0].path), third);
        assert!(moved.repos[0].error.is_none());
        assert_eq!(
            store.repository_path(&id).unwrap().unwrap(),
            moved.repos[0].path
        );

        fs::rename(&third, &first).unwrap();
        let removed = change(PortfolioCommand::Remove {
            path: third.clone(),
        })
        .unwrap();
        assert!(removed.repos.is_empty());
        assert!(store.repository_plan_facts().unwrap()[0]
            .removed_at
            .is_some());
        fs::rename(&first, &third).unwrap();
        assert_eq!(locate().unwrap().repos.len(), 1);
        assert!(store.repository_plan_facts().unwrap()[0]
            .removed_at
            .is_none());
    }

    #[test]
    fn a_live_source_refuses_both_a_copied_locator_and_an_explicit_move() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.join("state.db")).unwrap();
        let change = |command| change_at(&store, &home, &command, &home);
        let source = repo(&home.join("source"));
        let copy = repo(&home.join("copy"));
        change(PortfolioCommand::Add {
            paths: vec![source.clone()],
        })
        .unwrap();
        let id = store
            .repository_id(source.to_str().unwrap())
            .unwrap()
            .unwrap();
        let locator = Path::new(".git/loopflow")
            .join(store.saved_local_machine().unwrap().id.as_str())
            .join("loopflow-repository");
        fs::create_dir_all(copy.join(locator.parent().unwrap())).unwrap();
        fs::copy(source.join(&locator), copy.join(&locator)).unwrap();
        let config = home.join("config.yaml");
        let before = fs::read(&config).unwrap();
        for command in [
            PortfolioCommand::Add {
                paths: vec![copy.clone()],
            },
            PortfolioCommand::Relocate {
                repository: id.clone(),
                path: copy.clone(),
            },
        ] {
            let error = change(command).unwrap_err().to_string();
            assert!(error.contains("a copy cannot replace"), "{error}");
            assert_eq!(fs::read(&config).unwrap(), before);
            assert_eq!(
                store.repository_path(&id).unwrap().unwrap(),
                source.to_str().unwrap()
            );
        }
    }

    #[test]
    fn locate_rejects_an_unknown_id_or_a_checkout_with_its_own_work() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.join("state.db")).unwrap();
        let first = repo(&home.join("first"));
        let second = repo(&home.join("second"));
        let locate = |repository| {
            let command = PortfolioCommand::Relocate {
                repository,
                path: second.clone(),
            };
            change_at(&store, &home, &command, &home)
                .unwrap_err()
                .to_string()
        };
        let error = locate(loopflow_model::durable::RepositoryId::new());
        assert!(error.contains("no retained local Work"), "{error}");

        let register = |path: &Path| {
            crate::repository::location::ensure_repository(&store, path.to_str().unwrap()).unwrap()
        };
        let id = register(&first);
        let other = register(&second);
        fs::remove_dir_all(&first).unwrap();
        let error = locate(id.clone());
        assert!(
            error.contains(&format!("already retains {other}")),
            "{error}"
        );
        assert_eq!(
            store.repository_path(&id).unwrap().unwrap(),
            first.to_str().unwrap()
        );
        assert!(!home.join("config.yaml").exists());
    }

    #[test]
    fn forgetting_and_relocating_do_not_configure_folder_discovery() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.join("state.db")).unwrap();
        let change = |command| change_at(&store, &home, &command, &home);
        fs::write(
            home.join("config.yaml"),
            format!("repo_root: {}\n", home.display()),
        )
        .unwrap();
        let first = repo(&home.join("first"));
        let id = crate::repository::location::ensure_repository(&store, first.to_str().unwrap())
            .unwrap();
        let remove = || {
            change(PortfolioCommand::Remove {
                path: first.clone(),
            })
        };
        assert!(remove().unwrap_err().to_string().contains("manual list"));
        let second = home.join("second");
        fs::rename(&first, &second).unwrap();
        assert!(!remove().unwrap().configured);
        assert!(!remove().unwrap().configured);
        assert!(store.repository_plan_facts().unwrap()[0]
            .removed_at
            .is_some());
        let restored = change(PortfolioCommand::Relocate {
            repository: id.clone(),
            path: second.clone(),
        })
        .unwrap();
        assert!(!restored.configured);
        assert_eq!(
            store.repository_path(&id).unwrap().unwrap(),
            second.to_str().unwrap()
        );
        assert!(store.repository_plan_facts().unwrap()[0]
            .removed_at
            .is_none());
    }

    #[test]
    fn portfolio_dto_matches_shared_fixture() {
        let value: serde_json::Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/dto/portfolio.json"))
                .unwrap();
        let portfolio: Portfolio = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(portfolio).unwrap(), value);
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove("error");
        assert!(serde_json::from_value::<Portfolio>(missing).is_err());
        for key in ["error", "explicitly_added"] {
            let mut missing = value.clone();
            missing["repos"][0].as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<Portfolio>(missing).is_err());
        }
        assert!(serde_json::from_str::<PortfolioCommand>(r#"{"action":"folder"}"#).is_err());
        assert!(
            serde_json::from_str::<PortfolioCommand>(r#"{"action":"folder","path":null}"#).is_ok()
        );
    }
}
