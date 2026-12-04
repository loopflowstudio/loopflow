use anyhow::Result;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::Launch;
use crate::os_process::ProviderLaunch;
use crate::steer::ClaimedSteers;

/// The caller's launch location and environment, alongside Machine-owned state.
pub struct LaunchContext {
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
    pub home: PathBuf,
    pub input_directory: Option<PathBuf>,
    pub steers: Option<ClaimedSteers>,
}

impl LaunchContext {
    pub fn current(launch: &Launch<'_>, cwd: &Path) -> Result<Self> {
        Ok(Self {
            env: std::env::vars_os()
                .filter_map(|(name, value)| {
                    Some((name.into_string().ok()?, value.into_string().ok()?))
                })
                .collect(),
            cwd: cwd.to_owned(),
            home: crate::store::lf_home_dir(),
            input_directory: None,
            steers: launch
                .config
                .env
                .get(crate::steer::WAKE_STEERS_ENV)
                .map(|encoded| serde_json::from_str(encoded))
                .transpose()?,
        })
    }

    pub(super) fn provider(&self, launch: &Launch<'_>) -> ProviderLaunch {
        let cwd = self.cwd.clone();
        super::common::prepare_scratch(&cwd);
        let mut env = self.env.clone();
        for name in crate::agent::caller_session_env().chain(["LOOPFLOW_DIRECTIVE_FILE"]) {
            env.remove(name);
        }
        env.insert("PWD".into(), cwd.to_string_lossy().into_owned());
        env.extend(launch.config.env.clone());
        crate::provider_auth::configure_provider_env(
            launch.harness.kind(),
            &launch.recording.store,
            &mut env,
        );
        env.remove(crate::context_block::CONTEXT_DELIVERY_ENV);
        env.remove(crate::steer::WAKE_STEERS_ENV);
        ProviderLaunch {
            argv: vec![launch.harness.kind().as_str().into()],
            cwd,
            env,
            stdin: None,
            stderr: None,
            lifeline: None,
        }
    }
}

impl std::fmt::Debug for LaunchContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchContext")
            .field("cwd", &self.cwd)
            .field("home", &self.home)
            .finish_non_exhaustive()
    }
}
