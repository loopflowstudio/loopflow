//! The owning Machine discovers models using its installed native clients.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use loopflow_harness::HarnessKind;
use loopflow_model::contract::{HarnessCatalog, HarnessCatalogEntry, HarnessModelOption};
use serde::Deserialize;

use super::codex_rpc::Connection;
use crate::{observe, os_process};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const HARNESSES: [HarnessKind; 5] = [
    HarnessKind::Claude,
    HarnessKind::Codex,
    HarnessKind::Antigravity,
    HarnessKind::OpenCode,
    HarnessKind::Pi,
];

pub(crate) async fn discover() -> HarnessCatalog {
    HarnessCatalog {
        harnesses: futures_util::future::join_all(HARNESSES.map(discover_harness)).await,
        observed_at: time::OffsetDateTime::now_utc().unix_timestamp(),
    }
}

async fn discover_harness(kind: HarnessKind) -> HarnessCatalogEntry {
    let mut entry = HarnessCatalogEntry {
        harness: kind.as_str().to_owned(),
        label: kind.display_name().to_owned(),
        installed: false,
        model_switch: kind.harness().model_switch_capability(),
        models: Vec::new(),
        models_error: None,
    };
    let Some(program) = os_process::which_on_path(Path::new(kind.as_str())) else {
        return entry;
    };
    entry.installed = true;
    let result = match kind {
        HarnessKind::Codex => tokio::time::timeout(PROBE_TIMEOUT, codex(&program))
            .await
            .context("model discovery timed out")
            .and_then(|result| result),
        HarnessKind::Claude => Ok(kind
            .harness()
            .model_rungs()
            .iter()
            .map(|id| model(id, id, false))
            .collect()),
        HarnessKind::Antigravity => {
            command_models(program, "models", |line| {
                let (id, label) = line.split_once('\t')?;
                Some(model(id.trim(), label.trim(), false))
            })
            .await
        }
        HarnessKind::OpenCode => {
            command_models(program, "models", |line| {
                let id = line.trim();
                HarnessKind::OpenCode.harness().validate_model(id).ok()?;
                Some(model(id, id, true))
            })
            .await
        }
        HarnessKind::Pi => command_models(program, "--list-models", pi_model).await,
    };
    match result {
        Ok(models) => entry.models = models,
        Err(error) => entry.models_error = Some(format!("{}: {error}", kind.display_name())),
    }
    entry
}

async fn codex(program: &Path) -> Result<Vec<HarnessModelOption>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Model {
        id: String,
        display_name: String,
        is_default: bool,
        #[serde(default)]
        hidden: bool,
    }

    let mut command = tokio::process::Command::new(program);
    command.arg("app-server");
    observe::record_spawn();
    let mut connection = Connection::start(&mut command)
        .await
        .map_err(|_| anyhow::anyhow!("could not start model discovery"))?;
    let mut cursor = None::<String>;
    let mut models = Vec::new();
    loop {
        let reply = connection
            .request_raw(
                "model/list",
                serde_json::json!({ "cursor": cursor, "includeHidden": false }),
            )
            .await
            .map_err(|_| anyhow::anyhow!("could not list models"))?;
        let page: Vec<Model> = serde_json::from_value(reply["result"]["data"].clone())
            .map_err(|_| anyhow::anyhow!("invalid model list"))?;
        models.extend(
            page.into_iter()
                .filter(|row| !row.hidden)
                .map(|row| HarnessModelOption {
                    id: row.id,
                    label: row.display_name,
                    monospace: false,
                    is_default: row.is_default,
                }),
        );
        let Some(next) = reply["result"]["nextCursor"].as_str() else {
            return Ok(models);
        };
        ensure!(
            cursor.as_deref() != Some(next),
            "model list cursor did not advance"
        );
        cursor = Some(next.to_owned());
    }
}

async fn command_models(
    program: PathBuf,
    argument: &'static str,
    parse: fn(&str) -> Option<HarnessModelOption>,
) -> Result<Vec<HarnessModelOption>> {
    tokio::task::spawn_blocking(move || {
        observe::record_spawn();
        let output =
            os_process::bounded_output(Command::new(program).arg(argument), PROBE_TIMEOUT)?;
        ensure!(
            output.status.success(),
            "model listing exited with {}",
            output.status
        );
        let stdout = std::str::from_utf8(&output.stdout).context("invalid model list")?;
        Ok(stdout.lines().filter_map(parse).collect())
    })
    .await
    .context("model discovery worker stopped")?
}

fn pi_model(line: &str) -> Option<HarnessModelOption> {
    let mut columns = line.split_whitespace();
    let provider = columns.next()?;
    let name = columns.next()?;
    let context = columns.next()?;
    if !context.starts_with(|ch: char| ch.is_ascii_digit()) {
        return None;
    }
    let id = format!("{provider}/{name}");
    Some(model(&id, &id, true))
}

fn model(id: &str, label: &str, monospace: bool) -> HarnessModelOption {
    HarnessModelOption {
        id: id.to_owned(),
        label: label.to_owned(),
        monospace,
        is_default: false,
    }
}
