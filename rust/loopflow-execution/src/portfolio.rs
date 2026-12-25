//! Machine-local repository membership. Reading never registers Work or starts Sessions.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::git::worktree_root;
use crate::git::worktrees::main_repo_root;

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
    /// Remove explicit membership, preserving files and open workspaces
    Remove { path: PathBuf },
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
    let config = save(&crate::store::lf_home_dir(), command, directory)?;
    if matches!(command, PortfolioCommand::Remove { .. }) {
        return reading(&config, directory);
    }
    register_joined(&config, directory)
}

/// Explicit paths join even without Waves. Discovery leaves registration to Wave import.
pub(crate) fn register_joined(
    config: &serde_yaml_ng::Value,
    directory: &Path,
) -> Result<Portfolio> {
    let portfolio = reading(config, directory)?;
    let mut repos = portfolio
        .repos
        .iter()
        .filter(|repo| repo.error.is_none())
        .peekable();
    if repos.peek().is_none() {
        return Ok(portfolio);
    }
    let store = crate::runtime::block_on(crate::ops::planning_sync::planning_store())?;
    for repo in repos {
        if repo.explicitly_added {
            crate::repository::location::ensure_repository(&store.sqlite, &repo.path)?;
        }
        if let Err(error) =
            crate::work::wave::bootstrap::register_authored_waves(&store.sqlite, &repo.path)
        {
            tracing::warn!(repo = %repo.path, %error, "authored Waves were not registered");
        }
    }
    Ok(portfolio)
}

#[cfg(test)]
fn change_at(home: &Path, command: &PortfolioCommand, directory: &Path) -> Result<Portfolio> {
    reading(&save(home, command, directory)?, directory)
}

fn save(home: &Path, command: &PortfolioCommand, directory: &Path) -> Result<serde_yaml_ng::Value> {
    crate::config::files::update(&home.join("config.yaml"), |config| {
        change_config(config, command, directory)?;
        Ok(config.clone())
    })
}

fn change_config(
    config: &mut serde_yaml_ng::Value,
    command: &PortfolioCommand,
    directory: &Path,
) -> Result<()> {
    let mut selected = selection(config)?.unwrap_or(Selection {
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
        PortfolioCommand::Add { paths } => {
            for path in paths {
                selected.paths.insert(main_repository(path, directory)?);
            }
        }
        PortfolioCommand::Remove { path } => {
            let resolved = |path: &Path| {
                main_repository(path, directory).or_else(|_| absolute(path, directory))
            };
            let removed = resolved(path)?;
            selected
                .paths
                .retain(|saved| resolved(saved).as_ref().ok() != Some(&removed));
        }
    }
    config["portfolio"] = serde_yaml_ng::to_value(selected)?;
    Ok(())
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
        let manual = change_at(&home, &PortfolioCommand::Manual, &home).unwrap();
        assert_eq!(manual.repos.len(), 3);
        assert!(manual.repos.iter().any(|r| Path::new(&r.path) == nested));
        let changed = change_at(
            &home,
            &PortfolioCommand::Folder {
                path: Some(fixture.path().join("elsewhere")),
            },
            &home,
        )
        .unwrap();
        assert_eq!(changed.repos.len(), 3);
        assert_eq!(
            change_at(&home, &PortfolioCommand::Manual, &home)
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
            change_at(&home, &PortfolioCommand::Remove { path: outside }, &home)
                .unwrap()
                .repos
                .len(),
            2
        );
        change_at(&home, &PortfolioCommand::Folder { path: Some(root) }, &home).unwrap();
        let removed = change_at(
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
        assert!(!home.join("state.db").exists());
    }

    #[test]
    fn missing_discovery_folder_preserves_explicit_selection() {
        let fixture = tempfile::tempdir().unwrap();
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
            &home,
            &PortfolioCommand::Add {
                paths: vec![outside.clone()],
            },
            &home,
        )
        .unwrap();
        let broken_folder = change_at(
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
