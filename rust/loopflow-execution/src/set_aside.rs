//! Repository visibility across Machines, before any execution status filter.

use std::collections::HashSet;

use loopflow_model::contract::{
    MachineReading, MachineReadingValue, MachineState, RegistrationStanding, SetAside,
};
use loopflow_model::id::WorkId;

use crate::store::StoreResult;

/// Resolve execution against one planning snapshot, including Work that has ended.
/// Each Work in an unfiltered Machine reading represents execution and protects its repository.
pub fn fold(
    readings: &[MachineReading<MachineState>],
    repository_ancestors: impl FnOnce(&HashSet<&WorkId>) -> StoreResult<HashSet<WorkId>>,
) -> StoreResult<SetAside> {
    let mut unread = Vec::new();
    let mut candidates = HashSet::new();
    let mut current = HashSet::new();
    let mut active = HashSet::new();
    for machine in readings {
        let state = match &machine.reading {
            MachineReadingValue::Live { value } | MachineReadingValue::Cached { value, .. } => {
                value
            }
            MachineReadingValue::Unreachable { reason, .. } => {
                unread.push(format!("{} (unreachable: {reason})", machine.label));
                continue;
            }
            _ => {
                unread.push(machine.label.clone());
                continue;
            }
        };
        for registration in &state.repositories {
            if registration.standing == RegistrationStanding::Current {
                current.insert(&registration.repository_id);
            } else {
                candidates.insert(&registration.repository_id);
            }
        }
        active.extend(state.works.iter().map(|work| &work.work_id));
    }
    if !unread.is_empty() {
        return Ok(SetAside::Unknown {
            sentence: format!("No reading from {}", unread.join(", ")),
        });
    }
    candidates.retain(|id| !current.contains(id));
    if !candidates.is_empty() && !active.is_empty() {
        for repo in repository_ancestors(&active)? {
            candidates.remove(&repo);
        }
    }
    let mut repositories: Vec<_> = candidates.into_iter().cloned().collect();
    repositories.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
    Ok(SetAside::Known { repositories })
}

#[cfg(test)]
mod tests {
    use super::*;
    use loopflow_model::contract::FleetState;

    fn readings() -> FleetState {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/dto/contract_machine_reading.json"
        ))
        .unwrap()
    }

    fn state() -> MachineState {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/dto/contract_machine_state.json"
        ))
        .unwrap()
    }

    #[test]
    fn unread_machines_override_all_evidence_and_are_named_in_order() {
        let mut fleet = readings();
        fleet.machines[0].reading = MachineReadingValue::Live { value: state() };
        assert_eq!(
            fold(&fleet.machines, |_| panic!("no ancestry needed")).unwrap(),
            fleet.set_aside
        );
    }

    #[test]
    fn stale_registrations_are_sorted_once_unless_current_anywhere() {
        let mut fleet = readings();
        let mut local = state();
        local.works.clear();
        let mut cached = local.clone();
        let registrations = &local.repositories;
        let expected = registrations[1..]
            .iter()
            .map(|r| r.repository_id.clone())
            .collect::<Vec<_>>();
        local.repositories.reverse();
        fleet.machines[0].reading = MachineReadingValue::Live { value: local };
        let mut with_cache = |value: MachineState| {
            fleet.machines[1].reading = MachineReadingValue::Cached {
                at: value.observed_at,
                value,
            };
            fold(&fleet.machines[..2], |_| panic!("no execution")).unwrap()
        };
        assert_eq!(
            with_cache(cached.clone()),
            SetAside::Known {
                repositories: expected.clone()
            }
        );
        cached.repositories[1].standing = RegistrationStanding::Current;
        assert_eq!(
            with_cache(cached),
            SetAside::Known {
                repositories: expected[1..].to_vec()
            }
        );
    }

    #[test]
    fn any_reported_work_even_cached_protects_its_repository() {
        let mut fleet: FleetState = serde_json::from_str(include_str!(
            "../../../tests/fixtures/dto/contract_fleet_known.json"
        ))
        .unwrap();
        assert_eq!(
            fold(&fleet.machines, |_| panic!("no execution")).unwrap(),
            fleet.set_aside
        );
        let SetAside::Known { repositories } = &fleet.set_aside else {
            panic!()
        };

        // Even a row with no visible activity is authoritative once reported.
        let mut value = state();
        value.repositories.clear();
        value.works.truncate(1);
        let work = &mut value.works[0];
        work.attended = false;
        work.sessions.clear();
        work.workspaces.clear();
        work.primary_run = None;
        work.status = loopflow_model::contract::WorkExecutionStatus::Idle;
        work.checkpoints.clear();
        let id = work.work_id.clone();
        fleet.machines.push(readings().machines.remove(1));
        for reading in [
            MachineReadingValue::Live {
                value: value.clone(),
            },
            MachineReadingValue::Cached {
                at: value.observed_at,
                value,
            },
        ] {
            fleet.machines[1].reading = reading;
            let result = fold(&fleet.machines, |works| {
                assert_eq!(works, &HashSet::from([&id]));
                Ok(HashSet::from([repositories[0].clone()]))
            })
            .unwrap();
            assert_eq!(
                result,
                SetAside::Known {
                    repositories: vec![]
                }
            );
        }
    }
}
