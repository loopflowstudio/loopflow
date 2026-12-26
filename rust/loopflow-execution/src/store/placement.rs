//! Resolve personal placement from saved addresses after releasing SQL.
use crate::durable::OwningMachineSource;
use crate::store::{StoreError, StoreResult};
use loopflow_model::durable::{
    CapacityDefault, DefaultScope, MachineDefault, MachineId, MachineSetting, RepositoryId, TaskId,
};
use loopflow_model::id::WaveId;
use loopflow_storage::sqlite::scope_defaults::{PlacementScope, ScopeAddress};
use loopflow_storage::sqlite::SqliteStore;

fn field(setting: MachineSetting) -> &'static str {
    match setting {
        MachineSetting::Tasks => "tasks",
        MachineSetting::Session => "session",
    }
}

fn preference_error(error: anyhow::Error) -> StoreError {
    StoreError::InvalidData(error.to_string())
}

fn scope_defaults(
    store: &SqliteStore,
) -> StoreResult<Vec<(ScopeAddress, crate::config::placement::Placement)>> {
    use crate::config::placement::{read_at, Placement};
    let home = store.home_dir()?;
    let mut defaults = Vec::new();
    for (scope, stored) in store.scope_placements()? {
        let mut placement = stored
            .map(serde_json::from_value::<Placement>)
            .transpose()
            .map_err(|error| preference_error(error.into()))?
            .unwrap_or_default();
        if let Some(value) = read_at(&home, Some(&scope))
            .map_err(preference_error)?
            .get("machine")
        {
            let local: Placement = serde_yaml_ng::from_value(value.clone())
                .map_err(|error| preference_error(error.into()))?;
            // A pool and a Tasks Machine select the same destination.
            if local.tasks.is_some() || local.capacity.is_some() {
                placement.tasks = local.tasks;
                placement.capacity = local.capacity;
            }
            placement.session = local.session.or(placement.session);
        }
        defaults.push((scope, placement));
    }
    Ok(defaults)
}

fn resolved_placement(
    home: &std::path::Path,
    saved: &PlacementScope,
) -> StoreResult<crate::config::settings::ResolvedSettings> {
    use crate::config::settings::{work_locator, SettingScope};
    use crate::config::{ConfigDeclarations, ConfigSource};

    let chain = &saved.chain;
    use crate::config::settings::Position;
    use loopflow_model::id::WorkId;
    let mut layers = Vec::new();
    let repo_depth = saved
        .work_machines
        .iter()
        .find(|work| work.repository_id.is_some())
        .map(|work| work.depth);
    for work in &saved.work_machines {
        let Some(machine) = &work.value else {
            continue;
        };
        let mut value = serde_yaml_ng::Value::Mapping(Default::default());
        let machine =
            serde_yaml_ng::to_value(machine).map_err(|error| preference_error(error.into()))?;
        crate::config::settings::insert(&mut value, &["machine"], machine);
        let (position, scope) = if work.id == WorkId::personal_root() {
            (Position::PersonalGlobal, SettingScope::Global)
        } else if repo_depth.is_some_and(|repo| work.depth >= repo) {
            (
                Position::Work(work.depth, Some(work.id.clone())),
                if work.repository_id.is_some() {
                    SettingScope::Repository
                } else {
                    SettingScope::Work
                },
            )
        } else {
            (
                Position::OrgArea(work.depth, work.id.clone()),
                SettingScope::Work,
            )
        };
        layers.push(ConfigDeclarations {
            skipped_tracker: false,
            source: ConfigSource::Personal,
            scope,
            position,
            path: work_locator(&work.id),
            value,
        });
    }
    for (depth, scope) in std::iter::once(None)
        .chain(chain.iter().rev().map(Some))
        .enumerate()
    {
        let depth = scope
            .and_then(|scope| {
                let id = match &scope.scope {
                    DefaultScope::Wave(id) => id.as_str(),
                    DefaultScope::Repository(id) => id.as_str(),
                };
                saved
                    .work_machines
                    .iter()
                    .find(|work| work.id.as_str() == id)
                    .map(|work| work.depth)
            })
            .unwrap_or(depth);
        let (file, prefix) =
            crate::config::placement::location_at(home, scope).map_err(preference_error)?;
        let document = crate::config::placement::read_location(home, &file, &prefix)
            .map_err(preference_error)?;
        let path = file.path;
        let mut value = serde_yaml_ng::Value::Mapping(Default::default());
        if let Some(machine) = document.get("machine") {
            crate::config::settings::insert(&mut value, &["machine"], machine.clone());
        }
        layers.push(crate::config::ConfigDeclarations {
            skipped_tracker: false,
            source: ConfigSource::Personal,
            position: if scope.is_some() {
                crate::config::settings::Position::Work(depth, None)
            } else {
                crate::config::settings::Position::PersonalGlobal
            },
            scope: match scope.map(|scope| &scope.scope) {
                Some(DefaultScope::Wave(_)) => SettingScope::Work,
                Some(DefaultScope::Repository(_)) => SettingScope::Repository,
                None => SettingScope::Global,
            },
            path: if prefix.is_empty() {
                path
            } else {
                format!("{}#{}", path.display(), prefix.join(".")).into()
            },
            value,
        });
    }
    crate::config::settings::resolve_layers(&layers, None)
        .map_err(|error| StoreError::InvalidData(error.to_string()))
}

/// Placement is resolved once; existing Task claims remain independent of preferences.
pub(crate) fn owning_machine(
    home: &std::path::Path,
    saved: &PlacementScope,
    setting: MachineSetting,
) -> StoreResult<(MachineId, OwningMachineSource)> {
    let resolved = resolved_placement(home, saved)?;
    let key = format!("machine.{}", field(setting));
    let Some(value) = resolved
        .settings
        .get(&key)
        .filter(|setting| !setting.value.is_null())
    else {
        let source = resolved
            .settings
            .get("machine.capacity")
            .filter(|setting| !setting.value.is_null())
            .and_then(|setting| setting.selected())
            .map(|selected| OwningMachineSource::Preference(Box::new(selected.clone())))
            .unwrap_or(OwningMachineSource::ThisMachine);
        return Ok((saved.local_machine.clone(), source));
    };
    let source = OwningMachineSource::Preference(Box::new(
        value
            .selected()
            .expect("resolved placement has a selection")
            .clone(),
    ));
    let reference = value.value.as_str().expect("typed Machine reference");
    let machine =
        crate::config::placement::machine_id(home, reference).map_err(preference_error)?;
    Ok((machine, source))
}

/// Your Machine for a Wave's new Tasks or its Wave Session.
pub fn wave_owning_machine(
    store: &SqliteStore,
    wave: &WaveId,
    setting: MachineSetting,
) -> StoreResult<(MachineId, OwningMachineSource)> {
    let saved = store.placement_scope(Some(wave), None)?;
    owning_machine(&store.home_dir()?, &saved, setting)
}

/// Your Session Machine for a named Work, using the same inherited settings as filing.
pub fn work_session_machine(
    store: &SqliteStore,
    work: &loopflow_model::id::WorkId,
) -> StoreResult<MachineId> {
    let saved = store.work_placement_scope(work)?;
    Ok(owning_machine(&store.home_dir()?, &saved, MachineSetting::Session)?.0)
}

/// Your Machine for a repository's Session or its Tasks with no Wave default.
pub fn repository_owning_machine(
    store: &SqliteStore,
    repository: &RepositoryId,
    setting: MachineSetting,
) -> StoreResult<(MachineId, OwningMachineSource)> {
    let saved = store.placement_scope(None, Some(repository))?;
    owning_machine(&store.home_dir()?, &saved, setting)
}

/// Set one Machine setting at a scope; a Tasks Machine replaces the
/// scope's capacity. Existing Tasks keep their claims.
pub fn set_machine_default(
    store: &SqliteStore,
    scope: &DefaultScope,
    setting: MachineSetting,
    machine: &MachineId,
) -> StoreResult<()> {
    let saved = store.scope_address(scope)?;
    edit_placement(&store.home_dir()?, &saved, |placement| {
        placement[field(setting)] = machine.to_string().into();
        if setting == MachineSetting::Tasks {
            crate::config::files::remove(placement, &["capacity"]);
        }
    })?;
    Ok(())
}

pub fn clear_machine_default(
    store: &SqliteStore,
    scope: &DefaultScope,
    setting: MachineSetting,
) -> StoreResult<bool> {
    let saved = store.scope_address(scope)?;
    edit_placement(&store.home_dir()?, &saved, |placement| {
        crate::config::files::remove(placement, &[field(setting)]);
        if setting == MachineSetting::Tasks {
            crate::config::files::remove(placement, &["capacity"]);
        }
    })
}

pub fn set_tasks_capacity(
    store: &SqliteStore,
    scope: &DefaultScope,
    capacity: &str,
) -> StoreResult<()> {
    let saved = store.scope_address(scope)?;
    edit_placement(&store.home_dir()?, &saved, |placement| {
        placement["capacity"] = capacity.into();
        crate::config::files::remove(placement, &["tasks"]);
    })?;
    Ok(())
}

/// The pool or on-demand this Task's nearest scope sends it to; `None`
/// when a nearer scope names a Machine or none names either.
pub fn task_capacity(store: &SqliteStore, task: &TaskId) -> StoreResult<Option<String>> {
    let saved = store.task_scope(task)?;
    Ok(resolved_placement(&store.home_dir()?, &saved.placement)?
        .config
        .machine
        .capacity)
}

/// Every scope whose new Tasks take a machine from a pool or on-demand.
pub fn capacity_defaults(store: &SqliteStore) -> StoreResult<Vec<CapacityDefault>> {
    let mut defaults = Vec::new();
    for (saved, placement) in scope_defaults(store)? {
        if let Some(capacity) = placement.capacity {
            defaults.push(CapacityDefault {
                scope: saved.scope,
                name: saved.name,
                capacity,
            });
        }
    }
    Ok(defaults)
}

pub fn machine_defaults(store: &SqliteStore) -> StoreResult<Vec<MachineDefault>> {
    let home = store.home_dir()?;
    let mut defaults = Vec::new();
    for (saved, placement) in scope_defaults(store)? {
        for (setting, reference) in [
            (MachineSetting::Tasks, placement.tasks),
            (MachineSetting::Session, placement.session),
        ] {
            if let Some(reference) = reference {
                defaults.push(MachineDefault {
                    scope: saved.scope.clone(),
                    name: saved.name.clone(),
                    setting,
                    machine_id: crate::config::placement::machine_id(&home, &reference)
                        .map_err(preference_error)?,
                });
            }
        }
    }
    Ok(defaults)
}

fn edit_placement(
    home: &std::path::Path,
    scope: &ScopeAddress,
    edit: impl FnOnce(&mut serde_yaml_ng::Value),
) -> StoreResult<bool> {
    let (file, prefix) =
        crate::config::placement::location_at(home, Some(scope)).map_err(preference_error)?;
    crate::config::files::update(&file.path, |document| {
        let path: Vec<_> = prefix
            .iter()
            .map(String::as_str)
            .chain(["machine"])
            .collect();
        let mut placement = path
            .iter()
            .try_fold(&*document, |value, key| value.get(*key))
            .cloned()
            .unwrap_or(serde_yaml_ng::Value::Mapping(Default::default()));
        let previous = placement.clone();
        crate::config::placement::expand_shorthand(&mut placement)?;
        edit(&mut placement);
        crate::config::settings::insert(document, &path, placement.clone());
        Ok(previous != placement)
    })
    .map_err(preference_error)
}
