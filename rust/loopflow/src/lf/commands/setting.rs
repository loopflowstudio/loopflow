//! Inspect and edit configuration from the CLI using the same operations as Desktop.
use std::path::{Path, PathBuf};

use loopflow_execution::config::files::Destination;
use loopflow_execution::config::{keys, settings};
use loopflow_execution::engine::config::{
    scope, work_label, Declaration, ScopeTarget, SettingEdit,
};
use loopflow_execution::read_stream::{self, Subscription, Transport, Watch};

/// Which file a setting is declared in; `lf --wave <name>` selects a Wave's.
#[derive(clap::Args, Debug, Clone, Copy)]
pub struct DestinationArgs {
    /// Every repository
    #[arg(long)]
    pub global: bool,
    /// Keep the declaration on this Machine in .lf/config.local.yaml
    #[arg(long, conflicts_with_all = ["global", "config_shared"])]
    pub local: bool,
    /// Read the committed repository configuration
    #[arg(long, id = "config_shared", conflicts_with = "global")]
    pub shared: bool,
}

impl DestinationArgs {
    pub fn destination(self, repo: &Path, wave: Option<&str>) -> anyhow::Result<Destination> {
        Destination::from_cli(repo, wave, self.global, self.shared)
    }
}

pub(super) fn print_declaration(
    declaration: &Declaration,
    repo: &Path,
    key: &str,
    edit: SettingEdit<'_>,
    json: bool,
) -> anyhow::Result<()> {
    let target = || {
        if settings::is_work_locator(&declaration.path) {
            settings::locator_work(&declaration.path).map_or_else(
                || {
                    repo.file_name()
                        .unwrap_or(repo.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                },
                |id| work_label(&id),
            )
        } else {
            declaration.path.display().to_string()
        }
    };
    // The comma spelling still saves until LOO-875 removes it.
    let warning = match edit {
        SettingEdit::Set(value) if key.rsplit('.').next() == Some("default_agent") => {
            settings::old_default_agent_warning(value)
        }
        _ => None,
    };
    if let Some(warning) = warning {
        eprintln!("warning: {}: {warning}", target());
    }
    if json {
        println!("{}", serde_json::to_string_pretty(declaration)?);
    } else if matches!(edit, SettingEdit::Get) && !declaration.value.is_null() {
        print!("{}", serde_yaml_ng::to_string(&declaration.value)?);
    } else {
        let parts: Vec<_> = key.split('.').collect();
        let key = if keys::tracker_path(&parts).is_some() {
            declaration.key.clone()
        } else {
            keys::typed(&parts).join(".")
        };
        let target = target();
        match edit {
            SettingEdit::Get => println!("{target}: no {key}"),
            SettingEdit::Set(_) => println!("{target}: {key} saved"),
            SettingEdit::Unset => println!("{target}: {key} unset"),
        }
    }
    Ok(())
}

#[derive(clap::Args, Debug)]
pub struct ScopeArgs {
    /// Read only your global preferences, outside any checkout
    #[arg(long)]
    global: bool,
    /// Resolve the settings a launch of this Skill gets
    #[arg(long, conflicts_with = "graph")]
    skill: Option<String>,
    /// Resolve the settings this Graph's --step gets
    #[arg(long, requires = "step")]
    graph: Option<String>,
    /// The Graph step to resolve
    #[arg(long, requires = "graph")]
    step: Option<String>,
    /// Print JSON (the only format; required by --subscribe)
    #[arg(long)]
    json: bool,
    /// Print a reading whenever a settings file changes, until stdin closes
    #[arg(short = 's', long, requires = "json")]
    subscribe: bool,
    #[command(flatten)]
    selection: crate::lf::Selection,
}

impl ScopeArgs {
    pub fn run(
        &self,
        wave: Option<&str>,
        work: Option<&str>,
        checkout: impl FnOnce() -> anyhow::Result<PathBuf>,
    ) -> anyhow::Result<()> {
        let directory = (!self.global).then(checkout).transpose()?;
        let target = ScopeTarget::from_options(
            self.skill.as_deref(),
            self.graph.as_deref(),
            self.step.as_deref(),
        )?;
        read_stream::select_output(
            (!self.selection.select.is_empty()).then(|| self.selection.select.clone()),
        );
        if self.subscribe {
            return subscribe_scope(
                directory,
                wave.map(str::to_owned),
                work.map(str::to_owned),
                target,
                Transport::Stdio,
            )
            .map(drop);
        }
        let reading = scope(directory.as_deref(), wave, work, &target)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&read_stream::selected_answer(&reading)?)?
        );
        Ok(())
    }
}

pub(super) fn subscribe_scope(
    directory: Option<PathBuf>,
    wave: Option<String>,
    work: Option<String>,
    target: ScopeTarget,
    transport: Transport,
) -> anyhow::Result<Option<Subscription>> {
    read_stream::start(
        if directory.is_some() {
            Watch::Planning
        } else {
            Watch::Files
        },
        (),
        move |_, ()| {
            std::future::ready(scope(
                directory.as_deref(),
                wave.as_deref(),
                work.as_deref(),
                &target,
            ))
        },
        transport,
    )
}
