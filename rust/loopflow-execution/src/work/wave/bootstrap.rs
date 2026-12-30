//! Authored Wave acquisition and bootstrap, above synchronous storage.

use std::path::Path;

use crate::store::{StoreError, StoreResult};
use loopflow_model::id::WaveId;
use loopflow_storage::sqlite::wave_definitions::WaveBootstrapRow;
use loopflow_storage::sqlite::{LegacyWaveImport, SqliteStore};

fn invalid(error: impl std::fmt::Display) -> StoreError {
    StoreError::InvalidData(error.to_string())
}

/// Prepare repository registration without extending the Wave's SQL transaction.
pub fn upsert_wave(store: &SqliteStore, wave: &crate::work::wave::Wave) -> StoreResult<()> {
    loop {
        let registration = store
            .repository_id(wave.repo())?
            .is_none()
            .then(|| {
                crate::repository::location::prepare_registration(store, wave.repo(), None, false)
            })
            .transpose()?;
        if store.upsert_wave_prepared(wave, registration.as_ref().map(|r| (&r.inputs, &r.id)))? {
            return Ok(());
        }
    }
}

pub fn ensure_wave(store: &SqliteStore, repo: &str, name: &str) -> StoreResult<WaveId> {
    ensure_named_wave(store, repo, name, None).map(|(id, _)| id)
}

pub(crate) fn ensure_named_wave(
    store: &SqliteStore,
    repo: &str,
    name: &str,
    objective: Option<&str>,
) -> StoreResult<(WaveId, bool)> {
    ensure_wave_inner(store, repo, name, false, objective)?.ok_or(StoreError::NotFound)
}

/// Import a legacy path on an explicit mutation, without creating an absent area.
pub fn import_wave(store: &SqliteStore, repo: &str, name: &str) -> StoreResult<Option<WaveId>> {
    let checkout = Path::new(repo);
    if !super::config::has_legacy_files(checkout, name) {
        return Ok(None);
    }
    Ok(ensure_wave_inner(store, repo, name, true, None)?.map(|(id, _)| id))
}

fn ensure_wave_inner(
    store: &SqliteStore,
    repo: &str,
    name: &str,
    import_only: bool,
    objective: Option<&str>,
) -> StoreResult<Option<(WaveId, bool)>> {
    let paths = loopflow_storage::work::wave::wave_path_prefixes(name)
        .filter(|_| !name.contains(':'))
        .ok_or_else(|| invalid("invalid Wave name"))?
        .collect::<Vec<_>>();
    let checkout = Path::new(repo);
    let repo = crate::repository::discover(checkout)
        .map_err(invalid)?
        .to_string();
    loop {
        // Use the first snapshot to avoid reading files whose import already committed.
        let known = store.wave_bootstrap_inputs(&repo, &[])?;
        let authored = paths
            .iter()
            .map(|&path| {
                if known.imported.contains_key(&path.to_ascii_lowercase()) {
                    Ok(None)
                } else {
                    super::config::legacy_wave(checkout, path).map_err(invalid)
                }
            })
            .collect::<StoreResult<Vec<_>>>()?;
        let ids: Vec<_> = authored
            .iter()
            .flatten()
            .filter_map(|wave| wave.id.clone())
            .collect();
        let inputs = if ids.is_empty() {
            known
        } else {
            let inputs = store.wave_bootstrap_inputs(&repo, &ids)?;
            if known.imported != inputs.imported || known.repository != inputs.repository {
                continue;
            }
            inputs
        };
        let mut parent = None;
        let mut created = false;
        let mut additions = Vec::new();
        let mut imports = Vec::new();
        for (&path, legacy) in paths.iter().zip(authored) {
            let name = path.rsplit_once('/').map_or(path, |(_, part)| part);
            let rows = || inputs.waves.iter().chain(additions.iter());
            let retained = legacy
                .as_ref()
                .and_then(|legacy| legacy.id.as_ref())
                .and_then(|id| rows().find(|wave| &wave.id == id))
                .cloned();
            let matches = |wave: &&WaveBootstrapRow| {
                wave.repo == repo && wave.name.eq_ignore_ascii_case(name) && wave.parent == parent
            };
            let existing = rows()
                .filter(matches)
                .find(|wave| wave.retired_at.is_none());
            if import_only {
                let stale = if let Some(id) = inputs.imported.get(&path.to_ascii_lowercase()) {
                    existing.is_none_or(|wave| &wave.id != id)
                } else if let Some(wave) = &retained {
                    !matches(&wave) || wave.retired_at.is_some()
                } else {
                    existing.is_none() && store.retired_work_name(&repo, parent.as_ref(), name)?
                };
                if stale {
                    return Ok(None);
                }
            }
            let authored_id = legacy.as_ref().and_then(|legacy| legacy.id.clone());
            let live = retained.as_ref().filter(|wave| wave.retired_at.is_none());
            let replacement = existing.filter(|_| retained.is_some() || authored_id.is_none());
            let id = if let Some(wave) = live.or(replacement) {
                if wave.repo != repo {
                    return Err(invalid("authored Wave ID belongs to another repository"));
                }
                wave.id.clone()
            } else {
                let id = if retained.is_some() {
                    WaveId::new()
                } else {
                    authored_id.unwrap_or_default()
                };
                additions.push(WaveBootstrapRow {
                    id: id.clone(),
                    repo: repo.clone(),
                    name: name.into(),
                    parent: parent.clone(),
                    retired_at: None,
                    superseded_by: None,
                });
                id
            };
            if let Some(legacy) = legacy.filter(|_| live.is_none_or(|wave| matches(&wave))) {
                // A retired authored ID may leave files at a name used for new Work.
                if retained
                    .as_ref()
                    .is_none_or(|wave| wave.retired_at.is_none())
                {
                    imports.push(LegacyWaveImport {
                        path: path.into(),
                        id: id.clone(),
                        description: legacy.description,
                        settings: legacy.settings,
                        initiative: legacy.initiative,
                    });
                }
            }
            created = additions.last().is_some_and(|wave| wave.id == id);
            parent = Some(id);
        }
        let id = parent.expect("a valid Wave path has a leaf");
        if additions.is_empty() && imports.is_empty() {
            return Ok(Some((id, false)));
        }
        let registration = inputs
            .repository
            .selected
            .is_none()
            .then(|| crate::repository::location::prepare_registration(store, &repo, None, false))
            .transpose()?;
        let objective = objective
            .filter(|_| {
                created
                    && !imports
                        .iter()
                        .any(|item| item.id == id && item.description.is_some())
            })
            .map(|objective| (&id, objective));
        if store.commit_wave_bootstrap(
            &repo,
            &inputs,
            registration.as_ref().map(|r| (&r.inputs, &r.id)),
            &additions,
            &imports,
            objective,
        )? {
            return Ok(Some((id, created)));
        }
    }
}

/// Import each authored path. A stale or unreadable parent skips its subtree.
pub fn register_authored_waves(store: &SqliteStore, repo: &str) -> StoreResult<()> {
    let checkout = Path::new(repo);
    if [checkout.join(".lf"), checkout.join(".lf/wave")]
        .iter()
        .any(|path| crate::observe::is_symlink(path))
    {
        return Ok(());
    }
    let root = checkout.join(".lf/wave");
    let mut pending = child_directories(&root, "");
    while let Some(slug) = pending.pop() {
        if super::config::has_legacy_files(checkout, &slug) {
            match import_wave(store, repo, &slug) {
                Ok(Some(_)) => {}
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(slug, %error, "authored Wave directory was not imported");
                    continue;
                }
            }
        }
        pending.extend(child_directories(&root, &slug));
    }
    Ok(())
}

/// The directories directly under `prefix`, as slugs. A directory without its own
/// authored files still leads to nested Waves.
fn child_directories(root: &Path, prefix: &str) -> Vec<String> {
    let directory = if prefix.is_empty() {
        root.to_path_buf()
    } else {
        root.join(prefix)
    };
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut slugs: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|name| !name.starts_with('.'))
        .map(|name| {
            if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            }
        })
        .collect();
    slugs.sort();
    slugs
}

#[cfg(test)]
mod tests {

    use crate::work::wave::{Wave, WaveLocator};
    use loopflow_model::id::WaveId;

    #[test]
    fn stale_checkouts_match_by_id_and_never_resurrect_a_removed_wave() {
        let repo = loopflow_test_support::TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let root = repo.path().to_str().unwrap();
        let renamed = crate::work::wave::bootstrap::ensure_wave(&store, root, "product").unwrap();
        let removed = crate::work::wave::bootstrap::ensure_wave(&store, root, "archive").unwrap();
        for (slug, id) in [("product", &renamed), ("archive", &removed)] {
            repo.create_file(
                &format!(".lf/wave/{slug}/config.yaml"),
                &format!("id: {id}\n"),
            );
        }
        // The store renames `product` and retires `archive`; this checkout still
        // has both old directories.
        let saved = store.get_wave(&renamed).unwrap().unwrap();
        store
            .relocate_waves(&[loopflow_storage::WaveLocatorUpdate {
                wave_id: renamed.clone(),
                expected_repo: saved.repo().into(),
                expected_slug: "product".into(),
                target: loopflow_storage::work::wave::WaveLocator::new(
                    loopflow_storage::address::CanonicalRepo::from_canonical_path(
                        std::path::PathBuf::from(saved.repo()),
                    ),
                    "prod",
                )
                .unwrap(),
            }])
            .unwrap();
        store
            .retire_waves(std::slice::from_ref(&removed), "removed")
            .unwrap();

        assert_eq!(
            super::ensure_wave(&store, root, "product").unwrap(),
            renamed
        );
        assert_eq!(store.get_wave(&renamed).unwrap().unwrap().name(), "prod");
        let fresh = crate::work::wave::bootstrap::ensure_wave(&store, root, "archive").unwrap();
        assert_ne!(fresh, removed, "a removed identity is never re-created");
        assert!(store.get_wave(&removed).unwrap().unwrap().is_retired());
    }

    #[test]
    fn registering_a_pulled_wave_id_moves_the_tasks_at_its_path() {
        use loopflow_model::durable::ProjectId;
        use loopflow_model::id::WorkId;
        use loopflow_storage::work::task::NewTask;

        let repo = loopflow_test_support::TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let canonical = crate::repository::discover(repo.path())
            .unwrap()
            .to_string();
        let old = super::ensure_wave(&store, &canonical, "product").unwrap();
        let task = store
            .create_task(&NewTask {
                id: WorkId::new(),
                parent_task_id: None,
                repository_id: store.repository_id(&canonical).unwrap().unwrap(),
                project_id: Some(ProjectId::for_wave(&old)),
                title: "Local task".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let authored = loopflow_model::id::WaveId::new();
        repo.create_file(".lf/wave/product/config.yaml", &format!("id: {authored}\n"));

        super::register_authored_waves(&store, &canonical).unwrap();
        assert_eq!(
            store
                .get_wave(&old)
                .unwrap()
                .unwrap()
                .superseded_by_wave_id(),
            Some(&authored)
        );
        assert_eq!(
            store.task(&task.id).unwrap().unwrap().project_id,
            Some(ProjectId::for_wave(&authored))
        );
        assert_eq!(
            super::ensure_wave(&store, &canonical, "product").unwrap(),
            authored
        );
    }

    #[test]
    fn registering_a_clones_directories_lists_them_and_skips_a_removed_wave() {
        let repo = loopflow_test_support::TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let root = repo.path().to_str().unwrap();
        // The clone carries a removed Wave's directory and two nobody registered.
        let removed = crate::work::wave::bootstrap::ensure_wave(&store, root, "archive").unwrap();
        store
            .retire_waves(std::slice::from_ref(&removed), "removed")
            .unwrap();
        for slug in ["research", "tools/parser"] {
            let directory = repo.path().join(".lf/wave").join(slug);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(
                directory.join("GOAL.md"),
                format!("## Objective\n\n{slug}\n"),
            )
            .unwrap();
        }
        std::fs::create_dir_all(repo.path().join(".lf/wave/research/metrics")).unwrap();

        crate::work::wave::bootstrap::register_authored_waves(&store, root).unwrap();
        let canonical = crate::repository::discover(repo.path())
            .unwrap()
            .to_string();
        let mut live: Vec<String> = store
            .list_waves(Some(&canonical))
            .unwrap()
            .into_iter()
            .filter(|wave| !wave.is_retired())
            .map(|wave| wave.slug().to_string())
            .collect();
        live.sort();
        assert_eq!(
            live,
            ["research", "tools", "tools/parser"],
            "tools registers through its child"
        );
        assert!(store.get_wave(&removed).unwrap().unwrap().is_retired());
        crate::work::wave::bootstrap::register_authored_waves(&store, root).unwrap();
        assert_eq!(
            store.list_waves(Some(&canonical)).unwrap().len(),
            3,
            "registering again changes nothing"
        );
    }

    #[tokio::test]
    async fn relocation_preserves_definitions_and_refuses_established_collisions_and_cycles() {
        let repo = loopflow_test_support::TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::open_ephemeral_store(&crate::store::StorageConfig::sqlite(
            home.path().join("store.db"),
        ))
        .await
        .unwrap();
        let canonical = crate::repository::discover(repo.path()).unwrap();
        let id = crate::work::wave::bootstrap::ensure_wave(
            &store.sqlite,
            &canonical.to_string(),
            "tools/parser",
        )
        .unwrap();
        let root = store
            .get_wave_at(&WaveLocator::new(canonical.clone(), "tools").unwrap())
            .await
            .unwrap()
            .unwrap();
        repo.create_file(".lf/wave/tools/parser/NOTES.md", "Retained");
        let collision = Wave::new(WaveId::new(), "occupied".into(), canonical.to_string());
        store.create_wave(&collision).await.unwrap();
        store.sqlite.seed_project(collision.id()).unwrap();
        assert!(crate::work::wave::relocate::relocate_wave(
            &store,
            root.id(),
            repo.path(),
            None,
            Some("occupied")
        )
        .await
        .is_err());
        assert!(crate::work::wave::relocate::relocate_wave(
            &store,
            root.id(),
            repo.path(),
            None,
            Some("tools/parser/loop")
        )
        .await
        .is_err());
        assert_eq!(
            store.get_wave(&id).await.unwrap().unwrap().slug(),
            "tools/parser"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path().join(".lf/wave/tools/parser/NOTES.md")).unwrap(),
            "Retained"
        );
    }
    #[test]
    fn prepared_hierarchy_cannot_undo_a_rename_retirement_parent_or_repository_change() {
        for change in [
            "name='renamed'",
            "retired_at=9",
            "parent_wave_id=?2",
            "repo='/moved'",
        ] {
            let repo = loopflow_test_support::TestRepo::new();
            let home = tempfile::tempdir().unwrap();
            let store =
                crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
            let path = repo.path().to_str().unwrap();
            let parent = super::ensure_wave(&store, path, "parent").unwrap();
            let id = super::ensure_wave(&store, path, "tools").unwrap();
            let canonical = crate::repository::discover(repo.path())
                .unwrap()
                .to_string();
            let ids = vec![id.clone()];
            let inputs = store.wave_bootstrap_inputs(&canonical, &ids).unwrap();
            {
                let conn = store.conn.lock().unwrap();
                let sql = format!("UPDATE waves SET {change} WHERE id=?1");
                if change.contains("?2") {
                    conn.execute(&sql, rusqlite::params![id, parent]).unwrap();
                } else {
                    conn.execute(&sql, [&id]).unwrap();
                }
            }
            let addition = loopflow_storage::sqlite::wave_definitions::WaveBootstrapRow {
                id: WaveId::new(),
                repo: canonical.clone(),
                name: "parser".into(),
                parent: Some(id),
                retired_at: None,
                superseded_by: None,
            };
            assert!(
                !store
                    .commit_wave_bootstrap(
                        &canonical,
                        &inputs,
                        None,
                        std::slice::from_ref(&addition),
                        &[],
                        None,
                    )
                    .unwrap(),
                "{change}"
            );
            assert!(store.get_wave(&addition.id).unwrap().is_none());
        }
    }

    #[test]
    fn discovery_skips_unreadable_and_retired_subtrees_and_continues() {
        let repo = loopflow_test_support::TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let path = repo.path().to_str().unwrap();
        let removed = super::ensure_wave(&store, path, "removed").unwrap();
        store.retire_waves(&[removed], "removed").unwrap();
        for prefix in ["broken", "broken/child", "removed/child", "good"] {
            let directory = repo.path().join(".lf/wave").join(prefix);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("GOAL.md"), "## Objective\n\nKeep.\n").unwrap();
        }
        std::fs::write(repo.path().join(".lf/wave/broken/config.yaml"), "id: [\n").unwrap();
        super::register_authored_waves(&store, path).unwrap();
        let canonical = crate::repository::discover(repo.path())
            .unwrap()
            .to_string();
        let live = store.list_waves(Some(&canonical)).unwrap();
        assert_eq!(
            live.iter().map(|wave| wave.slug()).collect::<Vec<_>>(),
            ["good"]
        );
        assert!(!repo
            .path()
            .join(".lf/wave/removed/child/config.yaml")
            .exists());
    }

    #[test]
    fn authored_ids_match_earlier_prepared_prefixes_before_sql_insertion() {
        let repo = loopflow_test_support::TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let id = WaveId::new();
        for prefix in ["tools", "tools/parser"] {
            let directory = repo.path().join(".lf/wave").join(prefix);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("config.yaml"), format!("id: {id}\n")).unwrap();
        }
        assert_eq!(
            super::ensure_wave(&store, repo.path().to_str().unwrap(), "tools/parser").unwrap(),
            id
        );
        let saved = store.get_wave(&id).unwrap().unwrap();
        assert_eq!(saved.name(), "tools");
        assert!(saved.parent_wave_id().is_none());
    }
}
