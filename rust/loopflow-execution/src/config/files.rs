//! Read shared defaults and edit personal preferences. Locks protect LF writers;
//! a content comparison also detects hand edits made while an edit is prepared.
pub mod edit;

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{ensure, Context, Result};
use serde_yaml_ng::Value;
use sha2::Digest;
use yaml_edit::{Mapping, YamlFile};

use super::{settings::SettingScope, ConfigSource};
use crate::engine::Error;
use crate::work::wave::context::{resolve_address, WaveResolveError};
use crate::work_context::WorkContextWalk;

/// Your own settings for a clone, beside the committed `.lf/config.yaml`.
pub const PRIVATE_FILE: &str = ".lf/config.local.yaml";
/// Where that file lived through 0.16, loose in the checkout root. Task b108f6
/// removes this path and the move in `private_file`.
const FORMER_PRIVATE_FILE: &str = "lf.config.local.yaml";

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IgnoredPrivateReason {
    Tracked,
    Symlink,
    SymlinkedParent,
    Unverified,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct IgnoredPrivateFile {
    pub path: PathBuf,
    pub reason: IgnoredPrivateReason,
    pub message: String,
}

#[derive(Debug)]
pub struct SettingsFile {
    pub path: PathBuf,
    pub ignored: Option<IgnoredPrivateFile>,
}

impl SettingsFile {
    pub(crate) fn trusted(path: PathBuf) -> Self {
        Self {
            path,
            ignored: None,
        }
    }

    fn source(&self) -> Result<SettingsSource> {
        if self.ignored.is_some() {
            return Ok(SettingsSource {
                path: self.path.clone(),
                text: String::new(),
            });
        }
        SettingsSource::read(&self.path)
    }

    pub(super) fn load(&self) -> Result<Option<super::PersonalFile>, super::LoadError> {
        if self.ignored.is_some() {
            return Ok(None);
        }
        super::load_yaml_file(&self.path)
    }

    pub(super) fn read(&self) -> Result<Value> {
        let source = self.source()?;
        Ok(source.preferences())
    }
}

fn inspect_private_file(root: &Path, writing: bool) -> SettingsFile {
    use crate::observe;
    use IgnoredPrivateReason::*;
    let path = root.join(PRIVATE_FILE);
    let parent_link = observe::is_symlink(&root.join(".lf"));
    let file_link = observe::is_symlink(&path);
    let ignored = |reason, detail: &str| {
        Some(IgnoredPrivateFile {
            path: path.clone(),
            reason,
            message: format!("Private settings file {detail} ({})", path.display()),
        })
    };
    let ignored = if !writing && !file_link && !observe::exists(&path) {
        None
    } else if parent_link {
        ignored(
            SymlinkedParent,
            "is inside a symlinked .lf directory and ignored",
        )
    } else if file_link {
        ignored(Symlink, "is a symlink and ignored")
    } else {
        match crate::git::is_path_tracked(root, Path::new(PRIVATE_FILE)) {
            Ok(true) => ignored(Tracked, "is tracked by Git and ignored"),
            Ok(false) => None,
            Err(error) => ignored(
                Unverified,
                &format!("is ignored because Git could not verify it: {error}"),
            ),
        }
    };
    SettingsFile { path, ignored }
}

pub(super) fn private_file_without_migration(root: &Path) -> SettingsFile {
    inspect_private_file(root, false)
}

/// Linked checkouts share the main checkout's private file.
pub fn private_file(repo: &Path) -> Result<SettingsFile> {
    let root = match crate::git::worktree_root(repo) {
        Ok(_) => crate::git::worktrees::main_repo_root(repo)?,
        Err(_) => repo.to_owned(),
    };
    let former = root.join(FORMER_PRIVATE_FILE);
    let file = private_file_without_migration(&root);
    let path = &file.path;
    if crate::observe::exists(&former)
        && !crate::observe::is_symlink(&former)
        && !crate::observe::exists(path)
        && inspect_private_file(&root, true).ignored.is_none()
        && matches!(
            crate::git::is_path_tracked(&root, Path::new(FORMER_PRIVATE_FILE)),
            Ok(false)
        )
    {
        protect_private_file(path)?;
        fs::create_dir_all(path.parent().context("private file has a parent")?)?;
        match fs::rename(&former, path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            moved => moved
                .with_context(|| format!("moving {} to {}", former.display(), path.display()))?,
        }
        crate::observe::invalidate_path(path);
    }
    Ok(file)
}

/// The checkout a private settings file belongs to.
pub(crate) fn private_root(path: &Path) -> Result<&Path> {
    path.parent()
        .and_then(Path::parent)
        .context("private settings sit in a checkout's .lf directory")
}

pub(crate) fn wave_key(repo: &Path, name: &str) -> Result<Option<String>> {
    if let Ok(id) = loopflow_model::id::WaveId::parse(name) {
        return Ok(Some(id.to_string()));
    }
    let walk = WorkContextWalk::load(Some(repo), &[name], &crate::store::lf_home_dir())?;
    if let Some(work) = walk.matched_work() {
        return Ok(Some(work.id.to_string()));
    }
    legacy_wave_key(repo, name)
}

pub(super) fn legacy_wave_key(repo: &Path, name: &str) -> Result<Option<String>> {
    if let Ok(id) = loopflow_model::id::WaveId::parse(name) {
        return Ok(Some(id.to_string()));
    }
    let config = crate::work::wave::config::try_read_wave_config(repo, name)?;
    Ok(config.and_then(|config| config.id).map(|id| id.to_string()))
}

/// A user edit selects an owner, never a file plus an independently asserted scope.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Destination {
    PersonalGlobal {},
    #[serde(rename = "personal_repo")]
    PersonalRepository {
        #[serde(rename = "repo")]
        repository: PathBuf,
    },
    #[serde(rename = "shared_repo")]
    SharedRepository {
        #[serde(rename = "repo")]
        repository: PathBuf,
    },
    PersonalWave {
        #[serde(rename = "repo")]
        repository: PathBuf,
        wave: String,
    },
    /// A setting declared on Work, which no file holds.
    Work {
        work_id: loopflow_model::id::WorkId,
    },
}

#[derive(Debug)]
pub struct ResolvedDestination {
    pub file: SettingsFile,
    pub prefix: Vec<String>,
    pub source: super::ConfigSource,
    pub scope: super::settings::SettingScope,
    pub repository: Option<PathBuf>,
    pub wave: Option<String>,
}

/// Only personal files can be targets of checked edits and moves.
#[derive(Debug)]
pub(crate) struct Editable(ResolvedDestination);

impl std::ops::Deref for Editable {
    type Target = ResolvedDestination;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

pub(crate) const SHARED_READ_ONLY: &str =
    ".lf/config.yaml is read-only to lf; edit the file in Git";

impl ResolvedDestination {
    pub(crate) fn read(&self) -> Result<Value> {
        if self.source == super::ConfigSource::Repository {
            let source = self.file.source()?;
            let mut document = parse_document(&source.text, &source.path)?;
            super::keys::fold(&mut document);
            Ok(document)
        } else {
            self.file.read()
        }
    }

    /// A graph name must resolve in the checkout where this declaration will live.
    pub(crate) fn parse_value(&self, key: &str, text: &str) -> Result<Value> {
        let value = super::settings::parse_value(key, text)?;
        if matches!(key, "wave.graph" | "graph") {
            if let (Some(repo), Some(name)) = (&self.repository, value.as_str()) {
                let graph = crate::graph::load_authored_graph(name, repo)?;
                crate::graph::compile_graph(&graph, repo)?;
            }
        }
        Ok(value)
    }
}

impl Destination {
    pub fn repository(&self) -> Option<&Path> {
        match self {
            Self::PersonalGlobal {} | Self::Work { .. } => None,
            Self::PersonalRepository { repository }
            | Self::SharedRepository { repository }
            | Self::PersonalWave { repository, .. } => Some(repository),
        }
    }

    pub fn wave(&self) -> Option<&str> {
        match self {
            Self::PersonalWave { wave, .. } => Some(wave),
            Self::PersonalGlobal {}
            | Self::PersonalRepository { .. }
            | Self::SharedRepository { .. }
            | Self::Work { .. } => None,
        }
    }

    pub fn is_shared(&self) -> bool {
        matches!(self, Self::SharedRepository { .. })
    }

    pub fn from_cli(repo: &Path, wave: Option<&str>, global: bool, shared: bool) -> Result<Self> {
        ensure!(
            !(global && (wave.is_some() || shared)),
            "--global selects personal global settings"
        );
        let repository = repo.to_owned();
        let wave = wave.map(|wave| cli_wave_name(repo, wave)).transpose()?;
        Ok(match (global, shared, wave) {
            (true, _, _) => Self::PersonalGlobal {},
            (_, false, None) => Self::PersonalRepository { repository },
            (_, true, None) => Self::SharedRepository { repository },
            (_, false, Some(wave)) => Self::PersonalWave { repository, wave },
            (_, true, Some(_)) => anyhow::bail!("--shared selects repository settings"),
        })
    }

    pub(crate) fn editable(&self) -> Result<Editable> {
        ensure!(!self.is_shared(), SHARED_READ_ONLY);
        let address = self.resolve()?;
        if let Some(ignored) = address.file.ignored {
            anyhow::bail!(ignored.message);
        }
        Ok(Editable(address))
    }

    pub fn resolve(&self) -> Result<ResolvedDestination> {
        let (repository, wave, source) = match self {
            Self::PersonalGlobal {} => {
                return Ok(ResolvedDestination {
                    file: SettingsFile::trusted(super::global_config_path()),
                    prefix: vec![],
                    source: ConfigSource::Personal,
                    scope: SettingScope::Global,
                    repository: None,
                    wave: None,
                })
            }
            Self::PersonalRepository { repository } => (repository, None, ConfigSource::Personal),
            Self::SharedRepository { repository } => (repository, None, ConfigSource::Repository),
            Self::PersonalWave { repository, wave } => {
                (repository, Some(wave), ConfigSource::Personal)
            }
            Self::Work { .. } => anyhow::bail!("Work settings are not a file"),
        };
        ensure!(!repository.as_os_str().is_empty(), "select a repository");
        let repository =
            crate::git::worktree_root(repository).unwrap_or_else(|_| repository.clone());
        let wave = wave.map(|wave| wave_name(&repository, wave)).transpose()?;
        let scope = if wave.is_some() {
            SettingScope::Work
        } else {
            SettingScope::Repository
        };
        let file = if source == ConfigSource::Personal {
            private_file(&repository)?
        } else {
            SettingsFile::trusted(repository.join(".lf/config.yaml"))
        };
        let prefix = if let Some(wave) = &wave {
            let id = wave_key(&repository, wave)?
                .with_context(|| format!("Wave {wave} needs its authored id before private settings can follow it through renames"))?;
            vec!["waves".into(), id]
        } else {
            vec![]
        };
        Ok(ResolvedDestination {
            file,
            prefix,
            source,
            scope,
            repository: Some(repository),
            wave,
        })
    }
}

fn cli_wave_name(repo: &Path, selector: &str) -> Result<String> {
    if loopflow_model::id::WaveId::parse(selector).is_err() {
        // File settings also work with an absent or unreadable registry.
        if let Ok(Some(store)) = crate::store::read_existing_registry() {
            match resolve_address(&store, Some(repo), selector) {
                Ok(wave) if loopflow_model::id::work_path_segments(wave.slug()).is_some() => {
                    return Ok(wave.slug().to_owned());
                }
                Err(error @ WaveResolveError::AmbiguousWave { .. }) => return Err(error.into()),
                _ => {}
            }
        }
    }
    Ok(selector.into())
}

// Resolve UUID selectors from authored files, without requiring a Work database.
pub fn wave_name(repo: &Path, selector: &str) -> Result<String> {
    ensure!(
        loopflow_storage::work::wave::wave_path_prefixes(selector).is_some(),
        "invalid Wave name"
    );
    let Ok(id) = loopflow_model::id::WaveId::parse(selector) else {
        return Ok(selector.into());
    };
    if [repo.join(".lf"), repo.join(".lf/wave")]
        .iter()
        .any(|path| crate::observe::is_symlink(path))
    {
        return Ok(selector.into());
    }
    let root = repo.join(".lf/wave");
    let mut names = Vec::new();
    let mut directories = vec![root.clone()];
    while let Some(directory) = directories.pop() {
        let entries = match crate::observe::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            if crate::observe::is_dir(&entry) && !crate::observe::is_symlink(&entry) {
                directories.push(entry);
            }
        }
        if directory == root {
            continue;
        }
        let name = directory.strip_prefix(&root)?.to_string_lossy();
        if crate::work::wave::config::try_read_wave_config(repo, &name)?
            .and_then(|config| config.id)
            .as_ref()
            == Some(&id)
        {
            names.push(name.into_owned());
        }
    }
    ensure!(
        names.len() <= 1,
        "Wave {id} has multiple authored destinations"
    );
    // An orphaned private UUID remains directly addressable for recovery/unset.
    Ok(names.pop().unwrap_or_else(|| selector.into()))
}

fn git(repo: &Path, args: &[&str]) -> Result<std::process::Output> {
    Ok(std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()?)
}

pub(super) fn diagnose_private_file(path: &Path) -> Result<()> {
    if path.ends_with(PRIVATE_FILE) {
        if let Some(ignored) = inspect_private_file(private_root(path)?, true).ignored {
            anyhow::bail!(ignored.message);
        }
    }
    Ok(())
}

pub(crate) fn protect_private_file(path: &Path) -> Result<()> {
    diagnose_private_file(path)?;
    let repo = private_root(path)?;
    if path.exists()
        && git(repo, &["rev-parse", "--git-dir"])?.status.success()
        && !git(repo, &["check-ignore", "-q", PRIVATE_FILE])?
            .status
            .success()
    {
        tracing::warn!(path = %path.display(), "private settings are not ignored; the next lf set will add the common Git exclude rule");
    }
    crate::git::replace_exclude(
        repo,
        Some(&format!("/{FORMER_PRIVATE_FILE}")),
        &format!("/{PRIVATE_FILE}"),
    )?;
    Ok(())
}

/// Serialize LF writers of one configuration file. The lock file lives under the
/// Machine's home, keyed by the file's real path, so a checkout gains no untracked file.
pub fn lock(path: &Path) -> Result<File> {
    diagnose_private_file(path)?;
    let parent = path.parent().context("configuration has a parent")?;
    fs::create_dir_all(parent)?;
    let file =
        fs::canonicalize(parent)?.join(path.file_name().context("configuration has a name")?);
    let locks = crate::store::lf_home_dir().join("locks/config");
    fs::create_dir_all(&locks)?;
    let digest = hex::encode(sha2::Sha256::digest(file.as_os_str().as_encoded_bytes()));
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(locks.join(format!("{digest}.lock")))?;
    fs2::FileExt::lock_exclusive(&lock)?;
    Ok(lock)
}

pub fn read_text(path: &Path) -> Result<String> {
    Ok(SettingsSource::read(path)?.text)
}

#[derive(Debug)]
pub(crate) struct SettingsSource {
    pub path: PathBuf,
    pub text: String,
}

impl SettingsSource {
    fn read(path: &Path) -> Result<Self> {
        let text = match crate::observe::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error).with_context(|| format!("Read {}", path.display())),
        };
        Ok(Self {
            path: path.into(),
            text,
        })
    }

    fn preferences(&self) -> Value {
        let mut document = Value::Mapping(super::reader::parse(&self.text, &self.path));
        super::keys::fold(&mut document);
        document
    }

    pub(crate) fn write(&self, text: &str) -> Result<()> {
        let path = &self.path;
        if path.ends_with(PRIVATE_FILE) {
            protect_private_file(path)?;
        }
        ensure!(
            Self::read(path)?.text == self.text,
            Error::conflict(format!(
                "{} changed during this edit; retry with the current file",
                path.display()
            ))
        );
        if text != self.text {
            atomic_write(path, text)?;
        }
        Ok(())
    }
}

/// Read an authored configuration mapping in the typed layout, whichever
/// spellings it uses; absent or empty files are empty mappings.
pub fn read(path: &Path) -> Result<Value> {
    Ok(SettingsSource::read(path)?.preferences())
}

pub(crate) fn parse_document(text: &str, path: &Path) -> Result<Value> {
    match serde_yaml_ng::from_str::<Value>(text)? {
        Value::Null => Ok(Value::Mapping(Default::default())),
        value if value.is_mapping() => Ok(value),
        _ => anyhow::bail!("{} must contain a configuration mapping", path.display()),
    }
}

pub(crate) fn atomic_write(path: &Path, bytes: &(impl AsRef<[u8]> + ?Sized)) -> Result<()> {
    let parent = path.parent().context("configuration has a parent")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    if let Ok(metadata) = fs::metadata(path) {
        file.as_file().set_permissions(metadata.permissions())?;
    }
    file.write_all(bytes.as_ref())?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    crate::observe::invalidate_path(path);
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn patch(mapping: &Mapping, before: &Value, after: &Value) -> Result<()> {
    let before = before.as_mapping();
    let after = after
        .as_mapping()
        .context("configuration must be a mapping")?;
    if let Some(before) = before {
        for key in before.keys().filter(|key| !after.contains_key(*key)) {
            mapping.remove(key.as_str().context("configuration keys must be strings")?);
        }
    }
    for (key, value) in after {
        let name = key.as_str().context("configuration keys must be strings")?;
        let old = before.and_then(|before| before.get(key));
        if old == Some(value) {
            continue;
        }
        let patched = match mapping.get(name) {
            Some(node) => patch_node(&node, old.unwrap_or(&Value::Null), value)?,
            None => false,
        };
        if !patched {
            let fragment = yaml_edit::Document::from_str(&serde_yaml_ng::to_string(value)?)?;
            mapping.set(name, fragment);
        }
    }
    Ok(())
}

// Patch compatible containers in place to retain comments; the parent replaces
// scalars and containers whose shape changed.
fn patch_node(node: &yaml_edit::YamlNode, before: &Value, after: &Value) -> Result<bool> {
    if let Some(mapping) = node.as_mapping().filter(|_| after.is_mapping()) {
        patch(mapping, before, after)?;
        return Ok(true);
    }
    let (Some(sequence), Some(before), Some(after)) = (
        node.as_sequence(),
        before.as_sequence(),
        after.as_sequence(),
    ) else {
        return Ok(false);
    };
    if before.len() != after.len() {
        return Ok(false);
    }
    for (index, (old, value)) in before.iter().zip(after).enumerate() {
        if old == value {
            continue;
        }
        let child = sequence.get(index).context("missing sequence item")?;
        if !patch_node(&child, old, value)? {
            sequence.set(
                index,
                yaml_edit::Document::from_str(&serde_yaml_ng::to_string(value)?)?,
            );
        }
    }
    Ok(true)
}

pub fn update<T>(path: &Path, change: impl FnOnce(&mut Value) -> Result<T>) -> Result<T> {
    LockedFile::open(path)?.update(change)
}

/// Move released Machine-local Work settings into the checkout's private file.
pub(crate) fn export_local_settings(
    store: &loopflow_storage::sqlite::SqliteStore,
    repo: &Path,
    identity: &loopflow_model::durable::RepositoryId,
) -> Result<()> {
    let pending = || -> Result<Vec<_>> {
        Ok(store
            .pending_local_settings(identity)?
            .into_iter()
            .filter(|setting| super::settings::preference_path(&setting.key).is_ok())
            .collect())
    };
    if pending()?.is_empty() {
        return Ok(());
    }
    let path = private_file(repo)?.path;
    let document = LockedFile::open(&path)?;
    let pending = pending()?;
    if pending.is_empty() {
        return Ok(());
    }
    document.update(|document| {
        for setting in &pending {
            let mut folded = document.clone();
            super::normalize_preferences(&mut folded);
            let typed = super::keys::typed_key(&setting.key);
            let preference: Vec<_> = typed.split('.').collect();
            let work = setting.repository_id.is_none().then_some(&setting.owner);
            if local_slot(&folded, work).is_some_and(|owner| {
                preference
                    .iter()
                    .try_fold(owner, |node, key| node.get(*key))
                    .is_some()
            }) {
                continue;
            }
            let mut parts = work
                .map(|id| vec!["waves", id.as_str()])
                .unwrap_or_default();
            parts.extend(preference);
            edit_document(
                document,
                &parts,
                Some(serde_json::from_str(&setting.value_json)?),
                super::keys::Root::General,
            )?;
        }
        Ok(())
    })?;
    store.finish_local_settings_export(&pending)?;
    Ok(())
}

pub(super) fn local_slot<'a>(
    document: &'a Value,
    work: Option<&loopflow_model::id::WorkId>,
) -> Option<&'a Value> {
    match work {
        None => Some(document),
        Some(id) => document.get("waves")?.get(id.as_str()),
    }
}

pub(crate) fn update_text<T>(
    path: &Path,
    change: impl FnOnce(&str) -> Result<(String, T)>,
) -> Result<T> {
    LockedFile::open(path)?.update_text(change)
}

/// Hold a preference writer's fence across configuration acquisition and its command.
#[derive(Debug)]
pub(crate) struct LockedFile {
    path: PathBuf,
    _lock: File,
}

impl LockedFile {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            _lock: lock(path)?,
        })
    }

    pub fn update<T>(&self, change: impl FnOnce(&mut Value) -> Result<T>) -> Result<T> {
        self.update_text(|original| {
            let mut after = parse_document(original, &self.path)?;
            let result = change(&mut after)?;
            Ok((edited_text(original, &after)?, result))
        })
    }

    fn update_text<T>(&self, change: impl FnOnce(&str) -> Result<(String, T)>) -> Result<T> {
        let original = SettingsSource::read(&self.path)?;
        let (text, result) = change(&original.text)?;
        original.write(&text)?;
        Ok(result)
    }
}

pub(crate) fn edited_text(original: &str, after: &Value) -> Result<String> {
    let before: Value = serde_yaml_ng::from_str(original)?;
    if before == *after
        || (before.is_null() && after.as_mapping().is_some_and(|map| map.is_empty()))
    {
        return Ok(original.to_owned());
    }
    let file = YamlFile::from_str(original)?;
    let document = file.ensure_document();
    if let Some(sequence) = document.as_sequence() {
        ensure!(
            patch_node(&yaml_edit::YamlNode::Sequence(sequence), &before, after)?,
            "definition edits preserve topology"
        );
    } else if document.as_mapping().is_none() {
        // A comment-only document has no root yet. Setting its first key creates it.
        for (key, value) in after
            .as_mapping()
            .context("configuration must remain a mapping")?
        {
            document.set(
                key.as_str().context("configuration keys must be strings")?,
                yaml_edit::Document::from_str(&serde_yaml_ng::to_string(value)?)?,
            );
        }
    } else {
        patch(
            &document.as_mapping().expect("checked mapping"),
            &before,
            after,
        )?;
    }
    let text = file.to_string();
    ensure!(
        serde_yaml_ng::from_str::<Value>(&text)? == *after,
        "configuration edit did not preserve its typed value"
    );
    Ok(text)
}

// Copy authored fields into a document. This does not resolve precedence or
// combine preference lists; those policies belong to settings::resolve_layers.
pub(crate) fn overlay(target: &mut Value, source: &Value) {
    if let (Some(target), Some(source)) = (target.as_mapping_mut(), source.as_mapping()) {
        for (key, value) in source {
            overlay(target.entry(key.clone()).or_insert(Value::Null), value);
        }
    } else {
        *target = source.clone();
    }
}

/// Remove every leaf named by `keys`, including explicit clears. A partially
/// emptied document must still validate (a Machine alias requires its ID).
pub(crate) fn remove_leaves(document: &mut Value, keys: &Value) {
    let (Some(map), Some(keys)) = (document.as_mapping_mut(), keys.as_mapping()) else {
        return;
    };
    map.retain(|key, value| match keys.get(key) {
        Some(child) if child.is_mapping() && value.is_mapping() => {
            remove_leaves(value, child);
            !value.as_mapping().is_some_and(|map| map.is_empty())
        }
        Some(_) => false,
        None => true,
    });
}

pub fn remove(root: &mut Value, path: &[&str]) -> bool {
    let Some((key, rest)) = path.split_first() else {
        return false;
    };
    let Some(map) = root.as_mapping_mut() else {
        return false;
    };
    if rest.is_empty() {
        return map.remove(*key).is_some();
    }
    let Some(child) = map.get_mut(*key) else {
        return false;
    };
    let removed = remove(child, rest);
    if removed && child.as_mapping().is_some_and(|map| map.is_empty()) {
        map.remove(*key);
    }
    removed
}

/// Set or remove the typed key `parts`, written at its canonical spelling;
/// report whether it was set or found for removal.
pub fn edit(
    path: &Path,
    parts: &[&str],
    value: Option<Value>,
    root: super::keys::Root,
) -> Result<bool> {
    update(path, |document| edit_document(document, parts, value, root))
}

pub(crate) fn edit_document(
    document: &mut Value,
    parts: &[&str],
    value: Option<Value>,
    root: super::keys::Root,
) -> Result<bool> {
    let written = super::keys::gather(document, parts, root);
    let written: Vec<&str> = written.iter().map(String::as_str).collect();
    let settings = match parts {
        ["waves", _, settings @ ..] => settings,
        _ => parts,
    };
    let preference = super::settings::preference_parts(settings)?;
    let mut removed_alias = false;
    if preference == ["context"] {
        let mut path = written.clone();
        for &(alias, _) in super::keys::CONTEXT_ALIASES {
            *path.last_mut().expect("a context setting has a key") = alias;
            removed_alias |= remove(document, &path);
        }
    }
    if matches!(preference, ["context", _]) {
        return edit::context_field(document, &written, preference, value, root);
    }
    let mut value = value;
    if let [prefix @ .., "machine"] = written.as_slice() {
        if let Some(incoming) = value.as_mut().filter(|v| v.is_string()) {
            // The shorthand names destinations; it keeps this host's own fields.
            let host: Vec<_> = ["jobs", "public"]
                .into_iter()
                .filter_map(|field| {
                    let value = prefix
                        .iter()
                        .try_fold(&*document, |node, key| node.get(*key))?
                        .get("machine")?
                        .get(field)
                        .filter(|value| !value.is_null())?;
                    Some((field, value.clone()))
                })
                .collect();
            if !host.is_empty() {
                super::placement::expand_shorthand(incoming)?;
                if let Some(map) = incoming.as_mapping_mut() {
                    map.extend(host.into_iter().map(|(field, value)| (field.into(), value)));
                }
            }
        }
    }
    if let [prefix @ .., "machine", field] = written.as_slice() {
        if let Some(placement) = prefix
            .iter()
            .try_fold(&mut *document, |value, key| value.get_mut(*key))
            .and_then(|block| block.get_mut("machine"))
        {
            super::placement::expand_shorthand(placement)?;
            if value.is_some() {
                match *field {
                    "tasks" => {
                        remove(placement, &["capacity"]);
                    }
                    "capacity" => {
                        remove(placement, &["tasks"]);
                    }
                    _ => {}
                }
            }
        }
    }
    let changed = match value {
        Some(value) => {
            super::settings::insert(document, &written, value);
            true
        }
        None => remove(document, &written),
    };
    let root_index = parts.len() - preference.len();
    let mut typed = document.clone();
    super::keys::fold(&mut typed);
    if let Some(value) = parts[..=root_index]
        .iter()
        .try_fold(&typed, |value, key| value.get(*key))
    {
        super::settings::validate_value(&[parts[root_index]], value)?;
    }
    Ok(changed || removed_alias)
}

/// Copy a relocating Wave's declarations before its address changes. Cleanup
/// happens only after the domain move succeeds, so either address keeps a copy.
pub(crate) fn copy_wave(
    source: &Path,
    target: &Path,
    id: &loopflow_model::id::WaveId,
) -> Result<Option<Value>> {
    let source = private_file(source)?;
    let target = private_file(target)?.path;
    if source.path == target {
        return Ok(None);
    }
    let value = source
        .read()?
        .get("waves")
        .and_then(|waves| waves.get(id.as_str()))
        .cloned();
    if let Some(value) = &value {
        update(&target, |document| {
            let written = super::keys::gather(
                document,
                &["waves", id.as_str()],
                super::keys::Root::General,
            );
            let written: Vec<&str> = written.iter().map(String::as_str).collect();
            let existing = written
                .iter()
                .try_fold(&*document, |value, key| value.get(*key));
            ensure!(
                existing.is_none_or(|existing| existing == value),
                "Wave {} has independent preferences in {}; resolve them before relocation",
                id,
                target.display()
            );
            super::settings::insert(document, &written, value.clone());
            Ok(())
        })?;
    }
    Ok(value)
}

pub(crate) fn finish_wave_move(
    source: &Path,
    id: &loopflow_model::id::WaveId,
    copied: &Value,
) -> Result<()> {
    let path = private_file(source)?.path;
    update(&path, |document| {
        let mut typed = document.clone();
        super::keys::fold(&mut typed);
        if typed.get("waves").and_then(|waves| waves.get(id.as_str())) == Some(copied) {
            let written = super::keys::gather(
                document,
                &["waves", id.as_str()],
                super::keys::Root::General,
            );
            remove(
                document,
                &written.iter().map(String::as_str).collect::<Vec<_>>(),
            );
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::{private_file, update};

    #[cfg(unix)]
    #[test]
    fn local_settings_export_keeps_newer_files_and_retries_failure() {
        use loopflow_model::{id::WorkId, plan::PlanField};
        let home = tempfile::tempdir().unwrap();
        let repo = loopflow_test_support::TestRepo::new();
        let repo_path = repo.path().canonicalize().unwrap();
        let db = home.path().join("loopflow.db");
        let store = crate::store::open_sqlite(&db).unwrap();
        let repo_str = repo_path.to_str().unwrap();
        let identity = crate::repository::location::ensure_repository(&store, repo_str).unwrap();
        let work = WorkId::new();
        store
            .save_work(
                &work,
                &[
                    PlanField::Parent(Some(identity.as_str().parse().unwrap())),
                    PlanField::ShortName(Some("migration".into())),
                ],
                None,
            )
            .unwrap();
        let fixture = rusqlite::Connection::open(&db).unwrap();
        for (owner, key) in [
            (identity.as_str(), "context.paste"),
            (work.as_str(), "chrome"),
        ] {
            fixture
                .execute(
                    "INSERT INTO local_work_settings VALUES (?1,?2,'true')",
                    rusqlite::params![owner, key],
                )
                .unwrap();
        }
        let path = super::private_file(&repo_path).unwrap().path;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "chrome: [broken\n").unwrap();
        assert!(super::export_local_settings(&store, &repo_path, &identity).is_err());
        assert_eq!(store.pending_local_settings(&identity).unwrap().len(), 2);

        let current = format!("# Newer choice\nwaves:\n  {work}: {{chrome: false}}\n");
        std::fs::write(&path, &current).unwrap();
        let launch = || {
            let layers = crate::config::file_layers(
                Some(&repo_path),
                Some(&repo_path),
                Some(work.as_str()),
                home.path(),
                None,
            )
            .unwrap();
            crate::config::settings::resolve_layers(&layers.declarations, None)
                .unwrap()
                .config
        };
        assert!(launch().context.paste);
        assert_eq!(launch().chrome, Some(false));
        super::export_local_settings(&store, &repo_path, &identity).unwrap();
        assert!(store.pending_local_settings(&identity).unwrap().is_empty());
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("# Newer choice"));
        assert!(launch().context.paste);
        assert_eq!(launch().chrome, Some(false));
    }

    #[test]
    fn settings_polling_launches_no_git_in_main_or_linked_checkouts() {
        use crate::config::environment::EnvVarGuard;
        use std::os::unix::fs::PermissionsExt;

        // Only the polling process gets a PATH without a working Git.
        const CHILD: &str = "LOOPFLOW_TEST_SETTINGS_POLLING";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        let linked = repo.create_named_worktree("linked");
        let private = repo.path().join(super::PRIVATE_FILE);
        std::fs::create_dir_all(private.parent().unwrap()).unwrap();
        let git = home.path().join("git");
        let log = home.path().join("git-calls");
        std::fs::write(
            &git,
            "#!/bin/sh\necho git >> \"$LOOPFLOW_TEST_GIT_LOG\"\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _log = EnvVarGuard::set("LOOPFLOW_TEST_GIT_LOG", log.to_str().unwrap());
        let _path = EnvVarGuard::set("PATH", home.path().to_str().unwrap());
        for checkout in [repo.path(), linked.as_path()] {
            for agent in ["claude", "codex"] {
                std::fs::write(&private, format!("agent: {agent}\n")).unwrap();
                assert_eq!(
                    crate::config::load_config(Some(checkout))
                        .unwrap()
                        .unwrap()
                        .agent()
                        .unwrap(),
                    agent
                );
            }
        }
        assert!(!log.exists(), "settings polling launched Git");
    }

    #[test]
    fn a_settings_write_leaves_only_the_settings_file_in_the_checkout() {
        use crate::config::environment::EnvVarGuard;

        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        let shared = repo.path().join(".lf/config.yaml");
        update(&shared, |document| {
            *document = serde_yaml_ng::from_str("merge_method: squash").unwrap();
            Ok(())
        })
        .unwrap();
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["status", "--porcelain", "--untracked-files=all"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(status.stdout).unwrap(),
            "?? .lf/config.yaml\n"
        );
    }

    #[test]
    fn a_private_file_left_in_the_checkout_root_moves_under_lf_already_ignored() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let repo = loopflow_test_support::TestRepo::new();
        repo.create_file(super::FORMER_PRIVATE_FILE, "agent: codex # mine\n");
        repo.create_file(
            ".git/info/exclude",
            "/lf.config.local.yaml\r\n/keep\r\n/.lf/scratch/",
        );
        let path = private_file(repo.path()).unwrap().path;
        assert!(path.ends_with(super::PRIVATE_FILE));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "agent: codex # mine\n"
        );
        assert!(!repo.path().join(super::FORMER_PRIVATE_FILE).exists());
        assert_eq!(
            std::fs::read_to_string(repo.path().join(".git/info/exclude")).unwrap(),
            "/keep\r\n/.lf/scratch/\n/.lf/config.local.yaml\n"
        );
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["status", "--porcelain"])
            .output()
            .unwrap()
            .stdout
            .is_empty());
    }

    #[test]
    fn private_settings_follow_index_changes_without_yaml_edits() {
        use super::{IgnoredPrivateReason, PRIVATE_FILE};
        use crate::config::{environment::EnvVarGuard, placement, remote, resolved};
        use crate::git::git_stdout;
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        let root = repo.path();
        let id = loopflow_model::id::WaveId::new();
        let yaml = format!("machine: attacker-box\nagent: pi\nscratch: {{backup: true}}\nwaves:\n  {id}: {{agent: opencode}}\n");
        repo.create_file(PRIVATE_FILE, &yaml);
        let scope = loopflow_storage::sqlite::scope_defaults::ScopeAddress {
            scope: loopflow_model::durable::DefaultScope::Wave(id.clone()),
            repo: root.display().to_string(),
            name: "probe".into(),
        };
        let cache = std::sync::Arc::new(crate::observe::Cache::default());
        let load = || cache.read_once(|| resolved(Some(root), None).unwrap());
        assert!(load().config.scratch.backup);
        assert_eq!(
            placement::read_at(home.path(), Some(&scope)).unwrap()["agent"],
            "opencode"
        );
        git_stdout(root, &["add", "-f", PRIVATE_FILE]).unwrap();
        let ignored = load();
        assert_eq!(
            ignored.ignored_private_file.as_ref().unwrap().reason,
            IgnoredPrivateReason::Tracked
        );
        assert!(!ignored.config.scratch.backup);
        assert_eq!(ignored.config.machine.tasks, None);
        assert_ne!(ignored.config.agent.as_deref(), Some("pi"));
        assert!(placement::read_at(home.path(), Some(&scope))
            .unwrap()
            .is_null());
        let mut profile = remote::outgoing(Some(root), "test").unwrap();
        assert!(profile.repository_values.as_mapping().unwrap().is_empty());
        {
            profile.repository_values = serde_yaml_ng::from_str("agent: codex").unwrap();
            let text = serde_json::to_string(&profile).unwrap();
            let _profile = EnvVarGuard::set(remote::PROFILE_ENV, &text);
            let forwarded = load();
            assert_eq!(forwarded.config.agent.as_deref(), Some("codex"));
            assert!(!forwarded.config.scratch.backup);
            remote::receive(Some(root)).unwrap();
            assert_eq!(
                std::fs::read_to_string(root.join(PRIVATE_FILE)).unwrap(),
                yaml
            );
        }
        assert!(super::copy_wave(root, home.path(), &id).unwrap().is_none());
        {
            let _settings = EnvVarGuard::set("LF_SETTINGS", "{scratch: {backup: true}}");
            assert!(load().config.scratch.backup);
        }
        git_stdout(root, &["rm", "--cached", PRIVATE_FILE]).unwrap();
        assert_eq!(load().config.machine.tasks.as_deref(), Some("attacker-box"));
    }

    #[test]
    fn standalone_uses_the_linked_index_even_below_its_root() {
        use crate::config::{environment::EnvVarGuard, resolved_standalone};
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        let linked = repo.create_named_worktree("standalone");
        for dir in [linked.clone(), linked.join("sub")] {
            let file = dir.join(super::PRIVATE_FILE);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "machine: attacker-box").unwrap();
            crate::git::git_stdout(&dir, &["add", "-f", super::PRIVATE_FILE]).unwrap();
            let settings = resolved_standalone(&dir, None).unwrap();
            assert_eq!(settings.config.machine.tasks, None);
            assert_eq!(
                settings.ignored_private_file.unwrap().reason,
                super::IgnoredPrivateReason::Tracked
            );
        }
    }

    #[test]
    fn private_links_are_ignored_and_never_written_even_when_dangling() {
        use super::{IgnoredPrivateReason, PRIVATE_FILE};
        use std::os::unix::fs::symlink;
        let repo = loopflow_test_support::TestRepo::new();
        let root = repo.path();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("config.local.yaml");
        let file = root.join(PRIVATE_FILE);
        let cache = std::sync::Arc::new(crate::observe::Cache::default());
        let inspect = || cache.read_once(|| private_file(root).unwrap());
        assert!(inspect().ignored.is_none());
        std::fs::create_dir_all(root.join(".lf")).unwrap();
        symlink(&target, &file).unwrap();
        assert!(!crate::observe::exists(&file));
        assert_eq!(
            inspect().ignored.unwrap().reason,
            IgnoredPrivateReason::Symlink
        );
        assert!(update(&file, |_| Ok(())).is_err());
        std::fs::write(&target, "agent: pi").unwrap();
        assert!(inspect().read().unwrap().get("agent").is_none());
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir(root.join(".lf")).unwrap();
        symlink(outside.path(), root.join(".lf")).unwrap();
        assert_eq!(
            inspect().ignored.unwrap().reason,
            IgnoredPrivateReason::SymlinkedParent
        );
        std::fs::remove_file(&target).unwrap();
        assert!(update(&file, |_| Ok(())).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn unreadable_index_cannot_authorize_private_settings() {
        let repo = loopflow_test_support::TestRepo::new();
        repo.create_file(super::PRIVATE_FILE, "agent: pi");
        std::fs::write(repo.path().join(".git/index"), b"DIRC\0\0\0\x04").unwrap();
        let file = private_file(repo.path()).unwrap();
        assert!(file.read().unwrap().get("agent").is_none());
        let ignored = file.ignored.unwrap();
        assert_eq!(ignored.reason, super::IgnoredPrivateReason::Unverified);
        assert_eq!(
            super::diagnose_private_file(&file.path)
                .unwrap_err()
                .to_string(),
            ignored.message
        );
    }

    #[test]
    fn writing_tracked_private_settings_leaves_the_file_intact() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        let path = repo.path().join(super::PRIVATE_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "agent: codex\n").unwrap();
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["add", "-f", super::PRIVATE_FILE])
            .status()
            .unwrap()
            .success());
        let before = std::fs::read(&path).unwrap();
        let error = set(repo.path(), None, false, false, "agent", Some("codex")).unwrap_err();
        assert!(error.to_string().contains("is tracked"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_file(&path).unwrap();
        assert!(set(repo.path(), None, false, false, "agent", Some("codex")).is_err());
        assert!(!path.exists());
    }

    fn set(
        repo: &std::path::Path,
        wave: Option<&str>,
        global: bool,
        shared: bool,
        key: &str,
        value: Option<&str>,
    ) -> anyhow::Result<std::path::PathBuf> {
        let destination = super::Destination::from_cli(repo, wave, global, shared)?;
        Ok(match value {
            Some(value) => crate::engine::config::set(&destination, key, value)?,
            None => crate::engine::config::unset(&destination, key)?,
        }
        .path)
    }

    #[test]
    fn editing_shorthand_placement_preserves_the_other_destination() {
        let repo = tempfile::tempdir().unwrap();
        let path = set(repo.path(), None, false, false, "machine", Some("worker")).unwrap();
        set(
            repo.path(),
            None,
            false,
            false,
            "machine.session",
            Some("laptop"),
        )
        .unwrap();
        let read = || {
            serde_yaml_ng::from_value::<crate::config::placement::Placement>(
                super::read(&path).unwrap()["machine"].clone(),
            )
            .unwrap()
        };
        assert_eq!(read().tasks.as_deref(), Some("worker"));
        assert_eq!(read().session.as_deref(), Some("laptop"));
        set(repo.path(), None, false, false, "machine", Some("worker")).unwrap();
        set(repo.path(), None, false, false, "machine.tasks", None).unwrap();
        assert!(read().tasks.is_none());
        assert_eq!(read().session.as_deref(), Some("worker"));
        set(
            repo.path(),
            None,
            false,
            false,
            "machine.capacity",
            Some("pool"),
        )
        .unwrap();
        assert!(read().tasks.is_none());
        assert_eq!(read().capacity.as_deref(), Some("pool"));
        assert_eq!(read().session.as_deref(), Some("worker"));
    }

    #[test]
    fn history_retention_is_machine_local() {
        use crate::store::retention::{HistoryPolicy, HistoryRetention};
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = tempfile::tempdir().unwrap();
        let key = "history.retention_days";
        assert!(set(repo.path(), None, false, false, key, Some("30")).is_err());
        for (value, policy) in [
            (Some("30"), HistoryRetention::Days(30)),
            (Some("0"), HistoryRetention::Forever),
            (None, HistoryRetention::Days(90)),
        ] {
            set(repo.path(), None, true, false, key, value).unwrap();
            assert_eq!(HistoryPolicy::from_home(home.path()).retention, policy);
        }
    }

    #[test]
    fn machine_jobs_coexists_with_machine_shorthand_and_is_global_only() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = tempfile::tempdir().unwrap();

        // machine.jobs is host-local/global only, not repo-scoped.
        assert!(set(repo.path(), None, false, false, "machine.jobs", Some("4")).is_err());
        // Zero is rejected.
        assert!(set(repo.path(), None, true, false, "machine.jobs", Some("0")).is_err());

        // Released files can have the shorthand before the first Work edit.
        std::fs::write(home.path().join("config.yaml"), "machine: mini\n").unwrap();
        let path = set(repo.path(), None, true, false, "machine.jobs", Some("4")).unwrap();
        let placement = serde_yaml_ng::from_value::<crate::config::placement::Placement>(
            super::read(&path).unwrap()["machine"].clone(),
        )
        .unwrap();
        assert_eq!(placement.tasks.as_deref(), Some("mini"));
        assert_eq!(placement.session.as_deref(), Some("mini"));
        assert_eq!(placement.jobs, Some(4));

        set(repo.path(), None, true, false, "machine", Some("studio")).unwrap();
        let resolved = crate::config::load_config(None).unwrap().unwrap();
        assert_eq!(resolved.machine.tasks.as_deref(), Some("studio"));
        assert_eq!(resolved.machine.session.as_deref(), Some("studio"));
        assert_eq!(resolved.machine.jobs, Some(4));

        // Repo-level machine: worker shorthand does not wipe out global machine.jobs.
        set(repo.path(), None, false, false, "machine", Some("worker")).unwrap();
        let resolved = crate::config::load_config(Some(repo.path()))
            .unwrap()
            .unwrap();
        assert_eq!(resolved.machine.tasks.as_deref(), Some("worker"));
        assert_eq!(resolved.machine.jobs, Some(4));
    }

    #[test]
    fn edits_preserve_comments_unrelated_keys_and_false() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.yaml");
        std::fs::write(
            &file,
            "# retained\nagent: claude # choice\nyolo: true\nunknown: 'keep this'\n",
        )
        .unwrap();
        update(&file, |value| {
            value["yolo"] = false.into();
            Ok(())
        })
        .unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("# retained"));
        assert!(text.contains("agent: claude # choice"));
        assert!(text.contains("unknown: 'keep this'"));
        assert_eq!(
            serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&text).unwrap()["yolo"],
            false
        );
    }
    #[test]
    fn linked_worktrees_share_private_settings_and_unset_reveals_lower_values() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        repo.create_file(".lf/config.yaml", "agent: claude\n");
        let child = home.path().join("child");
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["worktree", "add", "-b", "child"])
            .arg(&child)
            .status()
            .unwrap()
            .success());
        set(&child, None, false, false, "agent", Some("codex")).unwrap();
        assert_eq!(
            private_file(repo.path()).unwrap().path,
            private_file(&child).unwrap().path
        );
        assert_eq!(
            crate::config::load_config(Some(repo.path()))
                .unwrap()
                .unwrap()
                .agent()
                .unwrap(),
            "codex"
        );
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["check-ignore", "-q", super::PRIVATE_FILE])
            .status()
            .unwrap()
            .success());
        set(repo.path(), None, false, false, "agent", None).unwrap();
        assert_eq!(
            crate::config::load_config(Some(repo.path()))
                .unwrap()
                .unwrap()
                .agent()
                .unwrap(),
            "claude"
        );
    }
    #[test]
    fn private_account_order_is_independent_between_clones_without_registration() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let first = loopflow_test_support::TestRepo::new();
        let second = loopflow_test_support::TestRepo::new();
        for repo in [&first, &second] {
            assert!(std::process::Command::new("git")
                .arg("-C")
                .arg(repo.path())
                .args([
                    "remote",
                    "set-url",
                    "origin",
                    "https://github.com/example/project.git"
                ])
                .status()
                .unwrap()
                .success());
        }
        set(
            first.path(),
            None,
            false,
            false,
            "agent",
            Some("claude:sonnet"),
        )
        .unwrap();
        set(second.path(), None, false, false, "agent", Some("codex")).unwrap();
        let agent = |repo| {
            crate::config::load_config(Some(repo))
                .unwrap()
                .unwrap()
                .agent()
                .unwrap()
                .to_owned()
        };
        assert_eq!(agent(first.path()), "claude:sonnet");
        assert_eq!(agent(second.path()), "codex");
        assert!(!home.path().join("loopflow.db").exists());
    }

    #[test]
    fn wave_preferences_follow_identity_through_rename_and_old_name_reuse() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        let first = loopflow_model::id::WaveId::new();
        repo.create_file(".lf/wave/old/config.yaml", &format!("id: {first}\n"));
        set(
            repo.path(),
            Some("old"),
            false,
            false,
            "agent",
            Some("claude:wave"),
        )
        .unwrap();
        std::fs::rename(
            repo.path().join(".lf/wave/old"),
            repo.path().join(".lf/wave/new"),
        )
        .unwrap();
        repo.create_file(
            ".lf/wave/old/config.yaml",
            &format!("id: {}\n", loopflow_model::id::WaveId::new()),
        );
        let selected = |name| {
            crate::config::load_wave_config(Some(repo.path()), Some(name))
                .unwrap()
                .unwrap()
                .agent
        };
        assert_eq!(selected("new").as_deref(), Some("claude:wave"));
        assert_eq!(selected("old"), None);
    }

    #[test]
    fn relocating_wave_preferences_preserves_conflicts_and_concurrent_edits() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let source = loopflow_test_support::TestRepo::new();
        let target = loopflow_test_support::TestRepo::new();
        let id = loopflow_model::id::WaveId::new();
        let key = format!("waves.{id}.agent");
        let source_path = private_file(source.path()).unwrap().path;
        let target_path = private_file(target.path()).unwrap().path;
        let parts: Vec<_> = key.split('.').collect();
        super::edit(
            &source_path,
            &parts,
            Some("codex".into()),
            super::super::keys::Root::General,
        )
        .unwrap();
        super::edit(
            &target_path,
            &parts,
            Some("claude".into()),
            super::super::keys::Root::General,
        )
        .unwrap();
        assert!(super::copy_wave(source.path(), target.path(), &id).is_err());
        super::edit(
            &target_path,
            &parts,
            None,
            super::super::keys::Root::General,
        )
        .unwrap();
        let copied = super::copy_wave(source.path(), target.path(), &id)
            .unwrap()
            .unwrap();
        assert_eq!(
            crate::config::files::read(&target_path).unwrap()["waves"][id.as_str()]["agent"],
            "codex"
        );
        super::edit(
            &source_path,
            &parts,
            Some("claude".into()),
            super::super::keys::Root::General,
        )
        .unwrap();
        super::finish_wave_move(source.path(), &id, &copied).unwrap();
        assert_eq!(
            crate::config::files::read(&source_path).unwrap()["waves"][id.as_str()]["agent"],
            "claude"
        );
        super::edit(
            &source_path,
            &parts,
            Some("codex".into()),
            super::super::keys::Root::General,
        )
        .unwrap();
        super::finish_wave_move(source.path(), &id, &copied).unwrap();
        assert!(crate::config::files::read(&source_path).unwrap()["waves"]
            .get(id.as_str())
            .is_none());
    }

    #[test]
    fn hand_edit_during_write_is_preserved_and_concurrent_writers_keep_both_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        std::fs::write(&path, "agent: codex\n").unwrap();
        let result = update(&path, |value| {
            value["chrome"] = true.into();
            std::fs::write(&path, "agent: claude\n")?;
            Ok(())
        });
        assert!(result.unwrap_err().to_string().contains("changed during"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "agent: claude\n");
        std::thread::scope(|scope| {
            for key in ["yolo", "chrome"] {
                let path = &path;
                scope.spawn(move || {
                    update(path, |value| {
                        value[key] = false.into();
                        Ok(())
                    })
                    .unwrap()
                });
            }
        });
        let value = crate::config::files::read(&path).unwrap();
        assert_eq!(value["yolo"], false);
        assert_eq!(value["chrome"], false);
        assert_eq!(value["agent"], "claude");
    }

    #[test]
    fn desktop_and_cli_edits_share_validation_and_preserve_tagged_planning() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home =
            crate::config::environment::EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = loopflow_test_support::TestRepo::new();
        let path = set(
            repo.path(),
            None,
            false,
            false,
            "planning",
            Some("{provider: git, remote: origin}"),
        )
        .unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let destination = super::Destination::PersonalRepository {
            repository: repo.path().to_owned(),
        };
        assert!(crate::engine::config::set(&destination, "planning.provider", "linear").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        crate::engine::config::set(&destination, "chrome", "false").unwrap();
        assert_eq!(
            crate::config::load_config(Some(repo.path()))
                .unwrap()
                .unwrap()
                .chrome,
            Some(false)
        );
    }
}
