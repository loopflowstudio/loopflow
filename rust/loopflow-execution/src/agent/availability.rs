//! Launch choices on the Machine that runs the provider. Read each client's
//! status once per selection, including when several models share a harness.
use std::collections::BTreeMap;

use loopflow_harness::HarnessKind;
use loopflow_storage::session::TurnRoute;

use super::AgentFallbacks;
use crate::config::{Agent, Config};
use crate::error::LoadError;

#[derive(Debug, Default)]
pub struct MachineAgents {
    checked: BTreeMap<HarnessKind, Option<String>>,
}

impl MachineAgents {
    pub(crate) fn failure(&mut self, kind: HarnessKind) -> Option<&str> {
        self.checked
            .entry(kind)
            .or_insert_with(|| unavailable(kind))
            .as_deref()
    }

    pub(crate) fn for_prompt(
        &mut self,
        config: &Config,
        mode: crate::harness::Mode,
    ) -> Result<(Agent, AgentFallbacks), LoadError> {
        let (agent, rest) = self.choose(config)?;
        if mode == crate::harness::Mode::Headless && crate::journal::graph_step() {
            // An explicit worker stays on its harness. Report a missing login
            // before admitting a worker that would just wait for sign-in.
            if let Some(reason) = self.failure(agent.harness) {
                return Err(LoadError::HarnessUnavailable(reason.to_owned()));
            }
            if let Some(first) = config.agent_order().first() {
                let first = Agent::parse(first)?;
                if let Some(reason) = self.failure(first.harness) {
                    let error = super::_single_line_evidence(
                        &loopflow_harness::sanitize_error_message(reason),
                    );
                    tracing::warn!(agent = %first, failure = "agent unavailable before launch", %error, next = %agent, "moving to the next agent");
                    eprintln!("{}", super::_agent_move(&first, &error, "", 0, &agent));
                    super::_record_limit_move(first.harness.as_str(), &error, &agent);
                }
            }
        }
        Ok((agent, rest))
    }

    /// The agent a launch binds: the first usable one, else the configured
    /// choice, whose client then says why it cannot start.
    pub(crate) fn choose(&mut self, config: &Config) -> Result<(Agent, AgentFallbacks), LoadError> {
        match self.resolve(config) {
            Err(LoadError::HarnessUnavailable(_)) => AgentFallbacks::resolve_config(config),
            resolved => resolved,
        }
    }

    /// Keep a pinned agent exact. With preferences, start at the first
    /// usable model and retain the configured quota fallbacks behind it,
    /// unchecked: a status probe runs the client, so only the start pays one.
    pub(crate) fn resolve(
        &mut self,
        config: &Config,
    ) -> Result<(Agent, AgentFallbacks), LoadError> {
        let (first, fallbacks) = AgentFallbacks::resolve_config(config)?;
        let AgentFallbacks::Configured(rest) = fallbacks else {
            return Ok((first, fallbacks));
        };
        let mut order = std::iter::once(first).chain(rest);
        if let Some(start) = order
            .by_ref()
            .find(|agent| self.failure(agent.harness).is_none())
        {
            return Ok((start, AgentFallbacks::Configured(order.collect())));
        }
        // A Machine may have a native login outside the portable preferences.
        // This last resort is for initial selection only, never a quota move.
        for kind in HarnessKind::ALL {
            if self.failure(kind).is_none() {
                let agent = Agent {
                    harness: kind,
                    model: None,
                }
                .with_configured_model(config);
                return Ok((agent, AgentFallbacks::Configured(Vec::new())));
            }
        }
        Err(LoadError::HarnessUnavailable(
            self.checked
                .values()
                .flatten()
                .cloned()
                .collect::<Vec<_>>()
                .join("; "),
        ))
    }
}

/// Called after choosing on the execution Machine, before provider effects.
pub(crate) fn selection_route(config: &Config, selected: &Agent) -> Result<TurnRoute, LoadError> {
    let (preferred, _) = config.resolve_agents()?;
    Ok(TurnRoute {
        agent: preferred.to_string(),
        fallback_reason: (preferred != *selected).then_some("agent_unavailable"),
    })
}

fn unavailable(kind: HarnessKind) -> Option<String> {
    if !crate::harness::launcher(kind).installed() {
        return Some(super::missing_agent_message(kind));
    }
    crate::machine::login::missing_login(kind.as_str(), &BTreeMap::new())
        .map(|reason| format!("{reason}; {}", super::_sign_in_advice(kind)))
}

#[cfg(test)]
mod tests {
    use super::{selection_route, MachineAgents};
    use crate::config::Config;
    use loopflow_harness::HarnessKind;

    #[test]
    fn an_absent_preference_uses_the_configured_model_before_an_unlisted_harness() {
        let config = Config {
            default_agent: Some("agy".into()),
            agents: vec!["claude:haiku".into(), "codex:small".into()],
            ..Default::default()
        };
        let mut machine = MachineAgents::default();
        for kind in HarnessKind::ALL {
            machine
                .checked
                .insert(kind, Some(format!("{} unavailable", kind.as_str())));
        }
        let missing = machine.resolve(&config).unwrap_err().to_string();
        for kind in HarnessKind::ALL {
            assert!(missing.contains(&format!("{} unavailable", kind.as_str())));
        }
        machine.checked.insert(HarnessKind::Codex, None);
        assert_eq!(
            machine.resolve(&config).unwrap().0.to_string(),
            "codex:small"
        );
        machine.checked.insert(HarnessKind::Claude, None);
        let (agent, fallbacks) = machine.resolve(&config).unwrap();
        assert_eq!(agent.to_string(), "claude:haiku");
        let route = selection_route(&config, &agent).unwrap();
        assert_eq!(route.agent, "agy");
        assert_eq!(route.fallback_reason, Some("agent_unavailable"));
        assert_eq!(fallbacks.as_slice()[0].to_string(), "codex:small");
        let outside = Config {
            agents: Vec::new(),
            ..config
        };
        assert_eq!(machine.resolve(&outside).unwrap().0.to_string(), "claude");
    }
}
