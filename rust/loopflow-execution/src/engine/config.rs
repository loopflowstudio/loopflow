//! The `config` namespace: the typed settings catalogue, what a scope's
//! settings resolve to, and the files that declare them. The CLI (`lf config
//! catalog|settings|get|set|unset|explain`) and the server's `config.*` kinds
//! call these functions; Desktop's Settings and Appearance panes use them
//! through the server.
pub mod promotion;
mod scope;
mod theme;
pub use scope::{scope, Authored, Scope, ScopeFile, ScopeTarget, Slot};
pub use theme::{ChosenThemeFile, ThemeFileSource};

use anyhow::{Context, Result};
use serde::Serialize;
use serde_yaml_ng::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use loopflow_model::contract::{AgentOrder, ConfigExplain, SkillRoute};
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::WorkSettings;

use crate::config::catalog::Definition;
use crate::config::files::{self, edit, Destination, IgnoredPrivateFile, ResolvedDestination};
use crate::config::settings::{EffectiveSetting, ResolvedSettings};
use crate::graph::Skill;
use crate::repository::CanonicalRepo;
use crate::store::read_existing_registry;
use crate::work_context::WorkContextWalk;

/// `config.catalog`: every typed setting, its schema and its policies.
pub fn catalog() -> Vec<&'static Definition> {
    crate::config::catalog::definitions()
}

pub fn checked_edit(
    destination: &Destination,
    key: &str,
    expected: &[edit::Entry],
    change: &edit::Change,
) -> Result<edit::Applied> {
    let address = destination.editable()?;
    validate_edit(&address, key)?;
    address.apply(key, expected, change)
}

/// Render the exact YAML patch the checked edit would write.
pub fn preview_edit(
    destination: &Destination,
    key: &str,
    expected: &[edit::Entry],
    change: &edit::Change,
) -> Result<String> {
    let address = destination.editable()?;
    validate_edit(&address, key)?;
    let mut document = edit::Document::read(&address)?;
    edit::Setting::catalogued(&address, key).prepare(&mut document.value, expected, change)?;
    Ok(edit::preview(
        &document.original.text,
        &document.edited_text()?,
    ))
}

fn validate_edit(address: &ResolvedDestination, key: &str) -> Result<()> {
    crate::config::settings::validate_scope(key, address.source, address.scope)?;
    let typed = crate::config::keys::typed_key(key);
    let preference = crate::config::settings::preference_path(&typed)?.join(".");
    let definition = crate::config::catalog::definition(&preference).expect("validated key");
    anyhow::ensure!(
        definition.key == preference,
        "select the catalog key {}",
        definition.canonical_key()
    );
    Ok(())
}

/// `config.get`: the declaration of `key` at `destination`, null when none.
/// Every `key` here is a canonical path or one of its shorthands
/// (`config::keys`); the declaration reports the canonical one.
pub fn get(destination: &Destination, key: &str) -> Result<Declaration> {
    declared(destination, key, SettingEdit::Get)
}

/// `config.set`: declare `key` at `destination`; `value` is YAML.
pub fn set(destination: &Destination, key: &str, value: &str) -> Result<Declaration> {
    declared(destination, key, SettingEdit::Set(value))
}

/// Replace a Skill pin with a preference, or clear both to inherit.
pub fn prefer(destination: &Destination, skill: &str, agent: Option<&str>) -> Result<Declaration> {
    let value = agent.map(serde_json::to_string).transpose()?;
    declared(
        destination,
        &format!("skill.{skill}.default_agent"),
        SettingEdit::SkillPreference(value.as_deref()),
    )
}

/// `config.unset`: remove `key`'s declaration at `destination`, so other
/// sources choose.
pub fn unset(destination: &Destination, key: &str) -> Result<Declaration> {
    declared(destination, key, SettingEdit::Unset)
}

/// Work is addressed by ID alone, so no checkout chooses its declaration.
fn declared(destination: &Destination, key: &str, edit: SettingEdit<'_>) -> Result<Declaration> {
    match destination {
        Destination::Work { work_id } => {
            work_declaration(Path::new("/"), Some(work_id.as_str()), false, key, edit)
        }
        _ => destination_declaration(destination, key, edit),
    }
}

/// The effective settings of one selection: general, or a skill and its
/// Graph occurrence, each with every source's candidate.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Inspection {
    #[serde(deserialize_with = "Option::deserialize")]
    pub agent_order: Option<AgentOrder>,
    pub ignored_private_file: Option<IgnoredPrivateFile>,
    pub skill: Option<String>,
    pub occurrence: Option<crate::config::settings::OccurrenceSettings>,
    pub settings: BTreeMap<String, EffectiveSetting>,
}

/// The terminal also reports any private file ignored while resolving the table.
#[derive(Debug)]
pub struct Routes {
    pub routes: BTreeMap<String, SkillRoute>,
    pub ignored_private_file: Option<IgnoredPrivateFile>,
}

pub fn routes(destination: &Destination) -> Result<Routes> {
    use crate::config::{settings, FileLayers};
    use crate::skills::catalog::SkillCatalog;

    let outside = settings::outside()?;
    let (checkout, layers) = if let Destination::Work { work_id } = destination {
        let work = SelectedWork::load(Path::new("/"), work_id.as_str(), false)?;
        let layers = FileLayers::for_work(
            work.checkout.as_deref(),
            work.repository.as_deref(),
            &work.lineage,
            &outside,
        )?;
        (work.checkout, layers)
    } else {
        let repo = destination_checkout(destination);
        let layers = FileLayers::for_checkout(
            repo.as_deref(),
            repo.as_deref(),
            destination.wave(),
            &outside,
        )?;
        (repo, layers)
    };
    let catalog = SkillCatalog::discover(checkout.as_deref())?;
    let mut routes = BTreeMap::new();
    for entry in catalog.entries() {
        let route = catalog
            .load_source(entry)
            .and_then(|skill| {
                let resolved =
                    settings::resolve_with(&layers.declarations, Some(&skill), &outside)?;
                Ok(match resolved.config.agent_order()? {
                    Some(agent_order) => SkillRoute::Resolved {
                        agent_order,
                        source: resolved.agent_source(),
                    },
                    None => SkillRoute::Unselected,
                })
            })
            .unwrap_or_else(|error| SkillRoute::Invalid {
                error: error.to_string(),
            });
        routes.insert(entry.name.clone(), route);
    }
    Ok(Routes {
        routes,
        ignored_private_file: layers.ignored_private_file,
    })
}

fn destination_checkout(destination: &Destination) -> Option<PathBuf> {
    destination
        .repository()
        .map(|repo| crate::git::worktree_root(repo).unwrap_or_else(|_| repo.to_owned()))
}

/// Resolve the same target and position as a launch at this destination.
pub fn explain(destination: &Destination, key: &str) -> Result<ConfigExplain> {
    Ok(explain_with_context(destination, key)?.setting)
}

/// Checkout diagnostics accompany human output without changing config.explain.
#[derive(Debug)]
pub struct Explanation {
    pub setting: ConfigExplain,
    pub missing_checkout: Option<WorkId>,
    pub ignored_private_file: Option<IgnoredPrivateFile>,
}

pub fn explain_with_context(destination: &Destination, key: &str) -> Result<Explanation> {
    if let Destination::Work { work_id } = destination {
        return explain_work(Path::new("/"), work_id.as_str(), key);
    }
    let repo = destination_checkout(destination);
    let home = crate::store::lf_home_dir();
    let (preference, skill) = explain_target(repo.as_deref().unwrap_or(&home), key)?;
    let resolved = crate::config::resolved(repo.as_deref(), destination.wave())?;
    let explained = match skill.as_ref() {
        Some(skill) => crate::config::settings::resolve(&resolved.config, Some(skill))?
            .explain(&preference, Some(skill))?,
        None => resolved.explain(&preference, None)?,
    };
    Ok(Explanation {
        setting: finish_explanation(explained, key, &preference, &home)?,
        missing_checkout: None,
        ignored_private_file: resolved.ignored_private_file.clone(),
    })
}

/// Resolve the selected Work's lineage and checkout, if this Machine has one.
/// A missing checkout is reported separately from the unchanged explain DTO.
pub fn explain_work(directory: &Path, address: &str, key: &str) -> Result<Explanation> {
    let work = SelectedWork::load(directory, address, false)?;
    let home = crate::store::lf_home_dir();
    let (preference, skill) = explain_target(work.checkout.as_deref().unwrap_or(&home), key)?;
    let missing = work
        .lineage
        .iter()
        .find(|item| item.is_repository() && work.checkout.is_none())
        .map(|item| item.id.clone());
    let resolved = crate::config::resolved_with_work_settings(
        work.checkout.as_deref(),
        work.repository.as_deref(),
        &work.lineage,
        skill.as_ref(),
    )?;
    let explained = resolved.explain(&preference, skill.as_ref())?;
    Ok(Explanation {
        setting: finish_explanation(explained, key, &preference, &home)?,
        missing_checkout: missing,
        ignored_private_file: resolved.ignored_private_file,
    })
}

fn finish_explanation(
    mut explained: ConfigExplain,
    key: &str,
    preference: &str,
    home: &Path,
) -> Result<ConfigExplain> {
    if matches!(preference, "machine.tasks" | "machine.session") {
        if let Some(reference) = explained.value.as_ref().and_then(serde_json::Value::as_str) {
            // Keep literal declarations in the layers, but report the same
            // effective Machine ID as placement.
            let id = crate::config::placement::machine_id(home, reference)?;
            explained.value = Some(serde_json::Value::String(id.to_string()));
        }
    }
    explained.key = key.to_owned();
    Ok(explained)
}

fn explain_target(directory: &Path, key: &str) -> Result<(String, Option<Skill>)> {
    let (preference, target) = ScopeTarget::from_key(key)?;
    let skill = match target {
        ScopeTarget::Step { graph, step } => {
            let mut steps = graph_steps(directory, &graph, Some(&step))?;
            anyhow::ensure!(steps.len() == 1, "select one occurrence in {graph}");
            steps.pop()
        }
        _ => target.skill(Some(directory))?,
    };
    Ok((preference, skill))
}

/// The same theme declaration read by the phone, with its exact slot for Desktop edits.
#[derive(Debug, Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ThemeDeclaration {
    #[serde(flatten)]
    pub declaration: Declaration,
    pub entries: Vec<edit::Entry>,
    pub themes: Vec<ChosenThemeFile>,
}

/// `config.theme`: read or set the personal global theme.
pub fn theme(value: Option<&str>) -> Result<ThemeDeclaration> {
    let address = Destination::PersonalGlobal {}.resolve()?;
    if let Some(value) = value {
        let parsed = crate::config::settings::parse_value("theme", value)?;
        crate::config::files::edit(
            &address.file.path,
            &["theme"],
            Some(parsed),
            crate::config::keys::Root::General,
        )?;
    }
    let raw = address.read()?;
    let entries = edit::Setting::catalogued(&address, "theme").entries(&raw)?;
    let value = raw.get("theme").cloned().unwrap_or(Value::Null);
    Ok(ThemeDeclaration {
        themes: theme::chosen_files(value.as_str()),
        declaration: Declaration {
            key: "theme".into(),
            value,
            path: address.file.path,
            lifecycle: crate::config::catalog::definition("theme")
                .expect("theme is catalogued")
                .lifecycle,
        },
        entries,
    })
}

/// `config.settings`: the effective settings at `directory` for a Wave, a
/// skill or one Graph step, with each value's sources.
pub fn settings(
    directory: &Path,
    wave: Option<&str>,
    skill: Option<&str>,
    graph: Option<&str>,
    step: Option<&str>,
) -> Result<Vec<Inspection>> {
    let repo = crate::repo::working_directory_in(directory)?;
    inspect(&repo, wave, skill, graph, step)
}

#[derive(Debug, Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Declaration {
    pub path: PathBuf,
    pub key: String,
    /// The YAML declaration, as JSON.
    #[schemars(with = "serde_json::Value")]
    pub value: Value,
    pub lifecycle: crate::config::catalog::Lifecycle,
}

#[derive(Debug, Clone, Copy)]
pub enum SettingEdit<'a> {
    Get,
    Set(&'a str),
    Unset,
    /// Matrix edits replace a Skill preference and remove its pin together.
    SkillPreference(Option<&'a str>),
}

impl<'a> SettingEdit<'a> {
    fn value(self) -> Option<&'a str> {
        match self {
            Self::Set(value) => Some(value),
            Self::SkillPreference(value) => value,
            Self::Get | Self::Unset => None,
        }
    }

    fn pin_to_clear<'b>(self, parts: &[&'b str]) -> Result<Option<Vec<&'b str>>> {
        if !matches!(self, Self::SkillPreference(_)) {
            return Ok(None);
        }
        let setting = match parts {
            ["waves", _, setting @ ..] => setting,
            _ => parts,
        };
        let ["skills", _, "default_agent"] = setting else {
            anyhow::bail!("expected a Skill preference");
        };
        let mut pin = parts.to_vec();
        *pin.last_mut().expect("a preference has a key") = "agent";
        Ok(Some(pin))
    }

    fn is_write(self) -> bool {
        !matches!(self, Self::Get)
    }
}

pub fn select_checkout_work(repo: &Path, address: &str) -> Result<WorkId> {
    WorkContextWalk::load(Some(repo), &[address], &crate::store::lf_home_dir())?
        .matched_work()
        .map(|work| work.id.clone())
        .ok_or_else(|| anyhow::anyhow!("Work {address:?} is not registered in this repository"))
}

pub fn work_label(id: &WorkId) -> String {
    if id == &WorkId::personal_root() {
        return "My Work".into();
    }
    let work = read_existing_registry()
        .ok()
        .flatten()
        .and_then(|store| store.sqlite.work_by_id(id).ok().flatten());
    match work {
        Some(work) if work.is_repository() && !work.title.is_empty() => work.title,
        Some(work) => work.identifier,
        None => id.to_string(),
    }
}

struct SelectedWork {
    lineage: Vec<WorkSettings>,
    /// Tracked settings follow a linked checkout. Private settings belong to the registered path.
    checkout: Option<PathBuf>,
    repository: Option<PathBuf>,
}

impl SelectedWork {
    fn load(directory: &Path, address: &str, import_legacy: bool) -> Result<Self> {
        let current = crate::repository::containing(directory)?;
        let channel = current.as_ref().map(ToString::to_string);
        let checkout = current
            .as_ref()
            .and_then(|_| crate::git::worktree_root(directory).ok());
        let select = || -> Result<_> {
            let Some(store) = read_existing_registry()? else {
                return Ok(None);
            };
            let id = store.sqlite.select_work_anywhere(
                channel.as_deref(),
                checkout.as_deref(),
                address,
            )?;
            Ok(id.map(|id| (store.sqlite, id)))
        };
        let mut selected = select()?;
        if let Some(repo) = current.as_ref().filter(|_| import_legacy) {
            if import_work_settings(repo, address, selected.as_ref().map(|(_, id)| id))? {
                selected = select()?;
            }
        }
        let (store, id) =
            selected.with_context(|| format!("Work {address:?} is not registered"))?;
        let lineage = store
            .work_settings_for(&[&id])?
            .remove(&id)
            .with_context(|| format!("Work {id} is not registered"))?;
        let repository_id = lineage.iter().find_map(|work| work.repository_id.as_ref());
        let repository = match repository_id {
            Some(id) => store
                .repository_path(id)?
                .map(PathBuf::from)
                .filter(|path| crate::observe::is_dir(path)),
            None => None,
        };
        let checkout = match current {
            Some(repo)
                if repository.as_deref() == Some(repo.as_path())
                    && store.repository_id(&repo.to_string())?.as_ref() == repository_id =>
            {
                checkout
            }
            _ => repository.clone(),
        };
        Ok(Self {
            lineage,
            checkout,
            repository,
        })
    }
}

fn work_address(
    repository: Option<&Path>,
    saved: Option<&WorkSettings>,
    local: bool,
) -> Result<ResolvedDestination> {
    use crate::config::files;
    use crate::config::settings::{work_locator, SettingScope};
    use crate::config::ConfigSource;
    let work = saved
        .filter(|work| !work.is_repository())
        .map(|work| &work.id);
    Ok(ResolvedDestination {
        repository: repository.map(Path::to_owned),
        wave: work.map(ToString::to_string),
        prefix: if local {
            work.map(|id| vec!["waves".into(), id.to_string()])
                .unwrap_or_default()
        } else {
            vec![]
        },
        source: ConfigSource::Personal,
        scope: if saved.is_some_and(|work| work.id == WorkId::personal_root()) {
            SettingScope::Global
        } else if work.is_some() {
            SettingScope::Work
        } else {
            SettingScope::Repository
        },
        file: if local {
            files::private_file(
                repository.context("this Work has no repository checkout on this Machine")?,
            )?
        } else {
            files::SettingsFile::trusted(
                saved
                    .map(|work| work_locator(&work.id))
                    .unwrap_or_else(|| PathBuf::from("work_settings")),
            )
        },
    })
}

/// Bootstrap only on a write. Read-only settings can still resolve files on a released checkout.
fn import_work_settings(
    repo: &CanonicalRepo,
    address: &str,
    selected: Option<&WorkId>,
) -> Result<bool> {
    let home = crate::store::lf_home_dir();
    let main = repo.as_path();
    let walk = WorkContextWalk::load(Some(main), &[address], &home)?;
    if selected.is_some_and(|id| walk.matched_work().is_none_or(|work| &work.id != id)) {
        return Ok(false);
    }
    let fallback;
    let name = match walk.repo_relative_wave_path() {
        Some(path) => path,
        None if loopflow_storage::work::wave::wave_path_prefixes(address).is_some() => {
            fallback = crate::config::files::wave_name(main, address)?;
            &fallback
        }
        None => return Ok(false),
    };
    if !crate::work::wave::config::legacy_directory(main, name).is_some_and(|path| path.is_dir()) {
        return Ok(false);
    }
    let store = crate::store::open_sqlite(&home.join("loopflow.db"))?;
    let channel = main.to_string_lossy();
    crate::work::wave::bootstrap::import_wave(&store, &channel, name)?;
    if let Some(identity) = store.repository_id(&channel)? {
        crate::config::files::export_local_settings(&store, main, &identity)?;
    }
    Ok(true)
}

/// CLI and served declarations can read every file and edit personal settings.
pub fn destination_declaration(
    destination: &Destination,
    key: &str,
    edit: SettingEdit<'_>,
) -> Result<Declaration> {
    if matches!(destination, Destination::PersonalGlobal {}) {
        return global_declaration(key, edit);
    }
    if edit.is_write() {
        let address = destination.editable()?;
        file_declaration(&address, key, edit)
    } else {
        file_declaration(&destination.resolve()?, key, edit)
    }
}

/// Write synced keys to My Work and keep host-local bootstrap settings in its file.
fn global_declaration(key: &str, edit: SettingEdit<'_>) -> Result<Declaration> {
    use crate::config::{catalog, keys, settings};
    let preference = settings::preference_path(key)?.join(".");
    let address = Destination::PersonalGlobal {}.resolve()?;
    if catalog::definition(&preference)
        .expect("validated key")
        .portability
        == catalog::Portability::HostLocal
    {
        let declaration = file_declaration(&address, key, edit)?;
        if edit.is_write() && matches!(preference.as_str(), "machine" | "machine.public") {
            crate::store::copy_public_name()?;
        }
        if matches!(edit, SettingEdit::Set(_))
            && matches!(preference.as_str(), "repositories" | "repo_root")
        {
            crate::repository::selection::register_joined(&address.read()?, Path::new("/"))?;
        }
        return Ok(declaration);
    }
    let my_work =
        |saved| stored_declaration(&address, key, edit, saved, |_| Ok(WorkId::personal_root()));
    if edit.is_write() {
        return my_work(None);
    }

    let walk = WorkContextWalk::load(None, &[], &crate::store::lf_home_dir())?;
    let Some(work) = walk.settings_lineage().next() else {
        return file_declaration(&address, key, edit);
    };
    let stored = my_work(Some(work))?;
    if !stored.value.is_null() && !stored.value.is_mapping() {
        return Ok(stored);
    }

    let clears = settings::cleared_preferences(&work.cleared);
    // A null on the way down clears the entire subtree.
    let mut subtree = Some(&clears);
    for part in keys::typed_key(key).split('.') {
        subtree = subtree.and_then(|value| value.get(part));
        if subtree.is_some_and(Value::is_null) {
            return Ok(stored);
        }
    }
    let mut file = file_declaration(&address, key, edit)?;
    if key == "machine" && (subtree.is_some() || stored.value.is_mapping()) {
        crate::config::placement::expand_shorthand(&mut file.value)?;
    }
    if let Some(cleared) = subtree {
        files::remove_leaves(&mut file.value, cleared);
    }
    if stored.value.is_mapping() {
        files::overlay(&mut file.value, &stored.value);
        file.path = stored.path;
    }
    Ok(file)
}

pub fn work_declaration(
    repo: &Path,
    address: Option<&str>,
    local: bool,
    key: &str,
    edit: SettingEdit<'_>,
) -> Result<Declaration> {
    if let Some(address) = address {
        let mut work = SelectedWork::load(repo, address, edit.is_write())?;
        let saved = work
            .lineage
            .pop()
            .expect("the Work settings include their owner");
        let id = saved.id.clone();
        let destination = work_address(work.checkout.as_deref(), Some(&saved), local)?;
        return if local {
            file_declaration(&destination, key, edit)
        } else {
            stored_declaration(&destination, key, edit, Some(&saved), |_| Ok(id))
        };
    }
    let home = crate::store::lf_home_dir();
    let walk = WorkContextWalk::load(Some(repo), &[], &home)?;
    let saved = walk.repository_work();
    let destination = work_address(Some(repo), saved, local)?;
    if local {
        return file_declaration(&destination, key, edit);
    }
    let registered = saved.map(|work| work.id.clone());
    stored_declaration(&destination, key, edit, saved, |store| {
        if let Some(id) = registered {
            return Ok(id);
        }
        let repository = match walk.repository_path.as_deref() {
            Some(path) => path.display().to_string(),
            None => crate::repository::discover(repo)?.to_string(),
        };
        Ok(WorkId::from(
            crate::repository::location::ensure_repository(store, &repository)?,
        ))
    })
}

fn stored_declaration(
    destination: &ResolvedDestination,
    key: &str,
    edit: SettingEdit<'_>,
    saved: Option<&WorkSettings>,
    owner: impl FnOnce(&loopflow_storage::sqlite::SqliteStore) -> Result<WorkId>,
) -> Result<Declaration> {
    use crate::config::{catalog, keys, settings};
    let value = edit.value();
    let spelled: Vec<_> = key.split('.').collect();
    let tracker = keys::tracker_path(&spelled);
    let typed = keys::typed_key(key);
    let preference = settings::preference_path(&typed)?;
    let definition = catalog::definition(&preference.join(".")).expect("validated key");
    anyhow::ensure!(
        !edit.is_write() || definition.portability != catalog::Portability::HostLocal,
        "{key} is Machine-local; use lf config set --global or --local"
    );
    settings::validate_scope(
        if tracker.is_some() {
            "planning"
        } else {
            &typed
        },
        destination.source,
        destination.scope,
    )?;
    let lifecycle = definition.lifecycle;
    let parts: Vec<_> = typed.split('.').collect();
    let root = keys::Root::General;
    let (key, parsed) = if let Some(fields) = tracker {
        anyhow::ensure!(
            catalog::tracker_field(fields),
            "unknown tracker setting {}",
            fields.join(".")
        );
        (
            std::iter::once("repo.tracker")
                .chain(fields.iter().copied())
                .collect::<Vec<_>>()
                .join("."),
            value.map(serde_yaml_ng::from_str).transpose()?,
        )
    } else {
        (
            keys::canonical(&parts, root).join("."),
            value
                .map(|text| destination.parse_value(&typed, text))
                .transpose()?,
        )
    };
    let (path, mut document) = if edit.is_write() {
        let pin = edit.pin_to_clear(&parts)?;
        let pin_key = pin.as_ref().map(|path| path.join("."));
        let clear = (value.is_none() && tracker.is_none())
            .then_some(typed.as_str())
            .into_iter()
            .chain(pin_key.as_deref());
        let store = crate::store::open_sqlite(&crate::store::lf_home_dir().join("loopflow.db"))?;
        let id = owner(&store)?;
        let document = crate::ops::work::edit_settings(&store, &id, clear, |values| {
            let mut document = serde_yaml_ng::to_value(&*values)?;
            match tracker {
                Some(fields) => keys::edit_tracker(&mut document, fields, parsed)?,
                None => edit_preference(&mut document, &parts, parsed, pin.as_deref())?,
            }
            *values = serde_yaml_ng::from_value(document.clone())?;
            Ok(document)
        })?;
        (settings::work_locator(&id), document)
    } else {
        let path = saved
            .map(|work| settings::work_locator(&work.id))
            .unwrap_or_else(|| destination.file.path.clone());
        (
            path,
            serde_yaml_ng::to_value(saved.map(|work| &work.values))?,
        )
    };
    keys::fold(&mut document);
    let value = match tracker {
        Some(fields) => declaration_value(&keys::tracker_value(&document), fields),
        None => preference_value(&mut document, &parts)?,
    };
    Ok(Declaration {
        path,
        key,
        value,
        lifecycle,
    })
}

fn edit_preference(
    document: &mut Value,
    parts: &[&str],
    value: Option<Value>,
    pin: Option<&[&str]>,
) -> Result<()> {
    let root = crate::config::keys::Root::General;
    files::edit_document(document, parts, value, root)?;
    if let Some(pin) = pin {
        files::edit_document(document, pin, None, root)?;
    }
    Ok(())
}

fn preference_value(document: &mut Value, parts: &[&str]) -> Result<Value> {
    crate::config::normalize_context(document);
    if let ["machine", _] = parts {
        if let Some(machine) = document.get_mut("machine") {
            crate::config::placement::expand_shorthand(machine)?;
        }
    }
    Ok(declaration_value(document, parts))
}

fn declaration_value(document: &Value, parts: &[&str]) -> Value {
    parts
        .iter()
        .try_fold(document, |value, part| value.get(*part))
        .cloned()
        .unwrap_or(Value::Null)
}

fn file_declaration(
    destination: &ResolvedDestination,
    key: &str,
    edit: SettingEdit<'_>,
) -> Result<Declaration> {
    let spelled: Vec<_> = key.split('.').collect();
    if let Some(fields) = crate::config::keys::tracker_path(&spelled) {
        crate::config::settings::validate_scope("planning", destination.source, destination.scope)?;
        return tracker_declaration(destination, fields, edit);
    }
    let key = &crate::config::keys::typed_key(key);
    crate::config::settings::validate_scope(key, destination.source, destination.scope)?;
    let parsed = edit
        .value()
        .map(|text| destination.parse_value(key, text))
        .transpose()?;
    let mut parts: Vec<_> = destination.prefix.iter().map(String::as_str).collect();
    parts.extend(key.split('.'));
    let root = crate::config::keys::Root::General;
    let path = &destination.file.path;
    if edit.is_write() {
        if let Some(repository) = &destination.repository {
            export_existing_local_settings(repository)?;
        }
        let pin = edit.pin_to_clear(&parts)?;
        files::update(path, |document| {
            edit_preference(document, &parts, parsed, pin.as_deref())
        })?;
    }
    let mut document = destination.read()?;
    let preference = crate::config::settings::preference_path(key)?;
    let value = preference_value(&mut document, &parts)?;
    let canonical = match parts.as_slice() {
        ["planning", field] if *field != "provider" => document["planning"]["provider"]
            .as_str()
            .map(|tag| format!("repo.tracker.{tag}.{field}")),
        _ => None,
    };
    Ok(Declaration {
        path: destination.file.path.clone(),
        key: canonical.unwrap_or_else(|| crate::config::keys::canonical(&parts, root).join(".")),
        value,
        lifecycle: crate::config::catalog::definition(&preference.join("."))
            .expect("validated key")
            .lifecycle,
    })
}

fn export_existing_local_settings(repository: &Path) -> Result<()> {
    let database = crate::store::lf_home_dir().join("loopflow.db");
    if !crate::observe::database_exists(&database)? {
        return Ok(());
    }
    let repository = crate::repository::discover(repository)?;
    let store = crate::store::open_sqlite(&database)?;
    if let Some(identity) = store.repository_id(&repository.to_string())? {
        crate::config::files::export_local_settings(&store, repository.as_path(), &identity)?;
    }
    Ok(())
}

fn tracker_declaration(
    destination: &ResolvedDestination,
    fields: &[&str],
    edit: SettingEdit<'_>,
) -> Result<Declaration> {
    use crate::config::{files, keys};
    let path = &destination.file.path;
    anyhow::ensure!(
        crate::config::catalog::tracker_field(fields),
        "unknown tracker setting {}",
        fields.join(".")
    );
    if edit.is_write() {
        files::update(path, |document| {
            keys::gather(document, &["planning"], keys::Root::General);
            keys::edit_tracker(
                document,
                fields,
                edit.value().map(serde_yaml_ng::from_str).transpose()?,
            )
        })?;
    }
    let tracker = keys::tracker_value(&destination.read()?);
    Ok(Declaration {
        path: path.into(),
        key: [&["repo", "tracker"][..], fields].concat().join("."),
        value: declaration_value(&tracker, fields),
        lifecycle: crate::config::catalog::definition("planning")
            .expect("tracker is catalogued")
            .lifecycle,
    })
}

/// The effective settings in `repo`, as `config.settings` reads them.
pub fn inspect(
    repo: &std::path::Path,
    wave: Option<&str>,
    skill: Option<&str>,
    graph: Option<&str>,
    step: Option<&str>,
) -> anyhow::Result<Vec<Inspection>> {
    anyhow::ensure!(
        skill.is_none() || graph.is_none(),
        "choose --skill or --graph"
    );
    anyhow::ensure!(step.is_none() || graph.is_some(), "--step requires --graph");
    let resolved = crate::config::resolved(Some(repo), wave)?;
    inspect_selection(&resolved, repo, skill, graph, step)
}

fn graph_steps(repo: &Path, graph: &str, step: Option<&str>) -> Result<Vec<Skill>> {
    use crate::graph::ConcreteStep;

    fn collect(steps: &[ConcreteStep], target: Option<(&str, &str)>, out: &mut Vec<Skill>) {
        for step in steps {
            let skill = match step {
                ConcreteStep::Skill(skill) => &skill.skill,
                ConcreteStep::Xor(branch) => &branch.router,
                ConcreteStep::Breakpoint(_) | ConcreteStep::Command(_) => continue,
            };
            if target.is_none_or(|(graph, id)| {
                skill.occurrence.as_ref().is_some_and(|occ| {
                    occ.graph == graph
                        && (occ.id.as_deref() == Some(id) || occ.address().as_deref() == Some(id))
                })
            }) {
                out.push(skill.clone());
            }
            if let ConcreteStep::Xor(branch) = step {
                for path in branch.paths.values() {
                    collect(&path.steps, target, out);
                }
            }
        }
    }
    let mut selections = Vec::new();
    let definition = crate::graph::load_authored_graph(graph, repo)?;
    collect(
        &crate::graph::compile_graph(&definition, repo)?,
        step.map(|id| (definition.name.as_str(), id)),
        &mut selections,
    );
    anyhow::ensure!(!selections.is_empty(), "no matching agent steps in {graph}");
    Ok(selections)
}

fn inspect_selection(
    general: &ResolvedSettings,
    repo: &std::path::Path,
    skill: Option<&str>,
    graph: Option<&str>,
    step: Option<&str>,
) -> anyhow::Result<Vec<Inspection>> {
    let inspect = |selection: Option<&Skill>| -> Result<Inspection> {
        let (agent_order, settings) = match selection {
            Some(skill) => {
                let resolved = crate::config::settings::resolve(&general.config, Some(skill))?;
                (resolved.config.agent_order()?, resolved.settings)
            }
            None => (general.config.agent_order()?, general.settings.clone()),
        };
        Ok(Inspection {
            agent_order,
            ignored_private_file: general.ignored_private_file.clone(),
            skill: selection.map(|skill| skill.name.clone()),
            occurrence: selection.and_then(|skill| skill.occurrence.as_deref().cloned()),
            settings,
        })
    };
    if let Some(graph) = graph {
        graph_steps(repo, graph, step)?
            .iter()
            .map(|skill| inspect(Some(skill)))
            .collect()
    } else {
        let skill = skill
            .map(|name| crate::graph::load_skill(name, repo))
            .transpose()?;
        Ok(vec![inspect(skill.as_ref())?])
    }
}

#[cfg(test)]
mod tests {
    use super::{explain, get, set, unset};
    use crate::config::environment::EnvVarGuard;
    use crate::config::files::Destination;
    use loopflow_test_support::TestRepo;
    use std::path::Path;

    #[test]
    fn global_get_reports_the_file_until_my_work_sets_or_clears_that_leaf() {
        use crate::config::{remote, resolved, settings::work_locator};
        use crate::work_context::WorkContextWalk;
        use loopflow_model::id::WorkId;

        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let _personal = EnvVarGuard::set("HOME", home.path().to_str().unwrap());
        let file = home.path().join("config.yaml");
        let text = "default_agent: codex:personal
context: {docs: [README.md], diff: true}
skills: {implement: {agent: claude, yolo: false}}
chrome: false
machine: {jobs: 2, public: desk}
forward: {env: [EXAMPLE_NAME]}
";
        std::fs::write(&file, text).unwrap();
        let global = Destination::PersonalGlobal {};
        let key = "default_agent";
        let from_file = get(&global, key).unwrap();
        assert_eq!(from_file.value, "codex:personal");
        assert_eq!(from_file.path, file);
        let database = home.path().join("loopflow.db");
        assert!(!database.exists());
        drop(crate::store::opening::open_ephemeral(&database).unwrap());
        let saved = || {
            let mut walk = WorkContextWalk::load(None, &[], home.path()).unwrap();
            walk.stored.nodes.pop().unwrap().settings
        };
        let resolved = || resolved(None, None).unwrap();
        let initial = &resolved().config;
        assert_eq!(initial.default_agent.as_deref(), Some("codex:personal"));
        assert_eq!(initial.chrome, Some(false));
        assert_eq!(initial.machine.jobs, Some(2));
        assert_eq!(initial.machine.public.as_deref(), Some("desk"));
        assert_eq!(initial.forward.env, ["EXAMPLE_NAME"]);
        assert_eq!(
            explain(&global, key).unwrap().value.unwrap(),
            "codex:personal"
        );
        let profile = remote::outgoing(None, "desk").unwrap();
        assert_eq!(profile.global["default_agent"], "codex:personal");
        assert!(profile.global.get("chrome").is_none());
        assert!(profile.global.get("machine").is_none());
        assert!(profile.global.get("forward").is_none());
        let work = Destination::Work {
            work_id: WorkId::personal_root(),
        };
        for local in ["chrome", "machine.jobs", "machine.public", "forward.env"] {
            assert!(set(&work, local, "true")
                .unwrap_err()
                .to_string()
                .contains("Machine-local"));
        }
        let untouched = saved();
        assert!(untouched.values.is_empty());
        assert!(untouched.cleared.is_empty());

        let my_work = work_locator(&WorkId::personal_root());
        set(&global, key, "pi").unwrap();
        let edited = get(&global, key).unwrap();
        assert_eq!(edited.path, my_work);
        assert_eq!(edited.value, "pi");
        assert_eq!(
            saved().values,
            [(key.into(), serde_json::json!("pi"))].into()
        );
        assert_eq!(explain(&global, key).unwrap().value.unwrap(), "pi");
        unset(&global, key).unwrap();
        let cleared = get(&global, key).unwrap();
        assert_eq!(cleared.path, my_work);
        assert!(cleared.value.is_null());
        assert_eq!(saved().cleared, [key]);
        assert_eq!(
            explain(&global, key).unwrap().layers[1].value,
            loopflow_model::contract::ConfigValue::Cleared
        );
        assert_ne!(
            resolved().config.default_agent.as_deref(),
            Some("codex:personal")
        );

        set(&global, "skill.implement.agent", "pi").unwrap();
        unset(&global, "context.docs").unwrap();
        assert_eq!(get(&global, "skill.implement.yolo").unwrap().value, false);
        assert_eq!(get(&global, "context.diff").unwrap().path, file);
        let context = get(&global, "context").unwrap().value;
        assert!(context.get("docs").is_none());
        assert_eq!(context["diff"], true);
        let effective = &resolved().config.context;
        assert!(effective.docs.is_empty());
        assert!(effective.diff);
        let profile = remote::outgoing(None, "desk").unwrap();
        assert!(profile.global.get(key).is_none());
        assert!(profile.global["context"].get("docs").is_none());
        assert_eq!(profile.global["context"]["diff"], true);
        assert_eq!(profile.global["skills"]["implement"]["agent"], "pi");
        assert_eq!(profile.global["skills"]["implement"]["yolo"], false);
        assert_eq!(std::fs::read_to_string(file).unwrap(), text);
    }

    #[test]
    fn global_alias_edits_keep_other_machines_from_the_personal_file() {
        use crate::config::settings::work_locator;
        use loopflow_model::{durable::MachineSetting, id::WorkId};

        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let file = home.path().join("config.yaml");
        let text = "machines: {laptop: {id: m1}, mini: {id: m2}}\nmachine: laptop\n";
        std::fs::write(&file, text).unwrap();
        let global = Destination::PersonalGlobal {};
        let store =
            crate::store::opening::open_ephemeral(&home.path().join("loopflow.db")).unwrap();
        let read = || crate::config::placement::global_settings_at(home.path()).unwrap();
        let owner = |setting| {
            let scope = store.placement_scope(None, None).unwrap();
            crate::store::placement::owning_machine(home.path(), &scope, setting)
                .unwrap()
                .0
        };
        assert_eq!(read().machines.len(), 2);
        assert_eq!(owner(MachineSetting::Tasks).as_str(), "m1");
        assert_eq!(get(&global, "machine").unwrap().value, "laptop");
        assert_eq!(get(&global, "machine.tasks").unwrap().value, "laptop");

        set(&global, "machines.mini.id", "m3").unwrap();
        let edited = read();
        assert_eq!(edited.machines["laptop"].id.as_str(), "m1");
        assert_eq!(edited.machines["mini"].id.as_str(), "m3");
        set(&global, "machine.tasks", "mini").unwrap();
        let machine = get(&global, "machine").unwrap().value;
        assert_eq!(machine["tasks"], "mini");
        assert_eq!(machine["session"], "laptop");
        assert_eq!(owner(MachineSetting::Tasks).as_str(), "m3");
        assert_eq!(owner(MachineSetting::Session).as_str(), "m1");
        unset(&global, "machine.tasks").unwrap();
        assert_eq!(
            owner(MachineSetting::Tasks),
            store.saved_local_machine().unwrap().id
        );
        let machine = get(&global, "machine").unwrap().value;
        assert!(machine.get("tasks").is_none());
        assert_eq!(machine["session"], "laptop");
        assert!(explain(&global, "machine.tasks").unwrap().value.is_none());
        assert_eq!(owner(MachineSetting::Session).as_str(), "m1");

        set(&global, "machines.desk.id", "m4").unwrap();
        unset(&global, "machines.mini.id").unwrap();
        let cleared = read();
        let aliases = get(&global, "machines").unwrap();
        assert_eq!(aliases.path, work_locator(&WorkId::personal_root()));
        assert_eq!(
            aliases.value,
            serde_yaml_ng::to_value(&cleared.machines).unwrap()
        );
        assert_eq!(cleared.machines["desk"].id.as_str(), "m4");
        assert_eq!(cleared.machines["laptop"].id.as_str(), "m1");
        assert!(!cleared.machines.contains_key("mini"));

        unset(&global, "machines.laptop").unwrap();
        let id = get(&global, "machines.laptop.id").unwrap();
        assert_eq!(id.path, aliases.path);
        assert!(id.value.is_null());
        assert_eq!(std::fs::read_to_string(file).unwrap(), text);
    }

    #[test]
    fn an_unregistered_checkout_inherits_my_work_without_editing_it() {
        use super::{global_declaration, select_checkout_work, work_declaration, SettingEdit};

        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = TestRepo::new();
        drop(crate::store::opening::open_ephemeral(&home.path().join("loopflow.db")).unwrap());
        global_declaration("agent", SettingEdit::Set("codex")).unwrap();

        let effective = crate::config::resolved(Some(repo.path()), None).unwrap();
        assert_eq!(effective.config.agent.as_deref(), Some("codex"));
        let missing =
            work_declaration(repo.path(), None, false, "agent", SettingEdit::Get).unwrap();
        assert_eq!(missing.value, serde_yaml_ng::Value::Null);
        assert_eq!(missing.path, Path::new("work_settings"));
        assert!(select_checkout_work(repo.path(), "missing").is_err());
        assert!(work_declaration(
            repo.path(),
            Some("missing"),
            false,
            "agent",
            SettingEdit::Get
        )
        .is_err());

        let saved =
            work_declaration(repo.path(), None, false, "agent", SettingEdit::Set("pi")).unwrap();
        assert!(saved
            .path
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("repo_"));
        assert_eq!(
            global_declaration("agent", SettingEdit::Get).unwrap().value,
            "codex"
        );
        assert_eq!(
            crate::config::resolved(Some(repo.path()), None)
                .unwrap()
                .config
                .agent
                .as_deref(),
            Some("pi")
        );
    }

    #[test]
    fn served_scope_sees_each_checked_edit_before_the_next_write() {
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let cache = crate::observe::Cache::shared();
        let key = "context.diff";
        let read = || {
            cache.capture(|| super::scope(None, None, None, &super::ScopeTarget::General).unwrap())
        };
        let (mut scope, mut dependencies) = read();
        for enabled in [true, false, true] {
            let file = &scope.files[0];
            super::checked_edit(
                &file.destination,
                key,
                &file.slots[key].entries,
                &crate::config::files::edit::Change::Set {
                    value: enabled.to_string(),
                },
            )
            .unwrap();
            assert!(dependencies.changed());
            (scope, dependencies) = read();
            assert_eq!(scope.settings[key].value.as_bool(), Some(enabled));
        }
    }

    #[test]
    fn checkout_scope_shows_shared_defaults_but_only_offers_personal_edits() {
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = TestRepo::new();
        repo.create_file(".lf/config.yaml", "context: {diff: false}\n");
        repo.create_file(".lf/config.local.yaml", "yolo: false\n");

        let scope =
            super::scope(Some(repo.path()), None, None, &super::ScopeTarget::General).unwrap();
        let shared = scope
            .files
            .iter()
            .find(|file| file.destination.is_shared())
            .unwrap();
        assert!(!shared.editable);
        assert_eq!(shared.slots["context.diff"].entries[0].value, false);
        let personal = scope
            .files
            .iter()
            .find(|file| matches!(file.destination, Destination::PersonalRepository { .. }))
            .unwrap();
        assert!(personal.editable);
        assert_eq!(personal.slots["yolo"].entries[0].value, false);
        for file in scope.files {
            assert!(file.slots.values().all(|slot| !slot.can_promote));
        }
        crate::git::git_stdout(
            repo.path(),
            &["add", "-f", crate::config::files::PRIVATE_FILE],
        )
        .unwrap();
        let scope =
            super::scope(Some(repo.path()), None, None, &super::ScopeTarget::General).unwrap();
        let personal = scope
            .files
            .iter()
            .find(|file| matches!(file.destination, Destination::PersonalRepository { .. }))
            .unwrap();
        assert!(!personal.editable);
        assert!(personal.slots["yolo"].entries.is_empty());
    }

    #[test]
    fn repro_5e_a_served_checked_edit_leaves_the_committed_config_alone() {
        use crate::config::files::edit::{Change, Entry};
        let repo = TestRepo::new();
        let destination = Destination::SharedRepository {
            repository: repo.path().into(),
        };
        let path = repo.path().join(".lf/config.yaml");
        let change = Change::Set {
            value: "true".into(),
        };
        let key = "context.diff";
        let refused = ".lf/config.yaml is read-only to lf; edit the file in Git";
        assert_eq!(
            super::checked_edit(&destination, key, &[], &change)
                .unwrap_err()
                .to_string(),
            refused
        );
        assert!(!path.exists());

        let original = "context:\n  diff: false\n";
        repo.create_file(".lf/config.yaml", original);
        let expected = [Entry {
            path: vec!["context".into(), "diff".into()],
            value: false.into(),
        }];
        assert_eq!(get(&destination, key).unwrap().value, false);
        assert_eq!(
            super::checked_edit(&destination, key, &expected, &change)
                .unwrap_err()
                .to_string(),
            refused
        );
        assert_eq!(
            super::preview_edit(&destination, key, &expected, &change)
                .unwrap_err()
                .to_string(),
            refused
        );
        assert_eq!(std::fs::read(path).unwrap(), original.as_bytes());
    }

    #[test]
    fn checked_graph_edits_validate_both_spellings_in_the_checkout() {
        let repo = tempfile::tempdir().unwrap();
        let destination = Destination::PersonalRepository {
            repository: repo.path().into(),
        };
        let change = super::edit::Change::Set {
            value: "missing-graph".into(),
        };
        for key in ["wave.graph", "graph"] {
            let error = super::checked_edit(&destination, key, &[], &change).unwrap_err();
            assert!(error.to_string().contains("missing-graph"), "{error}");
        }
        assert!(!destination.resolve().unwrap().file.path.exists());
    }

    #[test]
    fn catalogue_wire_shape_includes_category_and_unset_meaning() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/configuration_catalog.json"
        ))
        .unwrap();
        let definitions = ["theme", "agent", "default_agent"]
            .map(|key| crate::config::catalog::definition(key).unwrap());
        assert_eq!(serde_json::to_value(definitions).unwrap(), fixture);
    }

    #[test]
    fn destination_wire_shape_cannot_supply_independent_file_or_scope() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/dto/configuration_destinations.json"
        ))
        .unwrap();
        let destinations: Vec<Destination> = serde_json::from_value(fixture.clone()).unwrap();
        assert_eq!(serde_json::to_value(destinations).unwrap(), fixture);
        for destination in fixture.as_array().unwrap() {
            let mut invalid = destination.clone();
            invalid["path"] = "/another/config.yaml".into();
            assert!(serde_json::from_value::<Destination>(invalid).is_err());
        }
    }

    fn check(
        destination: &Destination,
        repo: &Path,
        wave: Option<&str>,
        key: &str,
        expected: &str,
    ) {
        let explained = explain(destination, key).unwrap();
        let config = crate::config::load_wave_config(Some(repo), wave)
            .unwrap()
            .unwrap();
        let skill = if key.starts_with("graphs.") {
            let graph = crate::graph::load_authored_graph("release", repo).unwrap();
            let steps = crate::graph::compile_graph(&graph, repo).unwrap();
            let crate::graph::ConcreteStep::Skill(step) = &steps[0] else {
                panic!("expected skill")
            };
            step.skill.clone()
        } else {
            crate::graph::load_skill("probe", repo).unwrap()
        };
        let prepared = crate::prompt::process::preview_process_prompt(
            &config,
            crate::prompt::process::ProcessPromptInput {
                repo_root: repo.to_owned(),
                wave: wave.map(str::to_owned),
                resolved_skill: Some(skill),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(prepared.config.agent.to_string(), expected);
        assert_eq!(explained.value.unwrap(), expected);
    }
    #[test]
    fn destinations_bind_save_explanation_and_launch_across_worktrees_and_wave_renames() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = TestRepo::new();
        repo.create_file(".lf/skills/probe.md", "Probe settings.\n");
        repo.create_file(
            ".lf/graphs/release.yaml",
            "- step: {name: probe, id: work}\n",
        );
        let id = "8ae21a68-8940-4553-a3ab-135133925e35";
        repo.create_file(".lf/wave/old/config.yaml", &format!("id: {id}\n"));
        repo.stage_all();
        repo.commit("Authored fixture");
        let child = home.path().join("child");
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["worktree", "add", "-b", "child"])
            .arg(&child)
            .output()
            .unwrap()
            .status
            .success());
        let private = Destination::PersonalRepository {
            repository: child.clone(),
        };
        let shared = Destination::SharedRepository {
            repository: child.clone(),
        };
        let wave = Destination::PersonalWave {
            repository: child.clone(),
            wave: "old".into(),
        };
        let other = Destination::PersonalWave {
            repository: child.clone(),
            wave: "different".into(),
        };
        std::fs::create_dir_all(child.join(".lf/wave/different")).unwrap();
        std::fs::write(
            child.join(".lf/wave/different/config.yaml"),
            "id: 9ae21a68-8940-4553-a3ab-135133925e35\n",
        )
        .unwrap();
        std::fs::write(
            home.path().join("config.yaml"),
            "default_agent: codex:global\n",
        )
        .unwrap();
        let global_before = std::fs::read(home.path().join("config.yaml")).unwrap();
        std::fs::write(child.join(".lf/config.yaml"), "agent: claude:shared\n").unwrap();
        let saved = set(&private, "skills.probe.agent", "codex:private").unwrap();
        assert_eq!(
            saved.path,
            repo.path()
                .canonicalize()
                .unwrap()
                .join(".lf/config.local.yaml")
        );
        assert!(!child.join(".lf/config.local.yaml").exists());
        check(
            &private,
            &child,
            None,
            "skills.probe.agent",
            "codex:private",
        );
        check(
            &private,
            repo.path(),
            None,
            "skills.probe.agent",
            "codex:private",
        );
        set(&other, "skills.probe.agent", "claude:other").unwrap();
        set(&wave, "skills.probe.agent", "claude:wave").unwrap();
        check(
            &wave,
            &child,
            Some("old"),
            "skills.probe.agent",
            "claude:wave",
        );
        let private_before = std::fs::read(repo.path().join(".lf/config.local.yaml")).unwrap();
        assert!(set(&private, "user.name", "Wrong scope")
            .unwrap_err()
            .to_string()
            .contains("does not apply"));
        assert!(set(&shared, "user.name", "Wrong owner").is_err());
        assert_eq!(
            std::fs::read(repo.path().join(".lf/config.local.yaml")).unwrap(),
            private_before
        );
        std::fs::rename(child.join(".lf/wave/old"), child.join(".lf/wave/new")).unwrap();
        std::fs::create_dir_all(child.join(".lf/wave/old")).unwrap();
        std::fs::write(
            child.join(".lf/wave/old/config.yaml"),
            "id: 7ae21a68-8940-4553-a3ab-135133925e35\n",
        )
        .unwrap();
        let renamed = Destination::PersonalWave {
            repository: child.clone(),
            wave: id.into(),
        };
        assert_eq!(
            get(&renamed, "skills.probe.agent").unwrap().value,
            "claude:wave"
        );
        check(
            &renamed,
            &child,
            Some("new"),
            "skills.probe.agent",
            "claude:wave",
        );
        check(
            &wave,
            &child,
            Some("old"),
            "skills.probe.agent",
            "codex:private",
        );
        unset(&renamed, "skills.probe.agent").unwrap();
        check(
            &renamed,
            &child,
            Some("new"),
            "skills.probe.agent",
            "codex:private",
        );
        check(
            &other,
            &child,
            Some("different"),
            "skills.probe.agent",
            "claude:other",
        );
        set(
            &private,
            "graphs.release.steps.work.agent",
            "claude:occurrence",
        )
        .unwrap();
        check(
            &private,
            &child,
            None,
            "graphs.release.steps.work.agent",
            "claude:occurrence",
        );
        unset(&private, "graphs.release.steps.work.agent").unwrap();
        unset(&private, "skills.probe.agent").unwrap();
        check(
            &private,
            &child,
            None,
            "skills.probe.agent",
            "claude:shared",
        );
        std::fs::remove_file(child.join(".lf/config.yaml")).unwrap();
        check(
            &private,
            &child,
            None,
            "skills.probe.default_agent",
            "codex:global",
        );
        assert_eq!(
            std::fs::read(home.path().join("config.yaml")).unwrap(),
            global_before
        );
        assert!(!home.path().join("loopflow.db").exists());
        let clone = TestRepo::new();
        assert_eq!(
            crate::config::load_config(Some(clone.path()))
                .unwrap()
                .unwrap()
                .agent()
                .unwrap(),
            "codex:global"
        );
    }
}
