//! Machine declarations and presentation compose above saved Machine rows.
use std::collections::HashMap;

use crate::store::{StoreError, StoreResult};
use loopflow_model::durable::{Machine, MachineId, MachineRef};
use loopflow_storage::sqlite::{durable::SavedMachine, SqliteStore};
use time::OffsetDateTime;
fn invalid(error: impl std::fmt::Display) -> StoreError {
    StoreError::InvalidData(error.to_string())
}

fn config(store: &SqliteStore) -> StoreResult<crate::config::Config> {
    crate::config::placement::global_settings_at(&store.home_dir()?).map_err(invalid)
}

pub fn display_label(machine: &Machine) -> Option<String> {
    if let Some(name) = machine.configured_label() {
        return Some(name.trim().to_owned());
    }
    machine
        .is_local()
        .then(super::ownership::local_label)
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

pub fn present(
    saved: Option<SavedMachine>,
    id: &MachineId,
    config: &crate::config::Config,
) -> StoreResult<Option<Machine>> {
    let mut aliases = config
        .machines
        .iter()
        .filter_map(|(name, declaration)| (&declaration.id == id).then_some(name))
        .peekable();
    if saved.is_none() && aliases.peek().is_none() {
        return Ok(None);
    }
    // A blank key declares the Machine but must not hide a usable alias.
    let label = aliases.find(|name| !name.trim().is_empty()).cloned();
    let (local, created, observed) = saved
        .map(|row| (row.local, row.created_at, row.observed_at))
        .unwrap_or((false, 0, 0));
    Ok(Some(Machine {
        id: id.clone(),
        label,
        route: if local {
            "local".into()
        } else {
            config.connections.get(id).cloned().unwrap_or_default()
        },
        created_at: OffsetDateTime::from_unix_timestamp(created).map_err(invalid)?,
        observed_at: OffsetDateTime::from_unix_timestamp(observed).map_err(invalid)?,
    }))
}

pub fn machine_by_id(store: &SqliteStore, id: &MachineId) -> StoreResult<Option<Machine>> {
    let saved = store.saved_machine(id)?;
    present(saved, id, &config(store)?)
}

/// A saved Machine can outlive its declaration in preferences.
pub fn registered_machine(
    store: &SqliteStore,
    machine: &MachineRef,
) -> StoreResult<Option<Machine>> {
    let Some(id) = &machine.id else {
        return Ok(None);
    };
    Ok(machine_by_id(store, id)?.filter(|machine| machine.label.is_some()))
}

pub fn local_machine(store: &SqliteStore) -> StoreResult<Machine> {
    let saved = store.saved_local_machine()?;
    let id = saved.id.clone();
    present(Some(saved), &id, &config(store)?)?.ok_or(StoreError::NotFound)
}

pub fn machines(store: &SqliteStore) -> StoreResult<Vec<Machine>> {
    let saved: HashMap<_, _> = store
        .saved_machines()?
        .into_iter()
        .map(|row| (row.id.clone(), row))
        .collect();
    let config = config(store)?;
    config
        .machines
        .values()
        .map(|declaration| {
            present(
                saved.get(&declaration.id).cloned(),
                &declaration.id,
                &config,
            )?
            .ok_or(StoreError::NotFound)
        })
        .collect()
}

pub fn add_machine(
    store: &SqliteStore,
    machine_id: &MachineId,
    target: &str,
    label: &str,
) -> StoreResult<Machine> {
    if target.is_empty() || target == "local" || label.trim().is_empty() {
        return Err(invalid(
            "machine target and label must be nonempty; local is reserved",
        ));
    }
    if store.saved_local_machine()?.id == *machine_id {
        return Err(invalid("cannot add the local machine as remote"));
    }
    let declaration = crate::config::placement::MachineDeclaration {
        id: machine_id.clone(),
    };
    crate::config::files::update(&store.home_dir()?.join("config.yaml"), |document| {
        if let Some(existing) = document
            .get("machines")
            .and_then(|machines| machines.get(label))
        {
            let existing: crate::config::placement::MachineDeclaration =
                serde_yaml_ng::from_value(existing.clone())?;
            anyhow::ensure!(existing.id == *machine_id, "machine name already exists");
        }
        crate::config::settings::insert(
            document,
            &["machines", label],
            serde_yaml_ng::to_value(declaration)?,
        );
        crate::config::settings::insert(
            document,
            &["connections", machine_id.as_str()],
            target.into(),
        );
        Ok(())
    })
    .map_err(invalid)?;
    store.register_machine(machine_id)?;
    machine_by_id(store, machine_id)?.ok_or(StoreError::NotFound)
}

pub fn rename_machine(store: &SqliteStore, label: &str, name: &str) -> StoreResult<()> {
    crate::config::files::update(&store.home_dir()?.join("config.yaml"), |document| {
        anyhow::ensure!(!name.trim().is_empty(), "machine label cannot be empty");
        let machines = document
            .get_mut("machines")
            .and_then(serde_yaml_ng::Value::as_mapping_mut)
            .ok_or(StoreError::NotFound)?;
        anyhow::ensure!(!machines.contains_key(name), "machine name already exists");
        let declaration = machines.remove(label).ok_or(StoreError::NotFound)?;
        machines.insert(name.into(), declaration);
        Ok(())
    })
    .map_err(invalid)
}

pub fn remove_machine(store: &SqliteStore, label: &str) -> StoreResult<()> {
    if !crate::config::placement::write_global(&store.home_dir()?, &["machines", label], None)
        .map_err(invalid)?
    {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

pub fn pool_machines(
    store: &SqliteStore,
    name: &str,
) -> StoreResult<Vec<loopflow_storage::rental::PoolMachine>> {
    let config = config(store)?;
    store.pool_machines_prepared(name, |saved| present_saved(saved, &config))
}

pub(super) fn present_saved(
    saved: SavedMachine,
    config: &crate::config::Config,
) -> StoreResult<Machine> {
    let id = saved.id.clone();
    present(Some(saved), &id, config)?.ok_or(StoreError::NotFound)
}

pub fn origin_labels(store: &SqliteStore) -> StoreResult<HashMap<MachineId, String>> {
    let mut labels = HashMap::new();
    for (label, machine) in config(store)?.machines {
        labels.entry(machine.id).or_insert(label);
    }
    Ok(labels)
}

pub fn copied_sessions(
    store: &SqliteStore,
    task: Option<&loopflow_model::durable::TaskId>,
    repository: Option<&loopflow_model::durable::RepositoryId>,
    work: Option<&loopflow_storage::sqlite::sessions::WorkHistoryScope>,
) -> StoreResult<Vec<crate::machine_records::CopiedSession>> {
    let mut saved = store.saved_copied_sessions(task, repository, work)?;
    let labels = origin_labels(store)?;
    for session in &mut saved {
        session.origin_label = labels.get(&session.origin).cloned();
    }
    Ok(saved)
}

pub fn copied_history(
    store: &SqliteStore,
    session: &str,
) -> StoreResult<Option<crate::machine_records::CopiedHistory>> {
    let Some(mut saved) = store.saved_copied_history(session)? else {
        return Ok(None);
    };
    saved.session.origin_label = origin_labels(store)?.remove(&saved.session.origin);
    Ok(Some(saved))
}

#[cfg(test)]
mod tests {
    use super::{add_machine, display_label, machines, present};
    use crate::config::{placement::MachineDeclaration, Config};
    use loopflow_model::durable::MachineId;

    #[test]
    fn blank_keys_declare_a_machine_without_hiding_its_alias() {
        let id = MachineId::new();
        let mut config = Config::default();
        assert!(present(None, &id, &config).unwrap().is_none());
        for key in ["", "   "] {
            config
                .machines
                .insert(key.into(), MachineDeclaration { id: id.clone() });
            let peer = present(None, &id, &config).unwrap().unwrap();
            assert_eq!(peer.label, None);
            assert_eq!(display_label(&peer), None);
        }
        config
            .machines
            .insert(" Mini ".into(), MachineDeclaration { id: id.clone() });
        let peer = present(None, &id, &config).unwrap().unwrap();
        assert_eq!(peer.label.as_deref(), Some(" Mini "));
        assert_eq!(display_label(&peer).as_deref(), Some("Mini"));
    }

    #[test]
    fn only_local_machines_fall_back_to_the_hostname() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("db")).unwrap();
        let mut machine = super::local_machine(&store).unwrap();
        let host = crate::store::ownership::local_label();
        for label in [None, Some("  ")] {
            machine.label = label.map(str::to_owned);
            assert_eq!(display_label(&machine).as_deref(), Some(host.trim()));
        }
        machine.label = Some("desktop".into());
        assert_eq!(display_label(&machine).as_deref(), Some("desktop"));
        machine.route = "remote".into();
        machine.label = Some("  ".into());
        assert_eq!(display_label(&machine), None);
    }

    #[test]
    fn aliases_of_one_machine_keep_the_same_saved_observation() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::store::opening::open_ephemeral(&home.path().join("db")).unwrap();
        let id = MachineId::new();
        let first = add_machine(&store, &id, "mini", "builder").unwrap();
        add_machine(&store, &id, "mini", "alias").unwrap();
        let listed = machines(&store).unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed
            .iter()
            .all(|machine| machine.id == id && machine.created_at == first.created_at));
    }
}
