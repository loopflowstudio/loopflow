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
pub enum RepositoryMode {
    Folder,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectedRepository {
    pub path: String,
    pub explicitly_added: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Repositories {
    pub configured: bool,
    pub mode: RepositoryMode,
    pub root: String,
    pub repos: Vec<SelectedRepository>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub error: Option<String>,
}

#[derive(schemars::JsonSchema, Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    mode: RepositoryMode,
    paths: BTreeSet<PathBuf>,
}

/// Folder discovery registers authored Waves. In manual mode, checkouts
/// outside the manual list report `not_selected`.
/// Served as the `repositories.set` write's `change`, tagged by `action`.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum RepositoryChange {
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
    let path = directory.join(crate::repo::expand_home(path)?);
    Ok(crate::observe::try_canonicalize(&path)
        .ok()
        .flatten()
        .unwrap_or(path))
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
        .get("repositories")
        .cloned()
        .map(serde_yaml_ng::from_value)
        .transpose()
        .context("Invalid repositories configuration")
}

/// Manual membership is independent of discovery. A failed config read
/// gives no evidence for setting a registration aside.
pub(crate) fn manual_paths(config: &serde_yaml_ng::Value) -> Option<BTreeSet<PathBuf>> {
    let Selection {
        mode: RepositoryMode::Manual,
        mut paths,
    } = selection(config).ok()??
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

pub(crate) fn discovery_root(config: &serde_yaml_ng::Value, directory: &Path) -> Result<PathBuf> {
    let root: PathBuf = config
        .get("repo_root")
        .cloned()
        .map(serde_yaml_ng::from_value)
        .transpose()?
        .unwrap_or_else(|| "~/src".into());
    absolute(&root, directory)
}

pub(crate) fn discovery_entries(root: &Path) -> std::io::Result<impl Iterator<Item = PathBuf>> {
    Ok(crate::observe::read_dir(root)?.into_iter().filter(|path| {
        !path
            .file_name()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
    }))
}

fn reading(config: &serde_yaml_ng::Value, directory: &Path) -> Result<Repositories> {
    let selected = selection(config)?;
    let root = discovery_root(config, directory)?;
    let mode = selected.as_ref().map_or(RepositoryMode::Folder, |s| s.mode);
    let mut result = Repositories {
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
            result.repos.push(SelectedRepository {
                path: path.to_string_lossy().into_owned(),
                explicitly_added: true,
                error,
            });
        }
    }
    if mode == RepositoryMode::Folder {
        match discovery_entries(&root) {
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

fn discovered_repo(path: PathBuf, directory: &Path) -> Result<Option<SelectedRepository>> {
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
    Ok(Some(SelectedRepository {
        path: path.to_string_lossy().into_owned(),
        explicitly_added: false,
        error,
    }))
}

pub fn read_in(directory: &Path) -> Result<Repositories> {
    reading(
        &crate::config::files::read(&crate::store::lf_home_dir().join("config.yaml"))?,
        directory,
    )
}

pub fn change(command: &RepositoryChange, directory: &Path) -> Result<Repositories> {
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
    let repositories = reading(config, directory)?;
    if repositories.repos.iter().all(|repo| repo.error.is_some()) {
        return Ok(());
    }
    let store = crate::runtime::block_on(crate::ops::planning_sync::planning_store())?;
    register_checkouts(&store.sqlite, &repositories, &BTreeSet::new())
}

fn register_checkouts(
    store: &SqliteStore,
    repositories: &Repositories,
    joined: &BTreeSet<PathBuf>,
) -> Result<()> {
    for repo in repositories
        .repos
        .iter()
        .filter(|repo| repo.error.is_none())
    {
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
    fn remove(&mut self, directory: &Path, matches: impl Fn(&Path) -> bool) -> bool {
        let before = self.paths.len();
        self.paths.retain(|saved| {
            !matches(saved) && !membership_path(saved, directory).is_ok_and(|path| matches(&path))
        });
        self.paths.len() != before
    }
}

fn edit_selection(
    home: &Path,
    directory: &Path,
    edit: impl FnOnce(&mut Option<Selection>, &mut serde_yaml_ng::Value) -> Result<()>,
) -> Result<Repositories> {
    let config = crate::config::files::update(&home.join("config.yaml"), |config| {
        crate::config::keys::gather(
            config,
            &["repositories"],
            crate::config::keys::Root::General,
        );
        let mut list = selection(config)?;
        edit(&mut list, config)?;
        if let Some(list) = list {
            config["repositories"] = serde_yaml_ng::to_value(list)?;
        }
        Ok(config.clone())
    })?;
    reading(&config, directory)
}

fn change_at(
    store: &SqliteStore,
    home: &Path,
    command: &RepositoryChange,
    directory: &Path,
) -> Result<Repositories> {
    use RepositoryChange::*;

    let folder = || Selection {
        mode: RepositoryMode::Folder,
        paths: BTreeSet::new(),
    };
    let mut joined = BTreeSet::new();
    let repositories = match command {
        Folder { path } => edit_selection(home, directory, |list, config| {
            if let Some(path) = path {
                config["repo_root"] = serde_yaml_ng::to_value(absolute(path, directory)?)?;
            }
            list.get_or_insert_with(folder).mode = RepositoryMode::Folder;
            Ok(())
        })?,
        Manual => edit_selection(home, directory, |list, _| {
            list.get_or_insert_with(folder).mode = RepositoryMode::Manual;
            Ok(())
        })?,
        Add { paths } => {
            // Validate every path before registering any. Repair Git outside the config lock.
            for path in paths {
                joined.insert(main_repository(path, directory)?);
            }
            let mut previous = BTreeSet::<PathBuf>::new();
            for path in &joined {
                previous.extend(reconnect(store, path, None)?);
            }
            edit_selection(home, directory, |list, _| {
                let list = list.get_or_insert_with(folder);
                if !previous.is_empty() {
                    list.remove(directory, |path| previous.contains(path));
                }
                list.paths.extend(joined.iter().cloned());
                Ok(())
            })?
        }
        Relocate { repository, path } => {
            let path = main_repository(path, directory)?;
            let previous = reconnect(store, &path, Some(repository))?;
            let repositories = edit_selection(home, directory, |list, _| {
                if let Some(list) = list {
                    let explicit =
                        previous.is_some_and(|old| list.remove(directory, |saved| saved == old));
                    if explicit || list.mode == RepositoryMode::Manual {
                        list.paths.insert(path.clone());
                    }
                }
                Ok(())
            })?;
            import_waves(store, &path.to_string_lossy());
            return Ok(repositories);
        }
        Remove { path } => {
            // A linked worktree may have replaced the saved checkout. Never
            // redirect removal to the worktree's main repository.
            let sent = directory.join(crate::repo::expand_home(path)?);
            let canonical = crate::observe::try_canonicalize(&sent)?;
            let live = location::live_checkout(canonical.as_deref())?;
            let path = canonical.as_deref().unwrap_or(&sent);
            return edit_selection(home, directory, |list, _| {
                let explicit = list.as_mut().is_some_and(|list| {
                    list.remove(directory, |saved| saved == sent || saved == path)
                });
                if live.is_none() {
                    let removed = store.remove_registration(&sent.to_string_lossy())?
                        || (path != sent && store.remove_registration(&path.to_string_lossy())?);
                    if !removed && !explicit {
                        bail!(
                            "No checkout registered at {} on this Machine.",
                            path.display()
                        );
                    }
                } else if !explicit {
                    bail!("Cannot remove {} while it is shown through folder mode; switch to a manual list first.", path.display());
                }
                Ok(())
            });
        }
    };
    register_checkouts(store, &repositories, &joined)?;
    Ok(repositories)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::{
        change_at, reading, Repositories, RepositoryChange, RepositoryChange::*, RepositoryMode,
    };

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
    fn editing_legacy_membership_preserves_paths_under_repositories() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path();
        let store = crate::store::opening::open_ephemeral(&home.join("state.db")).unwrap();
        let path = home.join("config.yaml");
        fs::write(&path, "portfolio: {mode: manual, paths: [/missing]}\n").unwrap();
        let config = crate::config::files::read(&path).unwrap();
        let before = reading(&config, home).unwrap();
        assert_eq!(before.mode, RepositoryMode::Manual);
        assert_eq!(before.repos[0].path, "/missing");
        change_at(&store, home, &Manual, home).unwrap();
        let saved: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert!(saved.get("portfolio").is_none());
        assert_eq!(saved["repositories"]["paths"][0], "/missing");
    }

    #[test]
    fn selection_modes_share_root_and_preserve_manual_membership() {
        let fixture = tempfile::tempdir().unwrap();
        let store =
            crate::store::opening::open_ephemeral(&fixture.path().join("state.db")).unwrap();
        let home = fixture.path().join("home");
        let change = |command| change_at(&store, &home, &command, &home);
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
        let folder = change(Folder {
            path: Some(root.clone()),
        })
        .unwrap();
        assert_eq!(
            folder
                .repos
                .iter()
                .map(|r| PathBuf::from(&r.path))
                .collect::<Vec<_>>(),
            [first.clone(), second]
        );
        let added = change(Add {
            paths: vec![
                first.clone(),
                linked,
                alias,
                nested.clone(),
                outside.clone(),
            ],
        })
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
        let manual = change(Manual).unwrap();
        assert_eq!(manual.repos.len(), 3);
        assert!(manual.repos.iter().any(|r| Path::new(&r.path) == nested));
        let changed = change(Folder {
            path: Some(fixture.path().join("elsewhere")),
        })
        .unwrap();
        assert_eq!(changed.repos.len(), 3);
        assert_eq!(change(Manual).unwrap().repos.len(), 3);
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
        assert_eq!(change(Remove { path: outside }).unwrap().repos.len(), 2);
        change(Folder { path: Some(root) }).unwrap();
        let removed = change(Remove {
            path: first.clone(),
        })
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
        let change = |command| change_at(&store, &home, &command, &home);
        let missing = fixture.path().join("missing");
        let empty = reading(
            &crate::config::files::read(&home.join("config.yaml")).unwrap(),
            &home,
        )
        .unwrap();
        assert!(!empty.configured);
        assert_eq!(empty.mode, RepositoryMode::Folder);
        assert!(!home.exists());
        let outside = repo(&fixture.path().join("outside"));
        change(Add {
            paths: vec![outside.clone()],
        })
        .unwrap();
        let broken_folder = change(Folder {
            path: Some(missing),
        })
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
            change(Add {
                paths: vec![path.to_owned()],
            })
        };
        let first = repo(&home.join("first"));
        change(Manual).unwrap();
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
            change(Relocate {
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
        let removed = change(Remove {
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

    fn occupy_saved_path(source: &Path, linked: bool) {
        if linked {
            let other = repo(&source.parent().unwrap().join(".other"));
            git(
                &other,
                &["worktree", "add", "--detach", source.to_str().unwrap()],
            );
        } else {
            fs::create_dir(source).unwrap();
        }
    }

    #[test]
    fn remove_forgets_only_the_saved_registration_and_leaves_its_occupant_intact() {
        for (manual, linked) in [(false, false), (false, true), (true, false), (true, true)] {
            let fixture = tempfile::tempdir().unwrap();
            let home = fixture.path().canonicalize().unwrap();
            let store = crate::store::opening::open_ephemeral(&home.join("state.db")).unwrap();
            let change = |command| change_at(&store, &home, &command, &home);
            let source = repo(&home.join("payments"));
            let saved = source.to_str().unwrap();
            let selected = super::location::ensure_repository(&store, saved).unwrap();
            if manual {
                change(Manual).unwrap();
                change(Add {
                    paths: vec![source.clone()],
                })
                .unwrap();
            }
            fs::rename(&source, home.join("moved")).unwrap();
            occupy_saved_path(&source, linked);
            let remove = || {
                change(Remove {
                    path: source.clone(),
                })
            };
            if !linked {
                let marker = source.join(".git");
                std::os::unix::fs::symlink(".git", &marker).unwrap();
                assert!(remove().unwrap_err().is::<std::io::Error>());
                assert!(!store.repository_checkout_record(&selected).unwrap().removed);
                fs::remove_file(marker).unwrap();
            }
            let removed = remove().unwrap();
            assert_eq!(removed.configured, manual);
            assert!(removed.repos.iter().all(|repo| !repo.explicitly_added));
            assert!(store.repository_checkout_record(&selected).unwrap().removed);
            assert!(source.is_dir());
            if linked {
                git(&source, &["status", "--porcelain"]);
            }
        }
    }

    #[test]
    fn reconnect_uses_the_reported_path_and_preserves_the_selected_identity() {
        use crate::ops::machine_state::repository_registrations;
        use crate::repository::location;
        use loopflow_model::contract::RegistrationStanding::*;
        use loopflow_model::durable::RepositoryId;

        for (manual, linked) in [(false, false), (false, true), (true, false), (true, true)] {
            let Some(fixture) = loopflow_storage::test_fixture::persistent_home() else {
                return;
            };
            let home = fixture.path().canonicalize().unwrap();
            let root = home.join("src");
            let source = repo(&root.join("payments"));
            let saved = source.to_str().unwrap();
            let store = crate::store::opening::open_ephemeral(&home.join("state.db")).unwrap();
            let change = |command| change_at(&store, &home, &command, &home);
            change(Folder {
                path: Some(root.clone()),
            })
            .unwrap();
            let selected = location::ensure_repository(&store, saved).unwrap();
            if manual {
                change(Manual).unwrap();
                change(Add {
                    paths: vec![source.clone()],
                })
                .unwrap();
                let earlier = RepositoryId::new();
                assert!(store.locate_repository(saved, &earlier).unwrap());
                let machine = store.saved_local_machine().unwrap().id;
                let locator = location::locator_directory(&source.join(".git"), &machine);
                location::write_locator(&locator, &earlier).unwrap();
            }
            let read = || {
                let rows = repository_registrations(&store, &home).unwrap();
                if manual {
                    let earlier = rows.iter().find(|row| row.standing == EarlierId).unwrap();
                    assert!(earlier.found_at.is_empty());
                }
                rows.into_iter()
                    .find(|row| row.repository_id.as_str() == selected.as_str())
                    .unwrap()
            };
            let moved = root.join("payments-api");
            fs::rename(&source, &moved).unwrap();
            occupy_saved_path(&source, linked);
            let before = crate::observe::thread_spawns();
            let missing = read();
            assert_eq!(crate::observe::thread_spawns(), before);
            assert_eq!(missing.standing, CheckoutMissing);
            assert_eq!(missing.found_at, [moved.to_str().unwrap()]);
            assert_eq!(
                missing.sentence,
                format!("Checkout missing at {saved}. Found at {}.", moved.display())
            );
            assert_eq!(
                store.repository_path(&selected).unwrap().as_deref(),
                Some(saved)
            );
            let updated = change(Relocate {
                repository: selected.clone(),
                path: PathBuf::from(&missing.found_at[0]),
            })
            .unwrap();
            assert_eq!(updated.repos.len(), 1);
            assert_eq!(updated.repos[0].explicitly_added, manual);
            let current = read();
            assert_eq!(current.standing, Current);
            assert_eq!(current.path, moved.to_str().unwrap());
            assert!(current.found_at.is_empty());
        }
    }

    #[test]
    fn a_live_source_refuses_both_a_copied_locator_and_an_explicit_move() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.join("state.db")).unwrap();
        let change = |command| change_at(&store, &home, &command, &home);
        let source = repo(&home.join("source"));
        let copy = repo(&home.join("copy"));
        change(Add {
            paths: vec![source.clone()],
        })
        .unwrap();
        let id = store
            .repository_id(source.to_str().unwrap())
            .unwrap()
            .unwrap();
        let machine = store.saved_local_machine().unwrap().id;
        let locator =
            |path: &Path| super::location::locator_directory(&path.join(".git"), &machine);
        super::location::write_locator(&locator(&copy), &id).unwrap();
        // A restored original can still carry an earlier ID when Reconnect arrives.
        let earlier = loopflow_model::durable::RepositoryId::new();
        assert!(store
            .locate_repository(source.to_str().unwrap(), &earlier)
            .unwrap());
        super::location::write_locator(&locator(&source), &earlier).unwrap();
        let config = home.join("config.yaml");
        let before = fs::read(&config).unwrap();
        for command in [
            Add {
                paths: vec![copy.clone()],
            },
            Relocate {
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
            let command = Relocate {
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
            change(Remove {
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
        let restored = change(Relocate {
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
    fn repositories_dto_matches_shared_fixture() {
        let value: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/repositories.json"
        ))
        .unwrap();
        let repositories: Repositories = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(repositories).unwrap(), value);
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove("error");
        assert!(serde_json::from_value::<Repositories>(missing).is_err());
        for key in ["error", "explicitly_added"] {
            let mut missing = value.clone();
            missing["repos"][0].as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<Repositories>(missing).is_err());
        }
        assert!(serde_json::from_str::<RepositoryChange>(r#"{"action":"folder"}"#).is_err());
        assert!(
            serde_json::from_str::<RepositoryChange>(r#"{"action":"folder","path":null}"#).is_ok()
        );
    }
}
