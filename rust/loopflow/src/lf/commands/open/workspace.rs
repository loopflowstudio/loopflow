//! Fresh native overviews. Hosts own the layout after creation.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde_json::Value;

use super::{
    cmux, herdr, rex::Rex, OpenArgs, OpenHost, OpenReceipt, OpenReport, OpenStatus, Resolved,
};
use super::{ContextExplanation, ContextFact, Registered, Store};
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::selections::WorkspaceTask;
use loopflow_storage::sqlite::work_tree::WorkListQuery;
use loopflow_storage::sqlite::SqliteStore;

/// Where a Task's tab opens: its recorded checkout, else the repository.
fn tool_cwd<'a>(task: &'a WorkspaceTask, repo: &'a Path) -> &'a Path {
    task.checkout
        .as_deref()
        .map(Path::new)
        .filter(|cwd| cwd.is_dir())
        .unwrap_or(repo)
}

fn label(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(128).collect()
}

// ---------------------------------------------------------------------------
// Native hosts
// ---------------------------------------------------------------------------

/// One host and its caller context, resolved for this command only.
enum Native {
    Rex(Rex),
    Herdr(herdr::Herdr),
    Cmux(cmux::Cmux),
}

/// The outer container for this launch: a Rex session, Herdr workspace or cmux
/// group. `None` in cmux means the caller's ungrouped window.
#[derive(Debug, Clone)]
struct Container {
    id: Option<String>,
    /// Herdr creates a workspace with one empty tab for the first conversation.
    spare_tab: Option<String>,
}

impl Container {
    fn existing(id: impl Into<String>) -> Self {
        Self {
            id: Some(id.into()),
            spare_tab: None,
        }
    }
}

impl Native {
    fn resolve(host: OpenHost, server: Option<&str>) -> Result<Self> {
        Ok(match host {
            OpenHost::Rex => Self::Rex(Rex::local(server)?),
            OpenHost::Herdr => Self::Herdr(herdr::Herdr::local()?),
            OpenHost::Cmux => Self::Cmux(cmux::Cmux::local()?),
            other => bail!("{} has no native workspace renderer", other.label()),
        })
    }

    fn block(&self, label: &str, cwd: &Path, argv: Vec<String>) -> Value {
        match self {
            Self::Rex(rex) => rex.block(label, cwd, argv),
            Self::Herdr(_) => herdr::terminal(label, cwd, argv),
            Self::Cmux(_) => cmux::terminal(label, cwd, argv),
        }
    }

    /// The container the caller is in, when there is one.
    fn here(&self) -> Result<Option<Container>> {
        Ok(match self {
            Self::Rex(rex) => rex
                .caller
                .as_ref()
                .map(|caller| Container::existing(&caller.session)),
            Self::Herdr(herdr) => herdr.here()?.map(Container::existing),
            // The caller's group, else its window (cmux's default placement).
            Self::Cmux(cmux) => Some(Container {
                id: cmux.caller_group()?,
                spare_tab: None,
            }),
        })
    }

    fn create_container(&self, name: &str, cwd: &Path) -> Result<Container> {
        let name = label(name);
        match self {
            Self::Rex(rex) => Ok(Container::existing(rex.create_session(&name)?)),
            Self::Herdr(herdr) => {
                let (workspace, tab) = herdr.create_workspace(&name, cwd)?;
                Ok(Container {
                    id: Some(workspace),
                    spare_tab: Some(tab),
                })
            }
            Self::Cmux(cmux) => Ok(Container::existing(cmux.create_group(&name, cwd)?)),
        }
    }

    /// Add one conversation to the container.
    fn add_tab(
        &self,
        container: &mut Container,
        name: &str,
        cwd: &Path,
        layout: Value,
    ) -> Result<String> {
        let name = label(name);
        match self {
            Self::Rex(rex) => {
                let session = container
                    .id
                    .as_deref()
                    .context("Rex session is unavailable")?;
                rex.create_window(session, &name, layout)
            }
            Self::Herdr(herdr) => {
                let tab = match container.spare_tab.take() {
                    Some(tab) => tab,
                    None => herdr.create_tab(
                        container
                            .id
                            .as_deref()
                            .context("Herdr workspace is unavailable")?,
                        &name,
                        cwd,
                    )?,
                };
                herdr.apply(&tab, &name, layout)
            }
            Self::Cmux(cmux) => cmux.create_workspace(container.id.as_deref(), &name, cwd, &layout),
        }
    }

    fn focus(&self, container: &Container, tab: &str) -> String {
        let result = match self {
            Self::Rex(rex) => rex.focus(
                container.id.as_deref().expect("Rex tabs have a session"),
                tab,
            ),
            Self::Herdr(herdr) => herdr.focus(tab).map(|()| "Selected in Herdr".into()),
            Self::Cmux(cmux) => cmux.focus(tab).map(|()| "Selected in cmux".into()),
        };
        result.unwrap_or_else(|error| format!("Created; display selection failed: {error:#}"))
    }
}

// ---------------------------------------------------------------------------
// Opening
// ---------------------------------------------------------------------------

/// The root of a native overview. A repository or Wave adds its children
/// after its own conversation. The portfolio has no conversation of its own.
enum OpenScope {
    All,
    Area {
        target: Box<Resolved>,
        wave: Option<WorkId>,
    },
}

struct Tab {
    target: Resolved,
    work: Option<WorkId>,
}

fn active_paths(store: &SqliteStore) -> Result<Vec<PathBuf>> {
    let mut paths = store.active_repository_paths()?;
    paths.sort_by(|a, b| {
        super::folder_name(a)
            .cmp(&super::folder_name(b))
            .then(a.cmp(b))
    });
    let mut seen = BTreeSet::new();
    paths.retain(|path| seen.insert(path.canonicalize().unwrap_or_else(|_| path.clone())));
    Ok(paths)
}

fn wave_id(store: &Store, path: &Path, name: &str) -> Result<WorkId> {
    anyhow::ensure!(
        !name.split('/').any(str::is_empty),
        "Expected <repo>/<wave>"
    );
    store
        .sqlite
        .work_at(&path.to_string_lossy(), name)?
        .filter(|row| row.short_name.is_some() && row.ended_at.is_none() && row.identifier == name)
        .map(|row| row.id)
        .with_context(|| format!("No open Wave named {name} in {}", path.display()))
}

fn area(store: &Store, path: &Path, wave: Option<&str>, registered: &[Registered]) -> Result<Tab> {
    let mut context = ContextExplanation::empty();
    context.repository_path = ContextFact::bound(path.display(), "registry");
    let work = wave.map(|name| wave_id(store, path, name)).transpose()?;
    if let Some(id) = &work {
        context.wave = ContextFact::bound(id, "registry");
    }
    let target = super::describe(Some(store), &context, None, None, registered)?;
    Ok(Tab { target, work })
}

impl OpenScope {
    fn resolve(
        cli: &crate::lf::Cli,
        args: &OpenArgs,
        store: Option<&Store>,
        registered: &[Registered],
    ) -> Result<Self> {
        let Some(scope) = &args.scope else {
            let target = super::overview(cli, &args.selection)?;
            let wave = target
                .wave
                .as_deref()
                .map(|name| {
                    let store = store.context("Work registry is unavailable")?;
                    wave_id(store, &target.repository_path, name)
                })
                .transpose()?;
            return Ok(Self::Area {
                target: Box::new(target),
                wave,
            });
        };
        if scope == "all" {
            return Ok(Self::All);
        }
        let (repo, wave) = scope
            .split_once('/')
            .map_or((scope.as_str(), None), |(repo, wave)| (repo, Some(wave)));
        let store = store.context("Work registry is unavailable")?;
        let mut paths = active_paths(&store.sqlite)?;
        paths.retain(|path| super::folder_name(path) == Some(repo));
        let path = match paths.as_slice() {
            [path] => path,
            [] => bail!("No active repository named {repo} is registered on this Machine"),
            _ => {
                let choices = paths
                    .iter()
                    .map(|path| {
                        super::fallback_text(&[
                            "lf".into(),
                            "--cwd".into(),
                            path.display().to_string(),
                            "open".into(),
                            "--workspace".into(),
                        ])
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                bail!("Several repositories are named {repo}. Choose one:\n{choices}")
            }
        };
        anyhow::ensure!(
            path.is_dir(),
            "Repository directory is missing: {}",
            path.display()
        );
        let Tab { mut target, work } = area(store, path, wave, registered)?;
        target.overview = true;
        Ok(Self::Area {
            target: Box::new(target),
            wave: work,
        })
    }

    fn name(&self) -> String {
        match self {
            Self::All => "all".into(),
            Self::Area { target, .. } => match &target.wave {
                Some(wave) => format!("{}/{wave}", target.url.repository),
                None => target.url.repository.clone(),
            },
        }
    }

    fn tabs(
        self,
        store: Option<&Store>,
        registered: &[Registered],
        unknown: &mut Vec<String>,
    ) -> Result<Vec<Tab>> {
        let mut tabs = Vec::new();
        let Self::Area { mut target, wave } = self else {
            if let Some(store) = store {
                for path in active_paths(&store.sqlite)? {
                    if path.is_dir() {
                        tabs.push(area(store, &path, None, registered)?);
                    } else {
                        unknown.push(format!("Missing repository directory: {}", path.display()));
                    }
                }
            }
            return Ok(tabs);
        };
        target.overview = false;
        target.label = target
            .wave
            .clone()
            .unwrap_or_else(|| target.url.repository.clone());
        let path = target.repository_path.clone();
        let repository = target.repository_id.clone();
        tabs.push(Tab {
            target: *target,
            work: wave.clone(),
        });
        let (Some(store), Some(repository)) = (store, repository) else {
            return Ok(tabs);
        };
        let sqlite = &store.sqlite;
        let mut context = ContextExplanation::empty();
        context.repository_path = ContextFact::bound(path.display(), "registry");
        if wave.is_none() {
            let query = WorkListQuery {
                named: true,
                depth: Some(1),
                ..Default::default()
            };
            for row in sqlite.work_list(&path.to_string_lossy(), &query)? {
                context.wave = ContextFact::bound(&row.work.id, "registry");
                let mut target = super::describe(Some(store), &context, None, None, registered)?;
                target.label = row.work.identifier;
                tabs.push(Tab {
                    target,
                    work: Some(row.work.id),
                });
            }
            context.wave = ContextFact::Unbound;
        }
        let local = loopflow_execution::store::machines::local_machine(sqlite)?.id;
        context.machine = ContextFact::bound(&local, "local");
        for task in
            sqlite.open_workspace_tasks(&RepositoryId::parse(&repository)?, wave.as_ref())?
        {
            let route = match loopflow_execution::store::ownership::task_execution_route(
                sqlite, &task.id,
            ) {
                Ok(route) => route,
                Err(error) => {
                    unknown.push(format!(
                        "{}: execution Machine unavailable: {error}",
                        task.title
                    ));
                    continue;
                }
            };
            context.task = ContextFact::bound(&task.id, "registry");
            context.execution_machine = ContextFact::bound(&route.machine_id, "route");
            let cwd = (route.machine_id == local).then(|| tool_cwd(&task, &path).to_owned());
            let target = super::describe(Some(store), &context, None, cwd, registered)?;
            tabs.push(Tab {
                target,
                work: Some(WorkId::parse(task.id.as_str())?),
            });
        }
        Ok(tabs)
    }
}

pub(super) fn run(cli: &crate::lf::Cli, args: &OpenArgs, explain: bool) -> Result<()> {
    let store = loopflow_execution::store::read_existing_registry()?;
    let store = store.as_ref();
    let registered = super::registered(store)?;
    let scope = OpenScope::resolve(cli, args, store, &registered)?;
    let mut route = super::route(args.selection.host);
    let host = route.host.expect("host selection always names a host");
    if !explain && args.selection.link {
        if let OpenScope::Area { target, .. } = scope {
            return super::print_links(cli, (vec![*target], vec![]), &args.selection, route);
        }
    }
    anyhow::ensure!(
        args.selection.server.is_none() || host == OpenHost::Rex,
        "--server selects a Rex server"
    );
    if host == OpenHost::Desktop && (!explain || args.selection.host == OpenHost::Desktop) {
        let OpenScope::Area { target, .. } = &scope else {
            bail!("Desktop does not support --scope all");
        };
        if explain {
            return super::print_links(
                cli,
                (vec![target.as_ref().clone()], vec![]),
                &args.selection,
                route,
            );
        }
        return super::desktop_overview(cli, args, target);
    }
    let name = label(&scope.name());
    let mut unknown = Vec::new();
    let tabs = scope.tabs(store, &registered, &mut unknown)?;
    if explain || args.selection.link {
        route.reason = format!("{} in {name}", route.reason);
        return super::print_links(
            cli,
            (tabs.into_iter().map(|tab| tab.target).collect(), unknown),
            &args.selection,
            route,
        );
    }
    anyhow::ensure!(
        matches!(host, OpenHost::Rex | OpenHost::Herdr | OpenHost::Cmux),
        "{} does not support workspaces",
        host.label()
    );
    let Some(first) = tabs.first() else {
        return super::print_report(
            OpenReport {
                receipts: vec![OpenReceipt {
                    label: name,
                    url: String::new(),
                    host: Some(host),
                    destination: None,
                    container: None,
                    status: OpenStatus::Opening,
                    reason: Some("No active repositories on disk. Nothing was created.".into()),
                    fallback_argv: vec!["lf".into(), "open".into(), "--scope".into(), "all".into()],
                }],
                unknown,
            },
            cli.json,
        );
    };
    let opened = Native::resolve(host, args.selection.server.as_deref()).and_then(|native| {
        let container = native.create_container(&name, &first.target.repository_path)?;
        Ok((native, container))
    });
    let (native, mut container) = match opened {
        Ok(pair) => pair,
        Err(error) => {
            let mut receipt = first.target.receipt(
                Some(host),
                None,
                OpenStatus::Failed,
                Some(format!("{error:#}")),
            );
            receipt.label = name;
            return super::print_report(
                OpenReport {
                    receipts: vec![receipt],
                    unknown,
                },
                cli.json,
            );
        }
    };
    let mut receipts = Vec::new();
    let mut focused = args.no_focus;
    for Tab { target, work } in tabs {
        let mut receipt = target.receipt(Some(host), None, OpenStatus::Opening, None);
        receipt.container = container.id.clone();
        let cwd = target.cwd();
        let argv = match &work {
            Some(id) => lf_argv(cwd, &["--work", id.as_str(), "open", "--here"]),
            None => lf_argv(cwd, &["open", "--here"]),
        };
        let opened = argv.and_then(|argv| {
            let layout = native.block("Conversation", cwd, argv);
            native.add_tab(&mut container, &target.label, cwd, layout)
        });
        if let Ok(tab) = &opened {
            if !focused {
                focused = true;
                receipt.reason = Some(native.focus(&container, tab));
            }
        }
        settle_receipt(&mut receipt, opened);
        receipts.push(receipt);
    }
    super::print_report(OpenReport { receipts, unknown }, cli.json)
}

/// One conversation tab, independent of any saved Task layout.
pub(super) fn conversation_tab(
    target: &Resolved,
    host: OpenHost,
    server: Option<&str>,
    argv: Vec<String>,
    focus: bool,
) -> Result<OpenReceipt> {
    let native = Native::resolve(host, server)?;
    let cwd = target.cwd();
    let mut container = match native.here()? {
        Some(here) => here,
        None => native.create_container(&target.label, cwd)?,
    };
    let layout = native.block("Conversation", cwd, argv);
    let tab = native.add_tab(&mut container, &target.destination_name(), cwd, layout)?;
    let reason = focus.then(|| native.focus(&container, &tab));
    let mut receipt = target.receipt(Some(host), Some(tab), OpenStatus::Opening, reason);
    receipt.container = container.id;
    Ok(receipt)
}

/// Record a tab's native result. A lost reply is reported, never retried.
fn settle_receipt(receipt: &mut OpenReceipt, opened: Result<String>) {
    match opened {
        Ok(tab) => {
            receipt.destination = Some(tab);
            if receipt.reason.is_none() {
                receipt.reason = Some("Created".into());
            }
        }
        Err(error) => {
            receipt.status = OpenStatus::Failed;
            receipt.reason = Some(format!(
                "{error:#}; nothing was retried, so inspect the host before opening again"
            ));
        }
    }
}

fn lf_argv(cwd: &Path, words: &[&str]) -> Result<Vec<String>> {
    // Tools belong to this opening. Keep an explicit private-Machine runtime, but
    // never hand a dev build's real-Machine panes to the installed release.
    let binary = if loopflow_execution::store::custom_home_selected() {
        loopflow_execution::os_process::resolve_lf_binary()?
    } else {
        std::env::current_exe()?
    };
    let mut argv = vec![
        binary.to_string_lossy().into_owned(),
        "--cwd".into(),
        cwd.to_string_lossy().into_owned(),
    ];
    argv.extend(words.iter().map(|word| (*word).into()));
    Ok(with_machine_home(argv))
}

fn with_machine_home(mut argv: Vec<String>) -> Vec<String> {
    if loopflow_execution::store::custom_home_selected() {
        argv.splice(
            0..0,
            [
                "env".into(),
                format!(
                    "LF_HOME={}",
                    loopflow_execution::store::lf_home_dir().display()
                ),
            ],
        );
    }
    argv
}

#[cfg(test)]
mod tests {
    #[test]
    fn real_machine_tools_keep_the_build_that_opened_them() {
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "LF_BIN"]);
        std::env::set_var("LF_BIN", "/old/installed/lf");
        let cwd = std::env::current_dir().unwrap();
        let argv = super::lf_argv(&cwd, &["resume", "existing"]).unwrap();
        assert_eq!(argv[0], std::env::current_exe().unwrap().to_string_lossy());
        assert_eq!(&argv[3..], &["resume", "existing"]);
    }
}
