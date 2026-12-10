/// The caller's prompt and provider flags for the Task Graph it launches.
#[doc(hidden)]
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use loopflow_storage::work::selection::DropSide;

pub mod aliases;
mod desktop_inputs;
pub use desktop_inputs::{PortfolioArgs, ShellArgs};
pub mod commands;
pub mod navigation;

/// `--select` on a read that takes `--subscribe`: the dotted paths its JSON
/// answer and frames keep. Only those reads declare it, so no other command
/// accepts a flag it would ignore.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct Selection {
    /// Keep only these dotted paths of the JSON answer, comma-separated (`task.identifier,pr.url`)
    #[arg(long = "select", value_delimiter = ',', value_name = "PATHS")]
    pub select: Vec<String>,
}

/// The `--select` paths of the read `args` names, if it declares and sets them.
pub fn selected_paths(args: &[String]) -> Option<Vec<String>> {
    use clap::CommandFactory;
    let matches = Cli::command().try_get_matches_from(args).ok()?;
    let mut level = &matches;
    loop {
        if let Ok(Some(paths)) = level.try_get_many::<String>("select") {
            return Some(paths.cloned().collect());
        }
        level = level.subcommand()?.1;
    }
}

#[derive(Parser, Debug, Default)]
#[command(name = "lf", bin_name = "lf", disable_help_subcommand = true)]
#[command(about = "Open Loopflow or run its CLI")]
#[command(version = crate::build_info::VERSION_LINE)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Explain this invocation's Work selection without executing it
    #[arg(long)]
    pub explain: bool,

    /// Emit supported output as JSON
    #[arg(long, global = true)]
    pub json: bool,

    /// Docs paths, globs, or directories to include in context
    #[arg(long = "docs", value_delimiter = ',')]
    pub docs: Vec<String>,

    /// Include clipboard content in prompt
    #[arg(short = 'c', long = "clipboard")]
    pub clipboard: bool,

    /// Select this conversation or all agent steps of this Graph (harness[:model])
    #[arg(short = 'a', long = "agent", global = true)]
    pub agent: Option<String>,

    #[arg(skip)]
    pub skill_input: Option<PathBuf>,
    #[arg(skip)]
    pub output_schema: Option<serde_json::Value>,
    #[arg(skip)]
    pub resolved_invocation: Option<loopflow_execution::skills::invocation::SkillInvocation>,

    /// Skip permission prompts in this conversation, over a configured `yolo: false`
    #[arg(long)]
    pub yolo: bool,

    /// Run interactively
    #[arg(short = 'i', long = "interactive", conflicts_with = "batch")]
    pub interactive: bool,

    /// Run headless: print the output and return when the work ends
    #[arg(short = 'b', long = "batch")]
    pub batch: bool,

    /// Show context accounting and diagnostic logs
    #[arg(short = 'v', long, global = true)]
    pub verbose: bool,

    /// Run the command on this saved Machine (label or ID); `forward.agent` lists Machines that also get this Machine's SSH agent
    #[arg(long, value_name = "MACHINE")]
    pub machine: Option<String>,

    /// Select Work by ID, name, path, or tracker identifier
    #[arg(long, value_name = "SELECTOR")]
    pub work: Option<String>,

    #[arg(skip)]
    pub wave: Option<String>,
    #[arg(skip)]
    pub task: Option<String>,
    #[arg(skip)]
    pub repository: Option<loopflow_model::durable::RepositoryId>,
    #[arg(skip)]
    pub remote_repo: Option<String>,

    /// Execute in an existing worktree by name or branch
    #[arg(long, value_name = "NAME")]
    pub ws: Option<String>,

    /// Run in this directory; Work still comes from `--work`
    #[arg(long, value_name = "PATH", conflicts_with = "ws")]
    pub cwd: Option<PathBuf>,

    /// The conversation `lf -b steer SESSION TEXT` continues.
    #[arg(skip)]
    pub resume: Option<String>,

    /// The prepared capture a conversation's fresh launch publishes.
    #[arg(skip)]
    pub prepared_capture: Option<String>,
}

impl Cli {
    pub fn setting_values(&self) -> anyhow::Result<serde_yaml_ng::Value> {
        let mut value = serde_yaml_ng::Value::Mapping(Default::default());
        for (key, enabled) in [
            ("yolo", self.yolo.then_some(true)),
            ("context.paste", self.clipboard.then_some(true)),
        ] {
            if let Some(enabled) = enabled {
                loopflow_execution::config::settings::insert(
                    &mut value,
                    &key.split('.').collect::<Vec<_>>(),
                    enabled.into(),
                );
            }
        }
        if let Some(agent) = &self.agent {
            loopflow_execution::config::settings::insert(
                &mut value,
                &["agent"],
                agent.clone().into(),
            );
        }
        if !self.docs.is_empty() {
            loopflow_execution::config::settings::insert(
                &mut value,
                &["context", "docs"],
                serde_yaml_ng::to_value(&self.docs)?,
            );
        }
        Ok(value)
    }

    /// The invocation was addressed to a repository, not just a directory.
    pub fn selects_repository(&self) -> bool {
        self.remote_repo.is_some() || self.repository.is_some()
    }

    pub fn task_run_mode(&self) -> loopflow_execution::ops::task::TaskRunMode {
        use loopflow_execution::ops::task::TaskRunMode;
        if self.batch {
            TaskRunMode::Headless
        } else {
            TaskRunMode::Stop
        }
    }

    /// `lf task auto on`: the Task's run, asked for auto.
    pub fn turns_auto_on(&self) -> bool {
        matches!(
            &self.command,
            Some(Commands::Task {
                cmd: TaskCommand::Auto {
                    cmd: AutoCommand::On { .. }
                }
            })
        )
    }

    pub fn may_launch_agent(&self) -> bool {
        match &self.command {
            None | Some(Commands::External(_) | Commands::Inline { .. }) => true,
            Some(Commands::Skill { cmd }) => matches!(cmd, SkillCommand::Run(_)),
            Some(Commands::Flow { cmd }) => matches!(cmd, FlowCommand::Run(_)),
            Some(Commands::Steer { .. }) => self.batch,
            Some(Commands::Graph { cmd }) => {
                matches!(
                    cmd,
                    GraphCommand::Run | GraphCommand::Continue { .. } | GraphCommand::External(_)
                )
            }
            Some(Commands::Task { cmd }) => matches!(
                cmd,
                TaskCommand::Run(_)
                    | TaskCommand::Create(TaskCreateArgs { run: true, .. })
                    | TaskCommand::Auto {
                        cmd: AutoCommand::On { .. }
                    }
            ),
            Some(Commands::Session { cmd }) => matches!(
                cmd,
                SessionCommand::Resume {
                    connection: SessionConnectionArgs { prepare: false, .. },
                    ..
                } | SessionCommand::New {
                    connection: SessionConnectionArgs { prepare: false, .. },
                    ..
                } | SessionCommand::Records(commands::history::HistoryCommand::Replay { .. })
            ),
            Some(Commands::Ws { cmd }) => match cmd {
                WsCommand::Commit { message, .. } => message.is_none(),
                WsCommand::Sync(args) => !args.plan && !args.abort && !args.manual,
                WsCommand::Publish { .. } | WsCommand::Submit(_) | WsCommand::Land { .. } => true,
            },
            Some(_) => false,
        }
    }

    /// A provider hook: the harness runs it on the agent's behalf, once per
    /// turn, event or tool call. Includes hooks an earlier lf left behind.
    pub fn harness_callback(&self) -> bool {
        match &self.command {
            Some(Commands::ContextBlock { .. }) => true,
            Some(Commands::External(parts)) => parts[0].starts_with("__"),
            _ => false,
        }
    }

    /// Reject argument combinations the derive cannot express, as the usage
    /// errors they are, before anything runs.
    pub fn checked(mut self) -> Result<Self, clap::Error> {
        if let Some(Commands::Run(_)) = &self.command {
            let Some(Commands::Run(args)) = self.command.take() else {
                unreachable!("matched the Run command");
            };
            self.command = Some(args.into_command(self.work.as_deref())?);
        }
        if let Some(Commands::Worktree {
            cmd: WorktreeCommand::Create(place),
        }) = &self.command
        {
            if let (Some(root), Some(local)) = (&self.work, &place.work) {
                if root != local {
                    return Err(clap::Error::raw(
                        clap::error::ErrorKind::ArgumentConflict,
                        "conflicting --work selections",
                    ));
                }
            }
            if self.work.is_some() || self.task.is_some() || place.work.is_some() {
                if place.plan || place.persistent || place.stack || place.name.is_some() {
                    return Err(clap::Error::raw(
                        clap::error::ErrorKind::ArgumentConflict,
                        "standalone placement options cannot be used when placing Work",
                    ));
                }
                let Some(Commands::Worktree {
                    cmd: WorktreeCommand::Create(place),
                }) = self.command.take()
                else {
                    unreachable!("matched Workspace placement");
                };
                self.command = Some(Commands::Task {
                    cmd: TaskCommand::Checkout {
                        issue: place.work,
                        name: place.branch_name,
                        stack_on: place.stack_on,
                        directive: None,
                        design: None,
                        recover_from: place.recover_from,
                    },
                });
            } else if place.name.is_none()
                || place.stack_on.is_some()
                || place.recover_from.is_some()
                || place.branch_name.is_some()
            {
                return Err(clap::Error::raw(
                    clap::error::ErrorKind::MissingRequiredArgument,
                    "select a Workspace name or pass --work WORK for Work placement",
                ));
            }
        }
        // Container reads and Session navigation accept the same selector in
        // either flag position. Keep the released checkout routing for callers
        // that explicitly supply both a Task and its Wave on older commands.
        let connects = matches!(
            &self.command,
            Some(Commands::Session {
                cmd: SessionCommand::Resume { .. } | SessionCommand::New { .. },
            })
        );
        let navigation = connects
            || matches!(
                &self.command,
                Some(Commands::Memory {
                    cmd: commands::memory::MemoryCommand::Budget { .. }
                })
            );
        let local_scope = match &mut self.command {
            Some(Commands::Task {
                cmd: TaskCommand::List(TaskListArgs { work, .. }),
            }) => Some((work, false)),
            Some(Commands::Memory {
                cmd: commands::memory::MemoryCommand::Budget { work },
            }) => Some((work, false)),
            Some(Commands::Usage(args)) => {
                if let Some(target) = args.target.take() {
                    match commands::target::resolve(&target) {
                        commands::target::TargetKind::Session => args.session = Some(target),
                        commands::target::TargetKind::Work => args.work = Some(target),
                    }
                }
                if args.session.is_none() && !args.binds && args.parent.is_none() {
                    Some((&mut args.work, args.project.is_some()))
                } else {
                    None
                }
            }
            Some(Commands::Session { cmd }) => match cmd {
                SessionCommand::Resume { connection, .. }
                | SessionCommand::New { connection, .. } => Some((&mut connection.work, false)),
                SessionCommand::List(args) => {
                    Some((&mut args.work, args.orphan || args.project.is_some()))
                }
                SessionCommand::Records(commands::history::HistoryCommand::Search {
                    work,
                    project,
                    ..
                }) => Some((work, project.is_some())),
                _ => None,
            },
            _ => None,
        };
        if let Some((local, incompatible)) = local_scope {
            let count = [
                local.is_some(),
                self.work.is_some(),
                self.task.is_some(),
                self.wave.is_some(),
            ]
            .into_iter()
            .filter(|set| *set)
            .count();
            if count > 1 || (count != 0 && incompatible) {
                return Err(clap::Error::raw(
                    clap::error::ErrorKind::ArgumentConflict,
                    "select one Work scope",
                ));
            }
            let selected = local
                .take()
                .or(self.work.take())
                .or(self.task.take())
                .or(self.wave.take());
            if navigation {
                self.work = selected;
            } else {
                *local = selected;
            }
        }
        // `lf open TARGET`: a positional that is not a Work link is a Session ID
        // or Work, the same grammar as `lf steer` and `lf usage`.
        if let Some(Commands::Open(open)) = &mut self.command {
            if open
                .selection
                .url
                .as_deref()
                .is_some_and(|text| !text.contains("://"))
            {
                let target = open.selection.url.take().expect("checked above");
                match commands::target::resolve(&target) {
                    commands::target::TargetKind::Session => {
                        if open.selection.session.is_some() {
                            return Err(clap::Error::raw(
                                clap::error::ErrorKind::ArgumentConflict,
                                "name the Session once: positionally or with --session",
                            ));
                        }
                        open.selection.session = Some(target);
                    }
                    commands::target::TargetKind::Work => {
                        if self.work.is_some() || self.task.is_some() || self.wave.is_some() {
                            return Err(clap::Error::raw(
                                clap::error::ErrorKind::ArgumentConflict,
                                "select one Work scope",
                            ));
                        }
                        self.work = Some(target);
                    }
                }
            }
        }
        let uses_work_scope = matches!(
            &self.command,
            Some(
                Commands::Open(_)
                    | Commands::Steer { .. }
                    | Commands::Memory { .. }
                    | Commands::Task {
                        cmd: TaskCommand::Status { .. }
                    }
                    | Commands::Config {
                        cmd: None | Some(ConfigCommand::Show { .. }),
                        ..
                    }
            )
        ) || matches!(&self.command, Some(Commands::Config { cmd: Some(cmd), .. }) if cmd.is_declaration());
        if uses_work_scope && !(self.task.is_some() && self.wave.is_some()) {
            self.work = self.work.take().or(self.task.take()).or(self.wave.take());
        }
        if let Some(Commands::Open(open)) = &mut self.command {
            if open.selection.machine.is_some()
                && (open.selection.session.is_none()
                    || self.task.is_some()
                    || self.wave.is_some()
                    || self.work.is_some()
                    || open.selection.url.is_some())
            {
                return Err(clap::Error::raw(clap::error::ErrorKind::ArgumentConflict,
                    "use --machine with --session for a Session on that Machine; Work selects its own Machine"));
            }
        }
        // `lf task auto on ISSUE` selects its Task as `--work` does: it runs it.
        if let Some(Commands::Task {
            cmd:
                TaskCommand::Auto {
                    cmd: AutoCommand::On { issue, .. },
                },
        }) = &mut self.command
        {
            if let Some(issue) = issue.take() {
                if self.task.as_ref().is_some_and(|task| task != &issue) {
                    return Err(clap::Error::raw(
                        clap::error::ErrorKind::ArgumentConflict,
                        format!(
                            "conflicting Task selections: {} and {issue}\n",
                            self.task.as_deref().unwrap_or_default()
                        ),
                    ));
                }
                self.task = Some(issue);
            }
        }
        if self.work.is_some()
            && !connects
            && !self.may_launch_agent()
            && !matches!(
                &self.command,
                Some(
                    Commands::Open(_)
                        | Commands::Page { .. }
                        | Commands::Steer { .. }
                        | Commands::Memory {
                            cmd: commands::memory::MemoryCommand::Budget { .. }
                                | commands::memory::MemoryCommand::Add { .. }
                                | commands::memory::MemoryCommand::List { .. }
                                | commands::memory::MemoryCommand::Promote { .. }
                                | commands::memory::MemoryCommand::Search { .. }
                        }
                        | Commands::Config {
                            cmd: None | Some(ConfigCommand::Show { .. } | ConfigCommand::Scope(_)),
                            ..
                        }
                        | Commands::Task {
                            cmd: TaskCommand::Status { .. }
                                | TaskCommand::Find { .. }
                                | TaskCommand::Grep { .. }
                                | TaskCommand::Symbols { .. }
                                | TaskCommand::Pause { .. }
                                | TaskCommand::Checkout { .. }
                                | TaskCommand::Auto { .. }
                        }
                        | Commands::Session {
                            cmd: SessionCommand::Transcript { .. }
                        }
                        | Commands::Ws { .. }
                        | Commands::Worktree { .. }
                        | Commands::Desktop { .. }
                )
            )
            && !matches!(&self.command, Some(Commands::Config { cmd: Some(cmd), .. }) if cmd.is_declaration())
        {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::ArgumentConflict,
                "--work is unavailable for this command",
            ));
        }
        if self.machine.is_some() {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::ArgumentConflict,
                "--machine addresses another Machine and cannot run here; `lf open` takes its own --machine\n",
            ));
        }
        if !self.may_launch_agent() && (self.yolo || !self.docs.is_empty() || self.clipboard) {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::ArgumentConflict,
                "--yolo, --docs, and --clipboard require an agent launch\n",
            ));
        }
        if matches!(&self.command, Some(Commands::Help { docs: true, path, .. }) if path.len() > 1)
        {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::TooManyValues,
                "lf help --docs accepts at most one guide topic",
            ));
        }
        self.check_json()?;
        Ok(self)
    }

    fn check_json(&self) -> Result<(), clap::Error> {
        use clap::error::ErrorKind;
        use commands::memory::MemoryCommand;

        let (requires_json, conflicts_with_json) = match &self.command {
            Some(
                Commands::Repo {
                    cmd:
                        Some(RepoCommand::Tracker {
                            subscribe: true, ..
                        }),
                    ..
                }
                | Commands::Memory {
                    cmd:
                        MemoryCommand::List {
                            subscribe: true, ..
                        },
                }
                | Commands::Session {
                    cmd:
                        SessionCommand::List(SessionListArgs {
                            finished: true,
                            subscribe: true,
                            ..
                        }),
                }
                | Commands::Config {
                    cmd:
                        Some(ConfigCommand::Scope(commands::setting::ScopeArgs {
                            subscribe: true, ..
                        })),
                    ..
                }
                | Commands::Machine {
                    cmd:
                        MachineCommand::Ready {
                            subscribe: true, ..
                        }
                        | MachineCommand::State {
                            subscribe: true, ..
                        },
                },
            ) => (Some("--subscribe requires --json"), None),
            Some(Commands::Session {
                cmd: SessionCommand::List(SessionListArgs { page: true, .. }),
            }) => (Some("--page requires --json"), None),
            Some(
                Commands::Desktop {
                    cmd:
                        DesktopCommand::View {
                            cmd: Some(DesktopViewCommand::List { .. }),
                            ..
                        },
                }
                | Commands::Plan {
                    cmd: PlanCommand::List { .. },
                },
            ) => (Some("this command requires --json"), None),
            Some(Commands::Session {
                cmd: SessionCommand::Receive { receipt: true, .. },
            }) => (None, Some("--receipt conflicts with --json")),
            Some(Commands::Session {
                cmd:
                    SessionCommand::Show {
                        views:
                            commands::history::ShowViews {
                                final_answer: true, ..
                            },
                        ..
                    },
            }) => (None, Some("--final conflicts with --json")),
            Some(Commands::Config {
                cmd: Some(ConfigCommand::Show { output, .. }),
                ..
            }) if output.all || output.explain => (
                None,
                Some("config show --all and --explain conflict with --json"),
            ),
            Some(Commands::Task {
                cmd: TaskCommand::Diff { difftool: true, .. },
            }) => (None, Some("--difftool conflicts with --json")),
            Some(Commands::Ws {
                cmd: WsCommand::Commit { step: Some(_), .. },
            }) => (None, Some("--step conflicts with --json")),
            Some(Commands::Worktree {
                cmd: WorktreeCommand::Prune { branches: true, .. },
            }) => (None, Some("--branches conflicts with --json")),
            _ => (None, None),
        };
        if self.json {
            if let Some(message) = conflicts_with_json {
                return Err(clap::Error::raw(
                    ErrorKind::ArgumentConflict,
                    format!("{message}\n"),
                ));
            }
            if !self.explain && !self.command.as_ref().is_some_and(Commands::supports_json) {
                return Err(clap::Error::raw(
                    ErrorKind::ArgumentConflict,
                    "--json is unavailable for this command\n",
                ));
            }
        } else if let Some(message) = requires_json {
            return Err(clap::Error::raw(
                ErrorKind::MissingRequiredArgument,
                format!("{message}\n"),
            ));
        }
        Ok(())
    }

    /// Forward prompt and provider options to a captured step. Work and the
    /// definition remain captured; Work resolves from the declaration or checkout.
    #[doc(hidden)]
    pub fn step_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        for (flag, enabled) in [
            ("--batch", self.batch && !self.interactive),
            ("--interactive", self.interactive),
            ("--clipboard", self.clipboard),
            ("--yolo", self.yolo),
            ("--verbose", self.verbose),
        ] {
            if enabled {
                args.push(flag.to_string());
            }
        }
        for value in &self.docs {
            args.extend(["--docs".to_string(), value.clone()]);
        }
        if let Some(agent) = &self.agent {
            args.extend(["--agent".to_owned(), agent.clone()]);
        }
        args
    }

    pub fn process_options(&self) -> Self {
        Self {
            command: None,
            explain: self.explain,
            json: self.json,
            docs: self.docs.clone(),
            clipboard: self.clipboard,
            agent: self.agent.clone(),
            skill_input: self.skill_input.clone(),
            output_schema: self.output_schema.clone(),
            resolved_invocation: self.resolved_invocation.clone(),
            yolo: self.yolo,
            interactive: self.interactive,
            batch: self.batch,
            verbose: self.verbose,
            machine: self.machine.clone(),
            repository: self.repository.clone(),
            remote_repo: self.remote_repo.clone(),
            wave: self.wave.clone(),
            work: self.work.clone(),
            task: self.task.clone(),
            ws: self.ws.clone(),
            cwd: self.cwd.clone(),
            resume: self.resume.clone(),
            prepared_capture: self.prepared_capture.clone(),
        }
    }

    /// The most specific Work selected for direct execution.
    pub fn work_subject_selector(&self) -> Option<String> {
        self.task
            .as_ref()
            .map(|task| format!("task:{task}"))
            .or_else(|| {
                self.work
                    .as_ref()
                    .filter(|work| self.wave.as_ref() == Some(work))
                    .map(|work| format!("task:{work}"))
            })
            .or_else(|| self.wave.as_ref().map(|wave| format!("wave:{wave}")))
    }
}

#[derive(Args, Debug)]
pub struct StepArgs {
    /// Read the skill and its arguments from a captured invocation
    #[arg(long, value_name = "PATH")]
    pub skill_input: Option<PathBuf>,
    /// Require the final answer to match this JSON schema
    #[arg(long, value_name = "JSON", value_parser = |text: &str| serde_json::from_str::<serde_json::Value>(text))]
    pub output_schema: Option<serde_json::Value>,
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub argv: Vec<String>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    #[command(name = "__step", hide = true)]
    Step(StepArgs),
    /// Create and inspect Work in the repository tree
    #[command(name = "work", alias = "task")]
    Task {
        #[command(subcommand)]
        cmd: TaskCommand,
    },
    /// Start, inspect, pause, or answer Runs
    #[command(args_conflicts_with_subcommands = true)]
    Run(RunArgs),
    /// Provider-authored usage for this scope, a Work, or a Session
    #[command(
        after_help = "TARGET is a Session ID or Work (ID, name, or tracker identifier).\n  lf usage\n  lf usage <WORK> --context\n  lf usage <SESSION_ID>\n\n--json is this Machine's view."
    )]
    Usage(commands::history::UsageArgs),
    /// Save and read memory on Work
    Memory {
        #[command(subcommand)]
        cmd: commands::memory::MemoryCommand,
    },
    /// Direct a Session or the Sessions on selected Work
    ///
    /// The steer is saved; each Session it applies to reads it after its next
    /// tool call, or when it is next woken or prompted. A stopped Session it
    /// names, or a Task's stopped conversation, is started by the Machine
    /// server to read it; with `-b`, a stopped Session reads it in one turn
    /// here, and the reply prints. A Task steer also joins the Task's thread.
    /// `lf session steers SESSION` shows what a Session has read.
    #[command(
        allow_missing_positional = true,
        after_help = "lf steer SESSION 'skip the vendored code'\nlf -b steer SESSION 'what changed?'\nlf steer LOO-12 'keep the public API'\nlf --work parser steer 'prioritize the tokenizer'\nlf --work <repository-id> steer 'hold merges until the release is cut'"
    )]
    Steer {
        /// Session ID or Work selector. Omit it with a scoped `--work`.
        target: Option<String>,
        message: String,
        /// Hold the steer until the reader's current turn ends instead of
        /// handing it over at the next tool call
        #[arg(long)]
        after_turn: bool,
    },
    /// Inspect and continue Sessions
    Session {
        #[command(subcommand)]
        cmd: SessionCommand,
    },
    /// Open a conversation or workspace for selected Work
    Open(commands::open::OpenArgs),
    /// Build and open interactive review pages
    #[command(
        after_help = "Authoring contract (<name>.page.html → <name>.html in .lf/scratch/):

  Source files contain body HTML only (no <html>, <head>, <style>, or <script>).
  Compile with `lf page build <source> [--base <rev>]` and present with
  `lf page show <page>` (opens in Desktop Files or browser; prints URL quietly
  when headless).

Tags and controls:
  <lf-diff path=\"…\" [lines=\"40-68\"]>   Real hunks from Loopflow's diff engine
    <lf-note line=\"52\">…</lf-note>       Toggleable note on a new-side line
    <lf-note old-line=\"48\">…</lf-note>   Toggleable note on a deleted line
  <lf-file path=\"…\" [lines=\"1-40\"] [changes=\"inline\"] [rev=\"base\"]>
                                        Numbered lines as they stand on disk;
                                        changes=\"inline\" marks lines added since
                                        the base and shows deleted ones in place;
                                        rev=\"base\" reads the file as it was at
                                        the base (pair with the current file in
                                        a before-after component)
  <lf-map [group=\"node\"]>
    <lf-node key=\"work\" title=\"Work\" [kicker=\"…\"] [delta=\"…\"] [diff=\"added|changed|removed\"]>…</lf-node>
    <lf-tier label=\"Core\">work</lf-tier>
  </lf-map>                             Connect nodes with <lf-edge from=\"…\" to=\"…\" [diff=\"…\"]/>.
  <section data-panel=\"node:work\">…</section>
                                        Each node needs a panel. The first panel
                                        in each group starts visible.
  <button data-show=\"node:work\">…</button>
                                        Activate one or more space-separated
                                        targets and update the URL hash (for
                                        example, `#view:api&node:work`).
  <lf-component name=\"decision\" id=\"f1\" title=\"…\" recommendation=\"File Task\">
                                         Finding card (Fix here / File Task / Drop)
  <lf-component name=\"before-after\">    Side-by-side <slot name=\"before\"> / <slot name=\"after\">
  <div data-choice=\"id\" data-label=\"…\"><button data-value=\"…\">…</button></div>
                                         Single-select choice queued for ⌘↩
  <div data-multiselect=\"id\" data-label=\"…\"><button data-value=\"…\">…</button></div>
                                         Multi-select choice queued for ⌘↩
  <div data-question=\"q1\" data-label=\"…\"><textarea></textarea></div>
                                         Free-text answer queued for ⌘↩
  `data-label` names the item in the ⌘↩ reply and renders as its heading on a
  bare control; add a direct <p>/<label>/<h3>/<h4>/<legend> child for a fuller
  selectable prompt while keeping `data-label` concise.
  <button data-lf='{\"kind\":\"task.create\",\"title\":\"…\"}'>…</button>
                                         Immediate confirmed Machine Operation (in-place receipt;
                                         partial JSON is expanded and validated at build time)

Use .lf-split with .lf-sticky for a map beside its detail pane, or
.lf-rail-layout for a topic rail beside its discussion pane. For complete
examples, run `lf help orchestration --docs`.

Build checks (fail naming element and line):
  Malformed, duplicate, missing, or unreachable focus bindings; invalid map
  nodes, tiers, or edges, including crossing wires and overcrowded gutters;
  missing repo path in <lf-diff>, <lf-file>, or [data-path]; path/range absent
  from diff; unknown 7-40 hex SHA in <code> (add data-no-check to skip); invalid
  data-lf operation; forbidden <html>, <head>, <style>, or <script> tags.

Writing rules:
  Show real code, diffs, and command output over commentary. Mark proposed work
  apart from existing code. Number questions so short replies like \"2b\" answer
  unambiguously. Omit passing test counts, routine CI status, and filler choices.
  Customize styling with `.lf/theme.css` and components with `.lf/components/<name>/`."
    )]
    Page {
        #[command(subcommand)]
        cmd: PageCommand,
    },
    /// Validate, run, grade, and adopt Loopflow evals and experiments
    Eval {
        #[command(subcommand)]
        cmd: EvalCommand,
    },
    /// Run an inline prompt
    #[command(name = ":")]
    Inline {
        #[arg(trailing_var_arg = true)]
        prompt: Vec<String>,
    },
    /// List, show, customize, or run Flows
    Flow {
        #[command(subcommand)]
        cmd: FlowCommand,
    },
    /// Released Graph spellings. Step 6 removes them.
    #[command(hide = true)]
    Graph {
        #[command(subcommand)]
        cmd: GraphCommand,
    },
    /// List, show, customize, or run Skills
    Skill {
        #[command(subcommand)]
        cmd: SkillCommand,
    },
    /// Select Work and control Loopflow Desktop panes
    #[command(
        after_help = "Targets: root --work sets the base view; -p names a part of it (shell:2, a tile 3 or LOO-519, LOO-519/shell:2); --window picks the window. Each part resolves by full ID, case-insensitive label, 1-based position, then ID suffix. Without them a command acts on the terminal it runs in. Scripts should pass the IDs receipts return; positions are for people.\n\nExit status: 0 success, 1 failure, 2 bad arguments, expression or verb arguments, 3 missing or ambiguous Task, window, pane or tab (nothing changed), 4 Desktop unreachable (not running, not macOS, or not answering its socket), 130 interrupted."
    )]
    Desktop {
        #[command(subcommand)]
        cmd: DesktopCommand,
    },
    /// Plans across Waves: what Desktop shows of each Wave's Project and Tasks
    Plan {
        #[command(subcommand)]
        cmd: PlanCommand,
    },
    /// Commit, sync, and deliver the current checkout
    Ws {
        #[command(subcommand)]
        cmd: WsCommand,
    },
    /// Create, list, locate, and remove local Git worktrees
    #[command(alias = "wt")]
    Worktree {
        #[command(subcommand)]
        cmd: WorktreeCommand,
    },
    /// Serve Desktop and other clients on this host
    Server {
        #[command(subcommand)]
        cmd: ServerCommand,
    },
    /// Keep this build's Task and Wave terminals; started only by the server
    #[command(hide = true)]
    Holder {
        #[command(subcommand)]
        cmd: HolderCommand,
    },
    /// Name, connect, pool and rent Machines
    Machine {
        #[command(subcommand)]
        cmd: MachineCommand,
    },
    /// This repository: its identity and checkout, its tracker, CI and size
    #[command(args_conflicts_with_subcommands = true)]
    Repo {
        #[command(subcommand)]
        cmd: Option<RepoCommand>,
    },
    /// Inspect Skill routing and usage, or read and declare settings
    #[command(args_conflicts_with_subcommands = true)]
    Config {
        #[command(flatten)]
        matrix: commands::config::MatrixOptions,
        #[command(subcommand)]
        cmd: Option<ConfigCommand>,
    },
    /// Manage the installed Loopflow release and exported skills
    #[command(name = "self")]
    Self_ {
        #[command(subcommand)]
        cmd: SelfCommand,
    },
    /// Explain a command, Skill, Flow, or embedded guide
    Help {
        /// Command path, definition name, or guide topic
        path: Vec<String>,
        /// Show the complete public command tree
        #[arg(long)]
        all: bool,
        /// List embedded guides, or read a guide rather than a same-named command
        #[arg(long)]
        docs: bool,
    },
    /// Internal provider turn-boundary hook: context at startup and compaction,
    /// steers at tool and prompt boundaries, Linear fetch at turn end.
    // Running providers retain this older Stop spelling across lf upgrades.
    #[command(name = "__context-block", alias = "__planning-check", hide = true)]
    ContextBlock {
        #[arg(long)]
        delivery: Option<std::path::PathBuf>,
        #[arg(long, value_enum, default_value = "stop")]
        moment: loopflow_execution::context_block::ContextMoment,
        /// The harness whose provider sent the callback, when it is not in
        /// Claude's shape.
        #[arg(long, value_parser = parse_hook_harness)]
        harness: Option<loopflow_harness::HarnessKind>,
    },
    /// External: skill/graph name (when no subcommand matches)
    #[command(external_subcommand)]
    External(Vec<String>),
}

impl Commands {
    /// A global output request must not silently turn into ordinary stdout.
    fn supports_json(&self) -> bool {
        use commands::history::HistoryCommand;

        match self {
            Self::Help { .. }
            | Self::Steer { .. }
            | Self::Open(_)
            | Self::Memory { .. }
            | Self::Usage(_)
            | Self::Plan { .. }
            | Self::Eval {
                cmd:
                    EvalCommand::List { .. }
                    | EvalCommand::Show { .. }
                    | EvalCommand::Validate { .. }
                    | EvalCommand::Run { .. }
                    | EvalCommand::Grade { .. }
                    | EvalCommand::Report { .. }
                    | EvalCommand::Apply { .. },
            }
            | Self::Skill {
                cmd:
                    SkillCommand::List {} | SkillCommand::Show { .. } | SkillCommand::Customize { .. },
            }
            | Self::Flow {
                cmd:
                    FlowCommand::List { .. } | FlowCommand::Show { .. } | FlowCommand::Customize { .. },
            }
            | Self::Graph {
                cmd: GraphCommand::List { .. } | GraphCommand::Show { .. },
            }
            | Self::Server {
                cmd:
                    ServerCommand::Status
                    | ServerCommand::Receipt { .. }
                    | ServerCommand::Diagnostics { .. }
                    | ServerCommand::Describe { .. },
            }
            | Self::Repo {
                cmd: None | Some(RepoCommand::Tracker { .. } | RepoCommand::Ci { .. }),
            }
            | Self::Config {
                cmd:
                    None
                    | Some(
                        ConfigCommand::Catalog { .. }
                        | ConfigCommand::Get { .. }
                        | ConfigCommand::Set { .. }
                        | ConfigCommand::Unset { .. }
                        | ConfigCommand::Explain { .. }
                        | ConfigCommand::User { .. }
                        | ConfigCommand::Repo { .. }
                        | ConfigCommand::Scope(_)
                        | ConfigCommand::Show { .. },
                    ),
                ..
            }
            | Self::Self_ {
                cmd:
                    SelfCommand::Install {
                        cmd: Some(InstallCommand::Preflight { .. }),
                        ..
                    },
            } => true,
            Self::Desktop { cmd } => !matches!(cmd, DesktopCommand::Shell { .. }),
            Self::Session { cmd } => matches!(
                cmd,
                SessionCommand::Resume { .. }
                    | SessionCommand::New { .. }
                    | SessionCommand::Steers { .. }
                    | SessionCommand::ObserveStatus { .. }
                    | SessionCommand::Transcript { .. }
                    | SessionCommand::Show { .. }
                    | SessionCommand::Rename { .. }
                    | SessionCommand::Bind { .. }
                    | SessionCommand::Receive { .. }
                    | SessionCommand::List(_)
                    | SessionCommand::Records(
                        HistoryCommand::Search { .. } | HistoryCommand::Export { .. }
                    )
            ),
            Self::Task { cmd } => matches!(
                cmd,
                TaskCommand::SyncStatus { .. }
                    | TaskCommand::Detail { .. }
                    | TaskCommand::ClosedTasks { .. }
                    | TaskCommand::Show { .. }
                    | TaskCommand::Pane { .. }
                    | TaskCommand::Attend { .. }
                    | TaskCommand::Unattend { .. }
                    | TaskCommand::Checkout { .. }
                    | TaskCommand::Admit { .. }
                    | TaskCommand::Complete { .. }
                    | TaskCommand::Reopen { .. }
                    | TaskCommand::Claim { .. }
                    | TaskCommand::Unassign { .. }
                    | TaskCommand::Location { .. }
                    | TaskCommand::Status { .. }
                    | TaskCommand::Diff { .. }
                    | TaskCommand::Symbols { .. }
                    | TaskCommand::Grep { .. }
                    | TaskCommand::Find { .. }
                    | TaskCommand::Files { .. }
                    | TaskCommand::File { .. }
                    | TaskCommand::Save { .. }
                    | TaskCommand::Abandon { .. }
                    | TaskCommand::Update { .. }
                    | TaskCommand::Link { .. }
                    | TaskCommand::Move { .. }
                    | TaskCommand::Pause { .. }
                    | TaskCommand::Interrupt { .. }
                    | TaskCommand::Wait { .. }
                    | TaskCommand::Auto { .. }
                    | TaskCommand::List(_)
                    | TaskCommand::Create(_)
                    | TaskCommand::Reply(_)
                    | TaskCommand::Run(TaskRunArgs { quote: false, .. })
            ),
            Self::Machine { cmd } => matches!(
                cmd,
                MachineCommand::Logins { .. }
                    | MachineCommand::Doctor { .. }
                    | MachineCommand::Prune { .. }
                    | MachineCommand::Cleanup { .. }
                    | MachineCommand::Self_ { .. }
                    | MachineCommand::Ready { .. }
                    | MachineCommand::State { .. }
                    | MachineCommand::Run { .. }
                    | MachineCommand::Runs { .. }
                    | MachineCommand::Add { .. }
                    | MachineCommand::List { .. }
                    | MachineCommand::Status { .. }
                    | MachineCommand::Pool {
                        cmd: PoolCommand::List { .. }
                    }
                    | MachineCommand::Ondemand {
                        cmd: OndemandCommand::List { .. } | OndemandCommand::Rent { .. }
                    }
            ),
            Self::Ws { cmd } => matches!(
                cmd,
                WsCommand::Commit { .. }
                    | WsCommand::Sync(_)
                    | WsCommand::Publish { .. }
                    | WsCommand::Submit(_)
                    | WsCommand::Land { .. }
            ),
            Self::Worktree { cmd } => matches!(
                cmd,
                WorktreeCommand::Create(_)
                    | WorktreeCommand::Ls { .. }
                    | WorktreeCommand::Prune { .. }
            ),
            _ => false,
        }
    }
}

fn parse_hook_harness(name: &str) -> Result<loopflow_harness::HarnessKind, String> {
    loopflow_harness::HarnessKind::parse(name).ok_or_else(|| format!("unknown harness {name}"))
}

/// One repository’s planning exchange, CI, and checkout.
#[derive(Subcommand, Debug)]
pub enum RepoCommand {
    /// Show the repository's hub, tracker, and pending changes
    #[command(
        after_help = "--requests reads where this Machine's Linear requests went. They are recorded only on a Machine whose ~/.lf/config.yaml sets\n\n  logs:\n    linear_requests: true"
    )]
    Tracker {
        /// Print a JSON line now and each time the status changes, until stdin closes
        #[arg(short = 's', long, conflicts_with = "requests")]
        subscribe: bool,
        /// Show where this Machine's Linear requests went, by hour, command and operation
        #[arg(long)]
        requests: bool,
        /// With --requests, the window: relative (7d, 24h, 30m) or RFC3339 start
        #[arg(long, default_value = "1h", requires = "requests")]
        since: String,
        #[command(flatten)]
        selection: crate::lf::Selection,
    },
    /// Print the selected repository's checkout on this Machine
    Path {
        /// Look up this registered repository ID on the current Machine
        id: Option<loopflow_model::durable::RepositoryId>,
    },
    /// Show how failed CI is detected, repaired, and landed across this Machine
    Ci {
        /// Relative window (7d, 24h, 30m) or RFC3339 start
        #[arg(long, default_value = "7d")]
        since: String,
        /// Scope to one Wave
        #[arg(long)]
        wave: Option<String>,
        /// Scope to one GitHub owner/repo
        #[arg(long)]
        repo: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum DesktopCommand {
    /// Desktop's Task shell viewer: the local server runs the shell wherever the Task runs; does not contact the GUI.
    #[command(hide = true)]
    Shell {
        #[command(flatten)]
        args: ShellArgs,
    },
    /// Show a Work selection; `list` and `show` read what views show without opening Desktop
    #[command(args_conflicts_with_subcommands = true)]
    View {
        /// wave/task/query/kind/state expression; omitted uses the repository default
        expression: Option<String>,
        #[command(subcommand)]
        cmd: Option<DesktopViewCommand>,
    },
    /// Saved Dashboards: their queries, pins, names, slots and tiles, with revision checking
    Dashboard {
        #[command(subcommand)]
        cmd: DashboardCommand,
    },
    /// Select repositories for the Machine-local portfolio
    Portfolio {
        #[command(subcommand)]
        cmd: Option<PortfolioArgs>,
    },
    /// Read a saved Dashboard (its arrangement and slots) as JSON; `lf desktop dashboard slots` replaces the slots
    Layout {
        /// query:ID
        #[arg(value_name = "QUERY")]
        work: String,
    },

    /// List the window's Tasks by position (as ⌘1–9 select them) and each Task's panes
    Ls {
        /// Desktop window: ID, position or ID suffix (default: this terminal's window)
        #[arg(long, value_name = "WINDOW")]
        window: Option<String>,
    },
    /// Read actual windows and panes without launching, focusing, or acquiring clients
    State {},
    /// List the verbs Desktop performs, with their arguments and default keys
    Actions {},
    /// Stream window, pane and destination changes; the first change is every window
    Events {},
    /// Wait for a shell tab's command to finish (exits with its status), else for the pane to appear
    #[command(
        after_help = "Exit status: the command's status when waiting on a shell tab, 1 when --for elapses, otherwise as for lf desktop."
    )]
    Wait {
        /// Longest wait, e.g. 30s, 5m (default: no limit)
        #[arg(long = "for", value_name = "DURATION", value_parser = loopflow_execution::config::parse_duration)]
        timeout: Option<std::time::Duration>,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Go back, as ⌘[ and the crumb chevron do
    Back {
        #[command(flatten)]
        target: DesktopWindowArgs,
    },
    /// Go forward, as ⌘] does
    Forward {
        #[command(flatten)]
        target: DesktopWindowArgs,
    },
    /// Show the window's Nth Working Task, as ⌘N does
    Goto {
        index: u32,
        #[command(flatten)]
        target: DesktopWindowArgs,
    },
    /// Show the next Working Task, as ⌃⇥ does
    Next {
        #[command(flatten)]
        target: DesktopWindowArgs,
    },
    /// Show the previous Working Task, as ⌃⇧⇥ does
    Previous {
        #[command(flatten)]
        target: DesktopWindowArgs,
    },
    /// Show the Working Tasks Dashboard
    WorkingTasks {
        #[command(flatten)]
        target: DesktopWindowArgs,
    },
    /// Enter a member of the shown Dashboard as full Work, as a tile click does
    Enter {
        /// Tile on the shown Dashboard or Wave view, as `-p` names it: position, ID, label or ID suffix
        tile: String,
        #[command(flatten)]
        target: DesktopWindowArgs,
    },
    /// Perform any registry action by name, as `lf desktop actions` lists them
    #[command(
        after_help = "Arguments are KEY=VALUE pairs. `-p` may name a view part \
(`backlog`, `session`, `tiles` on a Wave view), which must accept the action:\n  \
lf desktop do page -p tiles page=2\n  lf desktop do zoom -p backlog on=true"
    )]
    Do {
        /// Action name from `lf desktop actions`
        action: String,
        /// Action arguments as KEY=VALUE
        args: Vec<String>,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Insert literal text at a terminal's cursor (stdin when omitted); never submits
    Send {
        /// Unicode text without control characters (use send-key for Enter/Tab)
        text: Option<String>,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Send one key to a terminal, without following focus
    SendKey {
        #[arg(value_enum)]
        key: commands::desktop::DesktopKey,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Print a terminal's text, without following focus
    Capture {
        #[arg(long, value_enum, default_value = "screen")]
        region: commands::desktop::DesktopTextRegion,
        /// Drop trailing spaces and blank lines
        #[arg(long)]
        trim: bool,
        #[arg(long, default_value_t = 65536)]
        max_bytes: usize,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Add a shell tab at the Task's location and type LINE into it, as if typed; focus stays put
    Run {
        /// One shell line, e.g. 'cargo test -p loopflow'; omitted opens an empty shell
        line: Option<String>,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Zoom a pane, or return it to the layout, without changing selection
    Zoom {
        #[arg(long, conflicts_with = "off", required_unless_present = "off")]
        on: bool,
        #[arg(long)]
        off: bool,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Focus a pane, or the pane in a direction, opening its retained workspace when needed
    Focus {
        #[arg(long, value_enum)]
        direction: Option<commands::desktop::DesktopDirection>,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Hide a pane without closing its Session or process; on a Dashboard, hide a tile from its shared record
    Hide {
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Show a hidden pane without selecting Work or acquiring a client; on a Dashboard, a hidden tile
    Show {
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Close a shell or browser tab, as ⌘W does; a session pane hides
    Close {
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Undo the Task's last close, as ⇧⌘T does
    Reopen {
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Move a pane beside another pane of the same Task; on a Dashboard or Wave view, a tile into another's place
    Move {
        /// Pane to place it beside, or tile whose place it takes, as for -p
        #[arg(long)]
        destination: String,
        /// Split axis for a pane; tiles take the destination's place
        #[arg(long, value_enum)]
        axis: Option<commands::desktop::DesktopSplitAxis>,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Resize the divider between two panes or Dashboard tiles; ratio is the addressed one's share
    Resize {
        /// The other pane or tile, as for -p
        #[arg(long)]
        toward: String,
        #[arg(long)]
        ratio: f64,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Show the Task's Files, optionally presenting a checkout-relative path
    Files {
        #[arg(value_name = "PATH[:LINE[-END]]")]
        path: Option<String>,
        #[arg(long, requires = "path", value_parser = ["read", "diff"])]
        mode: Option<String>,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Show the Task's Graph runs in the browser
    GraphLog {
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Open an http(s) page in a browser tab
    Browse {
        url: String,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Go back in a web page
    PageBack {
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Go forward in a web page
    PageForward {
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Reload a web page, as ⌘R does
    Reload {
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
    /// Show another of the Task's conversations in its session pane
    Switch {
        /// Session ID
        session: String,
        #[command(flatten)]
        target: DesktopTargetArgs,
    },
}

impl DesktopCommand {
    /// Reads of saved intent and Work that need no Desktop and change nothing.
    pub fn is_read(&self) -> bool {
        matches!(
            self,
            Self::View { .. } | Self::Portfolio { cmd: None, .. } | Self::Layout { .. }
        )
    }
}

#[derive(Subcommand, Debug)]
pub enum DesktopViewCommand {
    /// Print the repository's default and saved Dashboard plans as JSON
    #[command(name = "ls", alias = "list")]
    List {
        /// Apply one selection across every portfolio repository
        #[arg(long)]
        all: bool,
        /// Selection to apply with --all; omitted uses each repository's default
        #[arg(long, requires = "all")]
        expression: Option<String>,
        /// Print a JSON line now and each time the plans change, until stdin closes
        #[arg(short = 's', long)]
        subscribe: bool,
        #[command(flatten)]
        selection: crate::lf::Selection,
    },
    /// Print what a view shows as JSON, without opening Desktop or starting a provider
    Show {
        /// wave/task/query/kind/state expression; omitted uses the repository default
        expression: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum DashboardCommand {
    /// Create or edit a Dashboard query with revision checking; prints the Dashboard as JSON
    Query {
        /// Dashboard name or query:ID
        container: String,
        /// Selection expression, as for `lf desktop view`
        expression: String,
        /// Last observed revision; omit only when creating a new Dashboard
        #[arg(long)]
        revision: Option<i64>,
    },
    /// Pin a Dashboard in repository discovery; prints the Dashboard as JSON
    Pin {
        /// Dashboard name or query:ID
        query: String,
        /// The Dashboard's last read revision; a stale one writes nothing
        #[arg(long)]
        revision: i64,
    },
    /// Unpin a Dashboard without changing its membership or arrangement; prints the Dashboard as JSON
    Unpin {
        /// Dashboard name or query:ID
        query: String,
        /// The Dashboard's last read revision; a stale one writes nothing
        #[arg(long)]
        revision: i64,
    },
    /// Rename a Dashboard, or a Task by task:<durable-id>, through its shared owner; prints the owner's record as JSON
    Rename {
        /// query:ID or task:<durable-id>
        target: String,
        /// The new name, written to the shared owner so labels and crumbs follow
        name: String,
        /// The target's last read revision; a stale one writes nothing
        #[arg(long)]
        revision: u64,
    },
    /// Replace a Dashboard's slots from JSON on stdin (null for the default); prints the Dashboard as JSON
    Slots {
        /// Dashboard name or query:ID
        query: String,
        /// The Dashboard's last read revision; a stale one writes nothing
        #[arg(long)]
        revision: i64,
    },
    /// Hide a tile from a saved board's record; prints the record
    Hide {
        /// query:ID/<tile> or working-tasks/<tile>
        tile: String,
    },
    /// Show a hidden tile on a saved board's record; prints the record
    Show {
        /// query:ID/<tile> or working-tasks/<tile>
        tile: String,
    },
    /// Move a tile into another's place on a saved board's record; prints the record
    Move {
        /// query:ID/<tile> or working-tasks/<tile>
        tile: String,
        /// Tile whose place it takes
        #[arg(long)]
        destination: String,
        /// Place the tile before or after the destination in the current order
        #[arg(long, value_enum)]
        side: Option<DropSide>,
    },
    /// Resize the divider between two tiles on a saved Dashboard; ratio is the addressed one's share
    Resize {
        /// query:ID/<tile>
        tile: String,
        /// The other tile
        #[arg(long)]
        toward: String,
        #[arg(long)]
        ratio: f64,
    },
}

// ── Which commands change state ─────────────────────────────────────────────
// Only a command that changes state writes a journal trace. A read (status, list,
// show, diff, file, every `--subscribe` reader) writes none, and it never wakes a
// Work reader or joins a Task's work. Every match below is exhaustive: a new
// command chooses here.

impl Commands {
    /// Whether running this command changes state, and so writes a journal trace.
    pub fn changes_work(&self) -> bool {
        match self {
            Self::Run(_) => unreachable!("Run syntax is resolved by Cli::checked"),
            Self::Step(_) => unreachable!("Graph steps are unpacked before dispatch"),
            Self::Task { cmd } => cmd.changes_work(),
            Self::Usage(_) => false,
            Self::Memory { cmd } => cmd.changes_work(),
            Self::Session { cmd } => cmd.changes_work(),
            Self::Graph { cmd } => cmd.changes_work(),
            Self::Flow { cmd } => matches!(cmd, FlowCommand::Run(_)),
            Self::Skill { cmd } => cmd.changes_work(),
            Self::Desktop { cmd } => cmd.changes_work(),
            Self::Plan { cmd } => cmd.changes_work(),
            Self::Ws { .. } => true,
            Self::Worktree { cmd } => cmd.changes_work(),
            Self::Machine { cmd } => cmd.changes_work(),
            Self::Server { .. } | Self::Holder { .. } | Self::Repo { .. } => false,
            Self::Steer { .. } => true,
            Self::Config { cmd, .. } => cmd.as_ref().is_some_and(ConfigCommand::changes_work),
            Self::Self_ { cmd } => cmd.changes_work(),
            Self::Help { .. } | Self::Page { .. } | Self::Eval { .. } => false,
            Self::Open(_) | Self::Inline { .. } | Self::ContextBlock { .. } | Self::External(_) => {
                true
            }
        }
    }
}

impl TaskCommand {
    pub fn changes_work(&self) -> bool {
        match self {
            Self::SyncStatus { .. }
            | Self::Detail { .. }
            | Self::Pane { .. }
            | Self::List(_)
            | Self::ClosedTasks { .. }
            | Self::Show { .. }
            | Self::Location { .. }
            | Self::Status { .. }
            | Self::Diff { .. }
            | Self::Find { .. }
            | Self::Grep { .. }
            | Self::Symbols { .. }
            | Self::Files { .. }
            | Self::File { .. }
            | Self::Wait { .. }
            | Self::Link {
                cmd: LinkCommand::Ls { .. },
            } => false,
            Self::Checkout { .. }
            | Self::Run(_)
            | Self::Complete { .. }
            | Self::Reopen { .. }
            | Self::Create(_)
            | Self::Claim { .. }
            | Self::Unassign { .. }
            | Self::Save { .. }
            | Self::Abandon { .. }
            | Self::Update { .. }
            | Self::Attend { .. }
            | Self::Unattend { .. }
            | Self::Link {
                cmd: LinkCommand::Add { .. } | LinkCommand::Rm { .. } | LinkCommand::Sync { .. },
            }
            | Self::Move { .. }
            | Self::Auto { .. }
            | Self::Pause { .. }
            | Self::PauseRun { .. }
            | Self::Admit { .. }
            | Self::Reply(_)
            | Self::Interrupt { .. } => true,
        }
    }
}

impl PlanCommand {
    pub fn changes_work(&self) -> bool {
        match self {
            Self::Board { .. } | Self::List { .. } => false,
        }
    }
}

impl SessionCommand {
    pub fn changes_work(&self) -> bool {
        match self {
            Self::ObserveStatus { .. }
            | Self::Show { .. }
            | Self::List { .. }
            | Self::Transcript { .. } => false,
            Self::Records(cmd) => cmd.changes_work(),
            Self::Steers { .. } => false,
            Self::Bind { dry_run, .. } => !dry_run,
            Self::Resume { .. }
            | Self::New { .. }
            | Self::Rename { .. }
            | Self::Send { .. }
            | Self::Receive { .. } => true,
        }
    }
}

impl GraphCommand {
    pub fn changes_work(&self) -> bool {
        match self {
            // Customizing copies a definition into the repository's files,
            // as an editor would; `lf` admits no Process for it.
            Self::List { .. } | Self::Show { .. } => false,
            Self::Run | Self::Continue { .. } | Self::External(_) => true,
        }
    }
}

impl SkillCommand {
    pub fn changes_work(&self) -> bool {
        match self {
            Self::List {} | Self::Show { .. } | Self::Customize { .. } => false,
            Self::Run(_) => true,
        }
    }
}

impl DesktopCommand {
    pub fn changes_work(&self) -> bool {
        match self {
            Self::Shell { .. } => true,
            Self::View { .. }
            | Self::Ls { .. }
            | Self::State { .. }
            | Self::Actions { .. }
            | Self::Events { .. }
            | Self::Wait { .. }
            | Self::Capture { .. }
            // Navigation, panes and Dashboard arrangement are not Work; their
            // saves still persist, without a Process.
            | Self::Layout { .. }
            | Self::Back { .. }
            | Self::Forward { .. }
            | Self::Goto { .. }
            | Self::Next { .. }
            | Self::Previous { .. }
            | Self::WorkingTasks { .. }
            | Self::Enter { .. }
            | Self::Zoom { .. }
            | Self::Focus { .. }
            | Self::Hide { .. }
            | Self::Show { .. }
            | Self::Move { .. }
            | Self::Resize { .. }
            | Self::Files { .. }
            | Self::GraphLog { .. }
            | Self::Browse { .. }
            | Self::PageBack { .. }
            | Self::PageForward { .. }
            | Self::Reload { .. }
            | Self::Switch { .. } => false,
            // Renaming a Task changes Work; renaming a Dashboard is arrangement.
            Self::Dashboard {
                cmd: DashboardCommand::Rename { target, .. },
            } => target.starts_with("task:"),
            Self::Dashboard { .. } => false,
            Self::Portfolio { cmd, .. } => cmd.is_some(),
            // Input reaches a Session or shell, closing ends one, and an
            // action named at runtime may do either.
            Self::Do { .. }
            | Self::Send { .. }
            | Self::SendKey { .. }
            | Self::Run { .. }
            | Self::Close { .. }
            | Self::Reopen { .. } => true,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum HolderCommand {
    /// Hold PTYs and their agents until the last one ends.
    Run,
}

#[derive(Debug, Subcommand)]
pub enum PageCommand {
    /// Compile a body-only page fragment in .lf/scratch/ into a self-contained page
    Build {
        /// Path to the `.page.html` fragment to compile
        source: PathBuf,
        /// Override the diff base revision (default: Task diff base or repository default branch)
        #[arg(long, value_name = "REV")]
        base: Option<String>,
    },
    /// Show a compiled review page in Desktop Files or the browser, or print its loopback URL
    Show {
        /// Path to the compiled HTML page
        page: PathBuf,
        /// Where to open the page (default: automatic based on caller host)
        #[arg(long, value_enum, default_value_t = PageHost::Auto)]
        host: PageHost,
        /// Print the loopback URL without opening a browser or Desktop
        #[arg(long)]
        print: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PageHost {
    Auto,
    Desktop,
    Browser,
}

#[derive(Debug, Subcommand)]
pub enum EvalCommand {
    /// List evals and experiments in this repository (zero LLM spend)
    #[command(name = "ls", alias = "list")]
    List {},
    /// Inspect one eval or experiment by name or path (zero LLM spend)
    Show {
        /// Eval ID, experiment name, or YAML path
        target: String,
    },
    /// Verify holdout probes fail at base_commit and pass at reference_commit (zero LLM spend)
    Validate {
        /// Eval IDs, experiment names, or paths (default: all evals in .lf/evals/)
        targets: Vec<String>,
    },
    /// Run an eval, set of evals, or named experiment in isolated sandboxes
    Run {
        /// Experiment name, eval ID(s), "all", or path(s)
        #[arg(required = true)]
        targets: Vec<String>,
        /// Compare <REF>'s .lf/ config against your current working tree's .lf/ config
        #[arg(long, value_name = "REF")]
        vs: Option<String>,
        /// Run this graph (overrides repo default graph)
        #[arg(long, value_name = "NAME", conflicts_with = "skill")]
        graph: Option<String>,
        /// Run this single skill directly instead of a graph
        #[arg(long, value_name = "NAME", conflicts_with = "graph")]
        skill: Option<String>,
        /// Filter to specific config names (experiments only)
        #[arg(long, num_args = 1..)]
        configs: Vec<String>,
        /// Override replicate count (default: 1 for evals, experiment setting for experiments)
        #[arg(long)]
        replicates: Option<usize>,
        /// Maximum parallel sandboxes
        #[arg(long, default_value_t = 3)]
        workers: usize,
        /// Override output directory (default: $LF_HOME/eval-runs/<repo>/<run-id>)
        #[arg(long, value_name = "PATH")]
        out: Option<PathBuf>,
        /// Skip blinded Judge Skill grading after running replicates
        #[arg(long)]
        no_grade: bool,
        /// Override the agent used for Judge Skill grading
        #[arg(long, value_name = "AGENT")]
        judge_agent: Option<String>,
    },
    /// Re-run holdout probes and diff metrics on an existing run (default: latest)
    Reprobe {
        /// Run ID or directory path (default: latest run for this repo)
        run: Option<String>,
        /// Filter to specific eval IDs
        #[arg(long, num_args = 1..)]
        evals: Vec<String>,
        /// Maximum parallel workers
        #[arg(long, default_value_t = 1)]
        workers: usize,
    },
    /// Run blinded Judge Skills on an existing run and write scorecard.json (default: latest)
    Grade {
        /// Run ID or directory path (default: latest run for this repo)
        run: Option<String>,
        /// Maximum parallel judge workers
        #[arg(long, default_value_t = 3)]
        workers: usize,
        /// Override the agent used for Judge Skill grading
        #[arg(long, value_name = "AGENT")]
        judge_agent: Option<String>,
    },
    /// Show the Markdown (or --json) scorecard for a run (default: latest)
    Report {
        /// Run ID or directory path (default: latest run for this repo)
        run: Option<String>,
    },
    /// Install the winning candidate config from a run into the repo (default: latest)
    Apply {
        /// Run ID or directory path (default: latest run for this repo)
        run: Option<String>,
        /// Commit the installed config changes
        #[arg(long)]
        commit: bool,
        /// Commit and publish a PR via `lf publish`
        #[arg(long)]
        publish: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ServerCommand {
    /// Look up a submitted creation without retrying it
    #[command(hide = true)]
    Receipt {
        request_id: String,
        /// The Task the creation was for, when its origin is unknown
        #[arg(long)]
        task: Option<String>,
        /// Read only this Machine's receipt, without following Work moves
        #[arg(long)]
        origin_machine: Option<loopflow_model::durable::MachineId>,
    },
    /// Serve the private socket in the foreground (for the OS supervisor).
    #[command(hide = true)]
    Run,
    /// Pipe stdin and stdout to this Machine's server, starting it first if
    /// needed; another Machine runs it over SSH to reach the server.
    #[command(hide = true)]
    Connect,
    /// Report local readiness without registering or starting anything.
    Status,
    /// Live runtime counters from the local server (threads, SQLite opens, spawns, held facts).
    Diagnostics {},
    /// Configure private mobile access using this host's signed-in Tailscale installation.
    Mobile {
        /// Stop remote access without stopping local Sessions.
        #[arg(long, conflicts_with = "status")]
        off: bool,
        /// Report saved approval and live mobile readiness without enabling access.
        #[arg(long)]
        status: bool,
    },
    /// Summarize the protocol this build speaks; needs no server.
    #[command(hide = true)]
    Describe {},
}

impl MachineCommand {
    pub fn changes_work(&self) -> bool {
        match self {
            Self::Self_ { .. }
            | Self::Ready { .. }
            | Self::Run { .. }
            | Self::Runs { .. }
            | Self::State { .. }
            | Self::Doctor { .. }
            | Self::List { .. }
            | Self::Status { .. }
            | Self::Logins { .. } => false,
            Self::Credentials { .. } => true,
            Self::Pool { cmd } => match cmd {
                PoolCommand::List { .. } => false,
                PoolCommand::Add { .. }
                | PoolCommand::Slots { .. }
                | PoolCommand::Off { .. }
                | PoolCommand::On { .. }
                | PoolCommand::Remove { .. } => true,
            },
            Self::Ondemand { cmd } => match cmd {
                OndemandCommand::List { .. } => false,
                OndemandCommand::Add { .. }
                | OndemandCommand::Max { .. }
                | OndemandCommand::Rent { .. }
                | OndemandCommand::Remove { .. } => true,
            },
            Self::Hub {
                machine,
                clear,
                cmd,
            } => machine.is_some() || *clear || cmd.is_some(),
            Self::Prune { .. }
            | Self::Cleanup { .. }
            | Self::Forward { .. }
            | Self::Login { .. }
            | Self::Logout { .. }
            | Self::Public { .. }
            | Self::Add { .. }
            | Self::Rename { .. }
            | Self::Remove { .. }
            | Self::End { .. } => true,
        }
    }
}

impl ConfigCommand {
    pub fn is_declaration(&self) -> bool {
        matches!(
            self,
            Self::Get { .. } | Self::Set { .. } | Self::Unset { .. } | Self::Explain { .. }
        )
    }

    pub fn changes_work(&self) -> bool {
        match self {
            Self::User { .. }
            | Self::Show { .. }
            | Self::Catalog { .. }
            | Self::Scope { .. }
            | Self::Get { .. }
            | Self::Explain { .. } => false,
            Self::Set { .. } | Self::Unset { .. } => true,
            Self::Import { .. } => true,
            Self::Migrate { accept } => *accept,
            Self::Retained { replace, keep } => *replace || *keep,
            Self::Repo { bind, relocate, .. } => bind.is_some() || relocate.is_some(),
        }
    }
}

impl SelfCommand {
    pub fn changes_work(&self) -> bool {
        match self {
            Self::Install { cmd, .. } => match cmd {
                Some(InstallCommand::Server { profile_stdin }) => *profile_stdin,
                Some(InstallCommand::Preflight { .. }) => false,
                None
                | Some(
                    InstallCommand::Schedule { .. }
                    | InstallCommand::Adopt
                    | InstallCommand::RecoverSwitch { .. }
                    | InstallCommand::AdvanceSwitch { .. }
                    | InstallCommand::Promote { .. },
                ) => true,
            },
            Self::SyncSkills { .. } => true,
        }
    }
}

/// Which part of the view on screen a command acts on. `-p` is a path: a view part
/// (`backlog`, `session`, `tiles` on a Wave view), a pane (`session`, `shell`,
/// `browser`, `shell:2`), a Dashboard or Wave view tile (`3`, `LOO-519`), or `TILE/PANE`. `query:ID/TILE` and `working-tasks/TILE` name a
/// saved record's tile by Work key without Desktop. Root `--task`/`--wave` set the
/// base view; without either, a command acts on the terminal it runs in (`LF_TERMINAL_ID`).
#[derive(Args, Debug, Clone, Default)]
pub struct DesktopTargetArgs {
    /// Pane path: a view part (backlog), session, shell:2, a tile (3, LOO-519) or TILE/PANE; each part resolves by ID, label, position, ID suffix
    #[arg(short = 'p', long = "pane", value_name = "PATH")]
    pub pane: Option<String>,
    /// Desktop window: ID, position or ID suffix
    #[arg(long, value_name = "WINDOW")]
    pub window: Option<String>,
}

/// Window-level verbs name no pane.
#[derive(Args, Debug, Clone, Default)]
pub struct DesktopWindowArgs {
    /// Desktop window: ID, position or ID suffix
    #[arg(long, value_name = "WINDOW")]
    pub window: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum SkillCommand {
    /// List repository, personal, and builtin Skills
    #[command(name = "ls", alias = "list")]
    List {},
    /// Read a Skill's resolved instructions and source
    Show { name: String },
    /// Print the repository file that defines a skill. When the repository
    /// has none, write one that extends the builtin with its own section
    Customize {
        name: String,
        /// Write the builtin's whole text instead, replacing it here
        #[arg(long)]
        full: bool,
    },
    /// Run a named Skill
    Run(DefinitionRunArgs),
}

const SETTING_KEYS: &str = "`lf config catalog` lists every preference and where it applies.
Values use YAML; false disables and [] clears an additive list.
In a repository, settings sync across your Machines. Use --work <name> to select an area.
--local edits .lf/config.local.yaml, --global edits ~/.lf/config.yaml, and --shared edits .lf/config.yaml.
`lf config show --skill <name> --json` explains effective values and sources.";

#[derive(Subcommand, Debug)]
pub enum FlowCommand {
    /// List repository and builtin Flows
    #[command(name = "ls", alias = "list")]
    List {},
    /// Inspect a Flow definition without running it
    Show { name: String },
    /// Copy a builtin Flow to .lf/flows/ for editing, or print the existing file
    Customize { name: String },
    /// Run a named Flow
    Run(DefinitionRunArgs),
}

#[derive(Args, Debug)]
pub struct DefinitionRunArgs {
    pub name: String,
    /// Direction for this invocation
    pub message: Vec<String>,
}

#[derive(Subcommand, Debug)]
pub enum GraphCommand {
    /// List authored graphs, or Graphs that ran
    #[command(name = "ls", alias = "list")]
    List {
        #[command(flatten)]
        inventory: commands::graph_inventory::GraphProcessInventoryArgs,
    },
    /// Inspect an authored graph, or a Graph run by its id
    Show { name: String },
    /// Start a fresh Graph run past a standalone run's breakpoint
    Continue {
        run: loopflow_model::id::LfProcessId,
        /// Choose the loop's next move at this checkpoint
        #[arg(long, value_enum)]
        decision: Option<loopflow_execution::graph::transitions::GraphDecision>,
        /// Pass direction to the next step or loop pass
        #[arg(long)]
        reason: Option<String>,
    },
    /// Carry a Task's Graph from where its `lf task run` set out; that run starts it
    #[command(hide = true)]
    Run,
    #[command(external_subcommand)]
    External(Vec<String>),
}

/// Shared selection and preparation options for `resume` and `session restart`.
#[derive(Args, Debug)]
pub struct SessionConnectionArgs {
    /// Open the repository's own Session even in a Work checkout
    #[arg(long, conflicts_with = "work")]
    pub repository: bool,
    /// Attach without taking the terminal size until focus or input
    #[arg(long)]
    pub unfocused: bool,
    /// Select the Work whose primary Session to open
    #[arg(long, aliases = ["task", "wave"])]
    pub work: Option<String>,
    /// Return connection data without starting the provider
    #[arg(long)]
    pub prepare: bool,
}

impl SessionConnectionArgs {
    pub fn target<'a>(
        &'a self,
        cli: &'a Cli,
        id: Option<&'a str>,
    ) -> anyhow::Result<loopflow_execution::ops::session::SessionTarget<'a>> {
        use loopflow_execution::ops::session::SessionTarget;
        let target = SessionTarget::from_selectors(id, cli.task.as_deref(), cli.wave.as_deref())?;
        Ok(
            if matches!(target, SessionTarget::Context)
                && (self.repository || cli.selects_repository())
            {
                SessionTarget::Repository
            } else {
                target
            },
        )
    }
}

/// Which unfinished Sessions `lf session list` reads.
#[derive(Args, Debug, Clone)]
pub struct SessionListArgs {
    #[command(flatten)]
    pub selector: SessionSelectorArgs,
    /// Include Sessions from every repository on this machine
    #[arg(long)]
    pub all: bool,
    /// List what finished instead, newest first, tagged with its Work
    #[arg(long, conflicts_with_all = ["headless", "available", "no_raw", "page", "primary", "orphan", "search", "on"])]
    pub finished: bool,
    /// With --finished: relative window (7d, 24h, 30m) or RFC3339 start
    #[arg(long, default_value = "7d", requires = "finished")]
    pub since: String,
    /// With --finished: scope to a linked Project by slug
    #[arg(long, hide = true, requires = "finished", conflicts_with = "work")]
    pub project: Option<String>,
    /// Include headless Sessions alongside interactive conversations
    #[arg(long)]
    pub headless: bool,
    /// Only conversations available for your input
    #[arg(long)]
    pub available: bool,
    /// Leave out raw conversations: a plain `claude` or `codex` lf never launched
    #[arg(long)]
    pub no_raw: bool,
    /// Maximum conversations; 0 reads the complete matching inventory
    #[arg(long, default_value_t = 100)]
    pub limit: usize,
    /// Return a bounded stable-ID page with a continuation cursor
    #[arg(long)]
    pub page: bool,
    /// Previous page's next identity; keep the same filters
    #[arg(long, requires = "page")]
    pub after: Option<String>,
    /// Conversations on this Work and its descendants
    #[arg(long, aliases = ["task", "wave"], value_name = "SELECTOR")]
    pub work: Option<String>,
    /// Current primary conversations; omit the value to include all three scopes
    #[arg(long, value_enum, num_args = 0..=1, default_missing_value = "all", value_name = "task|wave|repository")]
    pub primary: Option<loopflow_execution::session::SessionPrimary>,
    /// Outside the work model: no Task association and no Wave
    #[arg(long, conflicts_with = "work")]
    pub orphan: bool,
    #[arg(long)]
    pub search: Option<String>,
    /// Print a JSON line now and each time the list changes, until stdin closes
    #[arg(short = 's', long)]
    pub subscribe: bool,
    #[command(flatten)]
    pub selection: crate::lf::Selection,
}

/// Which Sessions a list shows or an action moves; `lf session list` with the
/// same flags is the preview.
#[derive(Args, Debug, Clone, Default)]
pub struct SessionSelectorArgs {
    /// Sessions on this harness, optionally narrowed to a model
    #[arg(long, value_name = "AGENT")]
    pub on: Option<String>,
}

#[derive(Subcommand, Debug)]
// Clap owns the layout of the flattened history commands.
#[allow(clippy::large_enum_variant)]
pub enum SessionCommand {
    /// See which steers a Session has read and which wait
    Steers {
        id: String,
        #[arg(long, default_value_t = 0)]
        after: i64,
        #[arg(long, default_value_t = 32)]
        limit: usize,
        /// Read the complete steer
        #[arg(long)]
        source: Option<String>,
    },
    /// Record one validated Program Status snapshot, read from stdin, from an active local terminal
    #[command(hide = true)]
    ObserveStatus {
        id: String,
        /// The terminal marker in the current provider client receipt
        #[arg(long)]
        terminal: String,
        /// AgentProcess from the Session reading; omit when it reported none
        #[arg(long)]
        agent_process: Option<String>,
        /// The observer this snapshot belongs to; a new one replaces the last
        #[arg(long)]
        stream: String,
        /// Position in the stream, from 1; an older snapshot never replaces a newer one
        #[arg(long)]
        sequence: i64,
    },
    /// Search, replay and export recorded Session history
    #[command(flatten)]
    Records(commands::history::HistoryCommand),
    /// Read a tracked Session's recent conversation without attaching
    Transcript {
        /// Loopflow Session ID, read on the Task's Machine when --work is given
        id: String,
        /// Read the preceding page using its older token
        #[arg(long, conflicts_with = "more")]
        before: Option<String>,
        /// Continue a cut text field using its more token
        #[arg(long)]
        more: Option<String>,
        /// Stream JSON frames as the live tail changes, until stdin closes
        #[arg(short = 's', long, conflicts_with_all = ["before", "more"])]
        subscribe: bool,
    },
    /// Show a recorded Session without attaching or taking input control
    Show {
        /// Session ID or provider conversation ID
        id: String,
        #[command(flatten)]
        views: commands::history::ShowViews,
        #[command(flatten)]
        selection: crate::lf::Selection,
    },
    /// List unfinished Sessions; `--finished` lists what ended, newest first
    #[command(name = "ls", alias = "list")]
    List(SessionListArgs),
    /// Get back to a conversation: this scope's, a Task's, or an exact one
    #[command(
        name = "resume",
        after_help = "Opens the conversation in this terminal. With none for this scope, it starts one and says so. A conversation running in an lf terminal gains one more view here, and every view types. An ended or crashed one continues its provider thread from history. One running in a client lf can't share is taken over: that client ends, unsent text there is lost, and resume says so. If attachment fails, resume reports the failure, leaves that work intact and resends no input.\n\nOther harness:\n  lf resume -a codex                       continue on Codex, seeded with what the last thread knew\nMoves:\n  lf session restart --on claude -a codex     continue Claude Sessions on Codex\n  lf --machine <machine> session resume <session>  attach where this conversation lives\n  lf work move <work> --to <machine>  move Work with its Workflow and Session"
    )]
    Resume {
        /// Session ID, Task identifier, or provider conversation ID; beside
        /// `--work` the Session ID takes precedence
        #[arg(value_name = "TARGET")]
        id: Option<String>,
        #[command(flatten)]
        connection: SessionConnectionArgs,
        /// Leave the other client running; continue in a new conversation forked from it
        #[arg(long)]
        fork: bool,
        /// The request this start answers: a new Task's setup steps are timed
        /// under it, and the server's recovery pass names its own starts
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Restart this scope's conversation on a fresh provider thread, seeded with
    /// what the last thread knew; `-a` switches harness
    #[command(
        name = "restart",
        after_help = "The conversation keeps its name, Work and history; the old thread stays in `lf session ls --finished`. A busy Session switches after its turn.\n  lf session restart -a claude      continue this scope's conversation on Claude\n  lf session ls --on claude         preview a bulk switch\n  lf session restart --on claude -a codex   continue every Claude Session on Codex"
    )]
    New {
        /// Retry a submitted new thread with the same identity and content
        #[arg(long)]
        request_id: Option<String>,
        /// Session ID, Task identifier, or provider conversation ID
        #[arg(value_name = "TARGET", conflicts_with_all = ["work", "on", "all"])]
        id: Option<String>,
        #[command(flatten)]
        selector: SessionSelectorArgs,
        /// Sessions from every repository on this machine
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        connection: SessionConnectionArgs,
    },
    /// Rename a Session; a human name is never replaced by a suggestion
    Rename {
        /// Session ID or provider conversation ID
        id: String,
        #[arg(value_name = "NAME", required = true, num_args = 1..)]
        name: Vec<String>,
        /// Propose an agent-generated name; keeps a human-assigned name
        #[arg(long)]
        suggest: bool,
    },
    /// Bind a Session as the Task's primary conversation without starting work
    #[command(
        after_help = "Select an unfinished interactive Session by its Loopflow ID or recorded provider ID. Binding is permanent; repeating it selects the same conversation again. The conversation and its files stay in their current directory. If the Task owns a different checkout, binding reports both paths. An open Task without a worktree adopts the Session's unowned linked checkout; main and Wave checkouts stay shared. Done Tasks remain done without adopting a checkout. Closed Sessions and headless Sessions cannot become primary. Remote calls use the target Machine's Sessions and paths."
    )]
    Bind {
        /// Session ID or provider conversation ID
        id: String,
        /// Work by ID, name, path, or tracker identifier
        #[arg(long = "work", alias = "task")]
        task: String,
        /// Resolve the exact target without assigning the Session
        #[arg(long)]
        dry_run: bool,
    },
    /// Hand a Session to another Machine: commit and push its branch, stop it
    /// here and print the move for `lf session receive` there
    #[command(
        after_help = "`lf work move <task> --to <machine>` moves a Task with its Session; run it again to deliver a Task that was sent but did not arrive. Run send and receive by hand to retry a Session whose receive failed:\n  lf session send <session> --to <machine> | lf --machine <machine> session receive"
    )]
    #[command(hide = true)]
    Send {
        /// Session ID or provider conversation ID; with --task, the Task's
        /// conversation to carry
        #[arg(required_unless_present = "task")]
        id: Option<String>,
        /// Send this Work with its Session, as `lf work move --machine` does
        #[arg(long = "work", alias = "task")]
        task: Option<String>,
        /// The Machine it moves to, by label or id
        #[arg(long)]
        to: String,
        /// Send nothing: record the arrival receipt read from stdin, which
        /// settles the move of the Task this Machine sent that it names
        #[arg(long, hide = true, requires = "task")]
        arrived: bool,
    },
    /// Admit a Session `lf session send` printed, read from stdin: check out its
    /// branch and place its conversation so it resumes here
    #[command(hide = true)]
    Receive {
        /// Read no move; exit non-zero unless this Machine can receive one
        #[arg(long)]
        check: bool,
        /// With --check, also take in this Task from planning when this
        /// Machine has not saved it yet
        #[arg(long, requires_all = ["check", "issue", "repository"])]
        task: Option<String>,
        /// The Task's identifier in planning, such as LOO-12
        #[arg(long, requires = "task")]
        issue: Option<String>,
        /// The Task's repository
        #[arg(long, requires = "task")]
        repository: Option<loopflow_model::durable::RepositoryId>,
        /// Where a Machine without the repository clones it from
        #[arg(long, requires = "task")]
        origin: Option<String>,
        /// The Machine the Task moves from, which a retry here asks for it
        #[arg(long, requires = "task")]
        from: Option<loopflow_model::durable::MachineId>,
        /// Read no move; print the receipt of this Task's last move if it
        /// arrived here, else exit non-zero. A Machine that sent it asks
        /// before taking it back.
        #[arg(long, hide = true, value_name = "TASK", conflicts_with = "check")]
        arrived: Option<loopflow_model::durable::TaskId>,
        /// Print only the arrival receipt of a moved Task, for the Machine
        /// relaying the move to settle it where it was sent from
        #[arg(long, hide = true)]
        receipt: bool,
    },
}

#[derive(Args, Debug)]
pub struct DeliveryArgs {
    /// Refuse uncommitted changes
    #[arg(long)]
    pub strict: bool,
    /// Deliver from a worktree name or path
    #[arg(short = 'w', long)]
    pub worktree: Option<String>,
    /// Commit message for uncommitted changes
    #[arg(short = 'm', long)]
    pub message: Option<String>,
    /// Pull request title
    #[arg(long)]
    pub title: Option<String>,
    /// Pull request body
    #[arg(long)]
    pub body: Option<String>,
}

#[derive(Args, Debug)]
pub struct SyncArgs {
    /// Print the planned sync strategy without mutating git
    #[arg(long, conflicts_with_all = ["manual", "continue_sync", "abort"])]
    pub plan: bool,
    /// Keep the sync and uncommitted edits local; leave conflicts for this process to resolve
    #[arg(long, conflicts_with_all = ["plan", "continue_sync", "abort"])]
    pub manual: bool,
    /// Stage resolved conflict paths and continue the local sync
    #[arg(long = "continue", conflicts_with_all = ["plan", "manual", "abort"])]
    pub continue_sync: bool,
    /// Abort the local sync in progress
    #[arg(long, conflicts_with_all = ["plan", "manual", "continue_sync"])]
    pub abort: bool,
    /// Explicitly claim a raw sync that has no Loopflow owner
    #[arg(long, conflicts_with_all = ["plan", "manual"])]
    pub adopt: bool,
    /// Branch or Task to sync onto; another open Task stacks this one on it, the default branch detaches
    pub onto: Option<String>,
}

/// `lf task auto on|off`.
#[derive(Subcommand, Debug)]
pub enum AutoCommand {
    /// Run the Task with nobody waited for: continue through breakpoints, and merge
    #[command(
        after_help = "Prints what `lf run` prints and returns once the run registers (`-b` \
waits for it). A Task parked at a breakpoint continues on its worker's proposed path; a Task already \
running carries on through its next breakpoints. With no ISSUE, the checkout's Task, or a new one \
for its branch."
    )]
    On {
        issue: Option<String>,
        /// Take up this graph in place of the Task's remaining steps
        #[arg(long)]
        graph: Option<String>,
        /// Direction for the run, published to the Task
        #[arg(long)]
        reason: Option<String>,
    },
    /// Take the breakpoints and the merge back: the run waits at its next one
    #[command(
        after_help = "Nothing is killed: the run waits at its next breakpoint, or before a \
step that merges, and auto-merge Loopflow armed is disarmed. With no ISSUE, the checkout's Task."
    )]
    Off {
        issue: Option<String>,
        /// Why, saved as a Task comment
        #[arg(long)]
        reason: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum HubCommand {
    /// Exchange the repository plan with the hub
    Sync,
}

#[derive(Subcommand, Debug)]
pub enum LinkCommand {
    /// Show tracker links on Work and its ancestors
    Ls {
        #[arg(value_name = "WORK")]
        issue: String,
    },
    /// Link a tracker Project. Omit the Project to create one.
    Add {
        #[arg(value_name = "WORK")]
        issue: String,
        #[arg(value_parser = ["linear:project", "asana:project"])]
        target: String,
        project: Option<String>,
    },
    /// Remove the Project link directly on this Work
    Rm {
        #[arg(value_name = "WORK")]
        issue: String,
        #[arg(value_parser = ["linear:project", "asana:project"])]
        target: String,
    },
    /// Sync a selected Work with its tracker
    Sync {
        #[arg(value_name = "WORK")]
        issue: String,
    },
}

impl LinkCommand {
    fn issue(&self) -> &String {
        match self {
            Self::Ls { issue }
            | Self::Add { issue, .. }
            | Self::Rm { issue, .. }
            | Self::Sync { issue } => issue,
        }
    }

    fn issue_mut(&mut self) -> &mut String {
        match self {
            Self::Ls { issue }
            | Self::Add { issue, .. }
            | Self::Rm { issue, .. }
            | Self::Sync { issue } => issue,
        }
    }
}

impl AutoCommand {
    fn issue(&self) -> &Option<String> {
        match self {
            Self::On { issue, .. } | Self::Off { issue, .. } => issue,
        }
    }

    fn issue_mut(&mut self) -> &mut Option<String> {
        match self {
            Self::On { issue, .. } | Self::Off { issue, .. } => issue,
        }
    }
}

#[derive(Args, Debug)]
pub struct RunArgs {
    #[command(flatten)]
    start: TaskRunArgs,
    #[command(subcommand)]
    command: Option<RunCommand>,
}

#[derive(Subcommand, Debug)]
enum RunCommand {
    /// List recent Runs, newest first
    Ls {
        #[arg(long, value_name = "WORK")]
        work: Option<String>,
        /// Only Runs that are running or waiting
        #[arg(long)]
        current: bool,
        /// Most Runs to list
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=500))]
        limit: u32,
        /// Previous page's next identity
        #[arg(long)]
        after: Option<String>,
    },
    /// Start or continue a Work's Run, optionally on a named Flow
    Start(Box<TaskRunArgs>),
    /// Show one Run and every step it took or stopped at
    Show { run_id: String },
    /// Hold the Run's Work and keep its conversation open
    Pause {
        run_id: String,
        /// Stop the Run so another can start
        #[arg(long)]
        stop: bool,
    },
    /// Answer a Run's checkpoint, or continue a parked standalone Run
    Answer(CheckpointAnswerArgs),
}

impl RunArgs {
    fn into_command(self, root_work: Option<&str>) -> Result<Commands, clap::Error> {
        let cmd = match self.command {
            None => TaskCommand::Run(self.start),
            Some(RunCommand::Start(args)) => TaskCommand::Run(*args),
            Some(RunCommand::Answer(args)) => TaskCommand::Reply(args),
            Some(RunCommand::Pause { run_id, stop }) => TaskCommand::PauseRun { run_id, stop },
            Some(RunCommand::Ls {
                work,
                current,
                limit,
                after,
            }) => {
                return Ok(Commands::Machine {
                    cmd: MachineCommand::Runs {
                        issue: work.or_else(|| root_work.map(str::to_owned)),
                        current,
                        limit,
                        after,
                    },
                })
            }
            Some(RunCommand::Show { run_id }) => {
                return Ok(Commands::Machine {
                    cmd: MachineCommand::Run { run_id },
                })
            }
        };
        Ok(Commands::Task { cmd })
    }
}

#[derive(Args, Debug)]
pub struct CheckpointAnswerArgs {
    /// A Run (`RUN_ID`, or `RUN_ID@N` to fence one checkpoint), or a Work
    /// whose waiting checkpoint to answer on a terminal
    #[arg(value_name = "TARGET")]
    pub target: String,
    /// `continue`, or a loop decision: advance, iterate, blocked
    pub value: Option<String>,
    /// The checkpoint's generation, as `lf ready` prints it
    #[arg(long, value_name = "N")]
    pub generation: Option<u64>,
    /// Route the reply to the Machine running this Work
    #[arg(long, value_name = "WORK")]
    pub work: Option<String>,
    /// The Session answering; a person answers without one
    #[arg(long)]
    pub session: Option<loopflow_model::id::LfSessionId>,
    /// Steer a parked standalone Run's next pass
    #[arg(long)]
    pub reason: Option<String>,
}

// Derive each large argument group separately so Clap does not build all
// of their arguments in the same debug stack frame.
#[derive(Args, Debug)]
pub struct TaskRunArgs {
    #[arg(value_name = "WORK")]
    pub issue: Option<String>,
    /// A named Flow to take up in place of the Work's own
    #[arg(value_name = "FLOW")]
    pub graph: Option<String>,
    /// Admit an ephemeral Flow from a YAML file or inline YAML
    #[arg(long, value_name = "YAML_OR_FILE", allow_hyphen_values = true, conflicts_with_all = ["graph", "at_arrival", "decision", "name", "stack_on", "directive", "reason", "pool", "rent", "quote", "open"])]
    pub flow: Option<String>,
    /// Admit a new Run, or recover one by retrying the same request
    #[arg(long, conflicts_with_all = ["at_arrival", "decision", "name", "stack_on", "directive", "reason", "pool", "rent", "quote", "open"])]
    pub request_id: Option<String>,
    /// Start at this step instead: to go back, skip ahead, or stop at a named checkpoint
    #[arg(long, value_name = "STEP")]
    pub from: Option<String>,
    /// Continue only the checkpoint visit this conversation reviewed
    #[arg(long)]
    pub at_arrival: Option<loopflow_model::id::LfProcessId>,
    /// Choose the loop's next move at this checkpoint
    #[arg(long, value_enum, conflicts_with = "from")]
    pub decision: Option<loopflow_execution::graph::transitions::GraphDecision>,
    #[arg(long)]
    pub name: Option<String>,
    /// Fork from another Work's branch; push if absent or an unpublished parent is ahead
    #[arg(long = "stack-on", value_name = "PARENT")]
    pub stack_on: Option<String>,
    #[arg(long)]
    pub directive: Option<String>,
    /// Direction for this run, published to the Work
    #[arg(long)]
    pub reason: Option<String>,
    /// Run on a free machine you own in this pool
    #[arg(long)]
    pub pool: Option<String>,
    /// Rent a machine from this on-demand (after `--pool`, only when none is free)
    #[arg(long)]
    pub rent: Option<String>,
    /// Print where it would run and the most it could cost; run nothing
    #[arg(long)]
    pub quote: bool,
    /// Open the Work's primary conversation locally after launch returns
    #[arg(long)]
    pub open: bool,
}

#[derive(Args, Debug)]
pub struct TaskCreateArgs {
    /// Retry a submitted creation with the same identity and content
    #[arg(long)]
    pub request_id: Option<String>,
    /// Existing conversation to promote without replaying its input
    #[arg(long, id = "create_session")]
    pub session: Option<String>,
    /// Existing linked checkout to adopt
    #[arg(long)]
    pub worktree: Option<PathBuf>,
    /// What you want, in your words: the Work's notes, its first line the title.
    /// With --run, also the first turn of its conversation
    #[arg(conflicts_with = "notes")]
    pub request: Option<String>,
    /// Create without a Wave (the default)
    #[arg(long, hide = true, conflicts_with = "wave")]
    pub no_wave: bool,
    /// Released spelling for filing under a Wave
    #[arg(long, hide = true, conflicts_with = "parent")]
    pub wave: Option<String>,
    /// File as a child of this Work. Omit to file at the repository root.
    #[arg(long, value_name = "ID")]
    pub parent: Option<String>,
    /// Save a name for this area. Its title defaults to the name.
    #[arg(long, conflicts_with_all = ["wave", "no_wave", "create_session", "worktree", "run", "request_id"])]
    pub name: Option<String>,
    /// Create and link a Project in the repository's tracker
    #[arg(long, requires = "name")]
    pub project: bool,
    /// Work title; omitted when a name or report supplies it
    #[arg(long)]
    pub title: Option<String>,
    /// Markdown description. Use `-` to read stdin.
    #[arg(long = "description", alias = "notes")]
    pub notes: Option<String>,
    /// Start it as `lf run` does, then open its conversation here
    #[arg(long)]
    pub run: bool,
    /// The graph it takes up in place of the default
    #[arg(long, requires = "run")]
    pub graph: Option<String>,
}

#[derive(Args, Debug)]
pub struct TaskListArgs {
    /// Show the saved My Work tree across repositories
    #[arg(long)]
    pub all: bool,
    /// Number of levels below the displayed root
    #[arg(long, conflicts_with = "closed")]
    pub depth: Option<u32>,
    /// Only Work whose title or identifier contains this text
    pub query: Option<String>,
    /// List named areas
    #[arg(long)]
    pub named: bool,
    /// List Work attended on this Machine
    #[arg(long)]
    pub attended: bool,
    /// Limit to a Work subtree
    #[arg(long, aliases = ["task", "wave"])]
    pub work: Option<String>,
    /// Project ID, provider ID, slug or name
    #[arg(long)]
    pub project: Option<String>,
    /// Only Work in this state
    #[arg(long, value_parser = ["unstarted", "idle", "active", "moving", "done", "abandoned"])]
    pub state: Option<String>,
    /// Page closed (done or abandoned) Work instead, most recently closed first
    #[arg(long)]
    pub closed: bool,
    /// Only Work closed since then: 7d, 24h, 30m or RFC3339
    #[arg(long, requires = "closed")]
    pub since: Option<String>,
    /// Previous page's `next` Work; keep the same filters
    #[arg(long, requires = "closed")]
    pub after: Option<String>,
    /// Closed Work per page
    #[arg(long, requires = "closed", default_value_t = commands::work::CLOSED_TASK_PAGE)]
    pub limit: usize,
    /// Print a JSON line now and each time the list changes, until stdin closes
    #[arg(short = 's', long, conflicts_with = "closed")]
    pub subscribe: bool,
    #[command(flatten)]
    pub selection: crate::lf::Selection,
}

#[derive(Subcommand, Debug)]
pub enum TaskCommand {
    /// Read pending Hub sync delivery
    #[command(hide = true)]
    SyncStatus {},
    /// Legacy Desktop detail payload
    #[command(hide = true)]
    Detail {
        #[arg(value_name = "WORK")]
        issue: String,
        #[command(flatten)]
        selection: crate::lf::Selection,
    },
    /// Released Desktop closed-Task fallback.
    #[command(hide = true)]
    ClosedTasks {
        work: String,
        #[arg(long)]
        after: Option<String>,
    },
    /// List open Work in this repository or the saved My Work tree
    #[command(name = "ls", alias = "list")]
    List(TaskListArgs),
    /// Show the saved Work brief and its execution on this Machine
    #[command(alias = "get")]
    Show {
        #[arg(value_name = "WORK")]
        issue: String,
        /// Print a JSON line now and each time the Work changes, until stdin closes
        #[arg(short = 's', long)]
        subscribe: bool,
        #[command(flatten)]
        selection: crate::lf::Selection,
    },

    /// Read the pane used by the released Desktop
    #[command(hide = true)]
    Pane {
        #[arg(value_name = "WORK")]
        issue: String,
        #[arg(short = 's', long)]
        subscribe: bool,
        #[command(flatten)]
        selection: crate::lf::Selection,
    },
    /// Address this Work's checkpoints to the person on this Machine
    Attend {
        #[arg(value_name = "WORK")]
        issue: String,
    },
    /// Stop addressing this Work's checkpoints directly to the person
    Unattend {
        #[arg(value_name = "WORK")]
        issue: String,
    },

    /// Prepare a Work checkout without launching a Run
    #[command(hide = true)]
    Checkout {
        #[arg(value_name = "WORK")]
        issue: Option<String>,
        #[arg(long)]
        name: Option<String>,
        /// Fork from another Work's branch; push if absent or an unpublished parent is ahead
        #[arg(long = "stack-on", value_name = "PARENT")]
        stack_on: Option<String>,
        #[arg(long)]
        directive: Option<String>,
        /// Hand off a child-specific design from the caller's checkout
        #[arg(long, value_name = "PATH")]
        design: Option<PathBuf>,
        /// Restore a missing Work branch from a deliberately recovered commit; never reset existing work
        #[arg(long, value_name = "COMMIT", conflicts_with_all = ["stack_on", "name", "directive", "design"])]
        recover_from: Option<String>,
    },
    /// Answer a waiting checkpoint by its exact step and generation, and
    /// carry the run it advances (`checkpoint.reply`)
    #[command(hide = true)]
    Reply(CheckpointAnswerArgs),
    /// Admit a new primary Run under an immutable request ID
    #[command(hide = true)]
    Admit {
        #[arg(value_name = "WORK")]
        issue: String,
        graph: Option<String>,
        /// Run an ephemeral Flow: Graph YAML frozen into this Run alone.
        /// A Flow's YAML starts with `- `, so the value may begin with a hyphen.
        #[arg(long, conflicts_with = "graph", allow_hyphen_values = true)]
        flow: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        request_id: String,
    },
    /// Run the Work's Graph in its worktree until the next review;
    /// returns once it runs (`-b` runs every step headless to `end` and waits)
    #[command(
        hide = true,
        after_help = "Work keeps the graph it took up. Its first run can select a graph, inherit \
a `graph` setting from Work, or use `code`. At a breakpoint the preceding step is finished. Continue to accept its \
proposal or use --decision and --reason to choose another loop pass. A run that fails starts again at the \
step that failed. Use --from to rerun an earlier step. `-i` keeps the run in this terminal. \
Workers run headless and the Task conversation presents their results at breakpoints. \
A run that reaches a merging step, as `-b` does, may merge the PR \
unless someone turned auto off; then it waits at the landing step until `lf task auto on`. `-b` turns \
no auto on: a run carried again after it dies stops at its next breakpoint. Add --open to open its primary conversation locally when the launch returns, \
using lf open's ordinary host selection. Preview and --quote open nothing."
    )]
    Run(TaskRunArgs),
    /// Complete a Work without moving its Graph; open children need --children
    #[command(
        after_help = "A Task with open children refuses to complete, writing nothing, and lists every open descendant. Pass --children rehome to move its direct open children up to the nearest open ancestor (or to the top level) where they stay open, or --children abandon to mark merged descendants done and abandon the rest, closing their PRs and deleting their branches. --children abandon refuses while a descendant it would abandon has a running Graph, headless run or active turn; a conversation idle at a breakpoint is closed. `lf task reopen` reopens a done or abandoned Task."
    )]
    Complete {
        #[arg(value_name = "WORK")]
        issue: String,
        /// What happens to open children: rehome keeps them open under the nearest open ancestor; abandon settles them
        #[arg(long, value_enum)]
        children: Option<loopflow_storage::sqlite::children::ChildPolicy>,
        /// Why, kept in the Work's completion
        #[arg(long)]
        reason: Option<String>,
    },
    /// Reopen a done or abandoned Work at its current Graph position
    Reopen {
        #[arg(value_name = "WORK")]
        issue: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Create Work; with --run, also start its Graph
    #[command(
        after_help = "Plain creation files new top-level work and never adopts the current checkout or invoking Session. Pass --parent WORK to file under any Work. --run starts the new Work. Pass --session SESSION or --worktree PATH to adopt existing work, with or without --run. Find Loopflow Session IDs with `lf session ls --json`; an agent keeping its chat passes its own ID explicitly. Explicit-source retries return the same Work. Shared checkouts stay shared. Adoption preserves files, branch, history and live attachment; creation alone starts no Graph and turns no auto on. Remote calls use sources on the selected Machine."
    )]
    Create(TaskCreateArgs),
    /// Claim the Work for you on this Machine
    Claim {
        #[arg(value_name = "WORK")]
        issue: String,
    },
    /// Unassign the Work: nobody owns it and its tracker shows no assignee; nothing
    /// moves it until someone claims or runs it. History stays intact
    Unassign {
        #[arg(value_name = "WORK")]
        issue: String,
    },
    /// Read recorded execution location for legacy peers and Desktop
    #[command(hide = true)]
    Location {
        #[arg(value_name = "WORK")]
        issue: String,
        /// Observe added Machines as well as this one
        #[arg(long)]
        peers: bool,
        #[arg(long, hide = true)]
        request: Option<String>,
    },
    /// Read the legacy Task status payload
    #[command(hide = true)]
    Status {
        /// Work selector. Defaults to this checkout's Work.
        #[arg(value_name = "WORK")]
        issue: Option<String>,
        /// Print a JSON line now and each time the status changes, until stdin closes
        #[arg(short = 's', long)]
        subscribe: bool,
        #[command(flatten)]
        selection: crate::lf::Selection,
    },
    /// Show this Work's patch, or its changed paths with `--files`
    Diff {
        #[arg(value_name = "WORK")]
        issue: String,
        path: Option<String>,
        #[arg(long, default_value = "parent")]
        base: String,
        /// Compare to this resolved commit instead of the working tree
        #[arg(long)]
        head: Option<String>,
        /// Compare a UTF-8 draft read from stdin without writing the worktree
        #[arg(long, requires = "path")]
        draft: bool,
        /// Open the comparison in Git's configured difftool (tracked files only)
        #[arg(long, conflicts_with = "draft")]
        difftool: bool,
        /// List changed paths and their states instead of the patch
        #[arg(long, visible_alias = "stat", conflicts_with_all = ["path", "draft", "difftool"])]
        files: bool,
    },
    /// Find declarations of a name in this Work's checkout
    #[command(hide = true)]
    Symbols {
        #[arg(value_name = "WORK")]
        issue: String,
        name: String,
        /// Limit the search to this checkout-relative file
        #[arg(long)]
        path: Option<String>,
    },
    /// Search for literal text in this Work's checkout
    #[command(hide = true)]
    Grep {
        #[arg(value_name = "WORK")]
        issue: String,
        query: String,
        /// Match only at word boundaries
        #[arg(long)]
        whole_word: bool,
    },
    /// Find files anywhere in this Work's checkout, including scratch
    #[command(hide = true)]
    Find {
        #[arg(value_name = "WORK")]
        issue: String,
        query: Option<String>,
        /// Maximum paths to return
        #[arg(long)]
        limit: Option<usize>,
    },
    /// List one directory in this Work's worktree
    #[command(hide = true)]
    Files {
        #[arg(value_name = "WORK")]
        issue: String,
        #[arg(default_value = ".")]
        directory: String,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        show_ignored: bool,
    },
    /// Read one file from the Work checkout
    #[command(hide = true)]
    File {
        #[arg(value_name = "WORK")]
        issue: String,
        path: String,
        /// Read the file at this commit (parent, head or a resolved SHA) instead of the working tree
        #[arg(long, conflicts_with = "recoveries")]
        at: Option<String>,
        /// Return metadata only when the file exceeds this many bytes
        #[arg(long, conflicts_with = "recoveries")]
        max_bytes: Option<usize>,
        /// Inspect retained versions, including late writes; omitted for fast content reads
        #[arg(long)]
        recoveries: bool,
    },
    /// Save UTF-8 stdin with an expected revision and retained recovery files
    #[command(hide = true)]
    Save {
        #[arg(value_name = "WORK")]
        issue: String,
        path: String,
        #[arg(long)]
        revision: String,
    },
    /// Cancel Work, close its PRs, and remove its branches and checkout
    #[command(
        after_help = "Work with open children refuses, writing nothing, and lists every open descendant. Pass --children rehome to move its direct open children up to the nearest open ancestor (or to the top level), or --children abandon to mark merged descendants done and abandon the rest. The repository root cannot be abandoned."
    )]
    Abandon {
        #[arg(value_name = "WORK")]
        issue: String,
        /// What happens to open children: rehome keeps them open under the nearest open ancestor; abandon settles them
        #[arg(long, value_enum)]
        children: Option<loopflow_storage::sqlite::children::ChildPolicy>,
        /// Why, kept with the Work
        #[arg(long)]
        reason: Option<String>,
        /// Remove the checkout even though it holds unpushed work, which is lost
        #[arg(short = 'f', long)]
        force: bool,
    },
    /// Update the title, description or placement of Work
    Update {
        #[arg(value_name = "WORK")]
        issue: String,
        #[arg(long)]
        title: Option<String>,
        /// Set the Work name, or use `none` to clear it
        #[arg(long)]
        name: Option<String>,
        /// Markdown description. Use `-` to read stdin.
        #[arg(long = "description", alias = "notes", conflicts_with = "edit")]
        notes: Option<String>,
        /// Open the description in your Git editor
        #[arg(long)]
        edit: bool,
        /// Zero-based position in the Project's Work order
        #[arg(long)]
        rank: Option<u32>,
        /// Assignee identity; tracker user ID in connected plans
        #[arg(long)]
        assignee: Option<String>,
        /// Parent Work selector, or `none` for the repository root
        #[arg(long, value_name = "WORK")]
        parent: Option<String>,
    },
    /// Tracker links on Work: list, add, remove, or sync
    Link {
        #[command(subcommand)]
        cmd: LinkCommand,
    },
    /// Move Work to another Machine, preserving its checkout and recorded work
    #[command(
        after_help = "`--to` stops the Graph, commits and pushes the checkout, transfers Work and its Session, and continues the Graph at its saved step. A checkout mid-merge or mid-rebase refuses to move. If a transfer fails to arrive, rerun the command to deliver it. Use `lf work update --parent` to change tree placement.
  lf work move LOO-12 --to mini"
    )]
    Move {
        #[arg(value_name = "WORK")]
        issue: String,
        /// Destination Machine label or ID
        #[arg(long = "to", visible_alias = "machine", value_name = "LABEL_OR_ID")]
        machine: String,
    },
    /// Turn the Work's auto setting on or off: whether runs continue through breakpoints
    Auto {
        #[command(subcommand)]
        cmd: AutoCommand,
    },
    /// Hold the Work’s Graph at its current step and keep its conversation open
    #[command(hide = true)]
    Pause {
        #[arg(value_name = "WORK")]
        issue: String,
    },
    /// `lf run pause RUN_ID`, resolved to its Work's pause or interrupt at dispatch
    #[command(hide = true)]
    PauseRun {
        run_id: String,
        #[arg(long)]
        stop: bool,
    },
    /// Stop the Task's running Graph or Task run and its scheduled automation
    #[command(hide = true)]
    Interrupt {
        #[arg(value_name = "WORK")]
        issue: String,
    },
    /// Wait without polling an LM
    Wait {
        #[arg(value_name = "WORK")]
        issue: String,
        /// `breakpoint`: it waits at a breakpoint, its Graph reached `end`, or
        /// it is done. `submitted`: its PR is open, or it is done. `terminal`:
        /// it is done or abandoned.
        #[arg(
            long,
            default_value = "terminal",
            value_parser = ["breakpoint", "submitted", "terminal"]
        )]
        until: String,
        #[arg(long)]
        timeout: Option<String>,
    },
}

impl TaskCommand {
    pub fn selector(&self) -> Option<&str> {
        match self {
            Self::List(_)
            | Self::ClosedTasks { .. }
            | Self::Create(_)
            | Self::Reply(_)
            | Self::PauseRun { .. }
            | Self::SyncStatus { .. } => None,
            Self::Status { issue, .. }
            | Self::Run(TaskRunArgs { issue, .. })
            | Self::Checkout { issue, .. } => issue.as_deref(),
            Self::Auto { cmd } => cmd.issue().as_deref(),
            Self::Link { cmd } => Some(cmd.issue()),
            Self::Admit { issue, .. }
            | Self::Pane { issue, .. }
            | Self::Attend { issue, .. }
            | Self::Unattend { issue, .. }
            | Self::Detail { issue, .. }
            | Self::Show { issue, .. }
            | Self::Location { issue, .. }
            | Self::Claim { issue, .. }
            | Self::Unassign { issue, .. }
            | Self::Move { issue, .. }
            | Self::Complete { issue, .. }
            | Self::Reopen { issue, .. }
            | Self::Diff { issue, .. }
            | Self::Find { issue, .. }
            | Self::Grep { issue, .. }
            | Self::Symbols { issue, .. }
            | Self::Files { issue, .. }
            | Self::File { issue, .. }
            | Self::Save { issue, .. }
            | Self::Abandon { issue, .. }
            | Self::Update { issue, .. }
            | Self::Pause { issue, .. }
            | Self::Interrupt { issue, .. }
            | Self::Wait { issue, .. } => Some(issue),
        }
    }

    pub fn selector_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::List(_)
            | Self::ClosedTasks { .. }
            | Self::Create(_)
            | Self::Reply(_)
            | Self::PauseRun { .. }
            | Self::SyncStatus { .. } => None,
            Self::Status { issue, .. }
            | Self::Run(TaskRunArgs { issue, .. })
            | Self::Checkout { issue, .. } => issue.as_mut(),
            Self::Auto { cmd } => cmd.issue_mut().as_mut(),
            Self::Link { cmd } => Some(cmd.issue_mut()),
            Self::Admit { issue, .. }
            | Self::Pane { issue, .. }
            | Self::Attend { issue, .. }
            | Self::Unattend { issue, .. }
            | Self::Detail { issue, .. }
            | Self::Show { issue, .. }
            | Self::Location { issue, .. }
            | Self::Claim { issue, .. }
            | Self::Unassign { issue, .. }
            | Self::Move { issue, .. }
            | Self::Complete { issue, .. }
            | Self::Reopen { issue, .. }
            | Self::Diff { issue, .. }
            | Self::Find { issue, .. }
            | Self::Grep { issue, .. }
            | Self::Symbols { issue, .. }
            | Self::Files { issue, .. }
            | Self::File { issue, .. }
            | Self::Save { issue, .. }
            | Self::Abandon { issue, .. }
            | Self::Update { issue, .. }
            | Self::Pause { issue, .. }
            | Self::Interrupt { issue, .. }
            | Self::Wait { issue, .. } => Some(issue),
        }
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum InstallFrequency {
    Weekly,
    Daily,
    Hourly,
    #[value(name = "5min")]
    FiveMinutes,
}

#[derive(Subcommand, Debug)]
pub enum InstallCommand {
    /// Reconcile the selected installation's local server for a client.
    #[command(hide = true)]
    Server {
        /// Retain a rental caller’s portable profile from stdin before starting.
        #[arg(long)]
        profile_stdin: bool,
    },
    /// Run `lf install` on your stream on a schedule (launchd, also at login; cron on Linux),
    Schedule {
        /// Weekly: Monday 09:00; daily: 09:00; otherwise on clock boundaries (local time).
        /// Defaults to the installed schedule's, else daily.
        #[arg(value_enum)]
        frequency: Option<InstallFrequency>,
    },
    /// Record this Loopflow.app, updated in place, as the install: migrate the
    /// store and link `lf` into it. Moves no files.
    #[command(hide = true)]
    Adopt,
    /// Continue one interrupted installation switch from its pinned candidate.
    #[command(hide = true)]
    RecoverSwitch {
        /// The fixed receipt to continue; omitted, recover the active switch with its pinned owner.
        #[arg(long)]
        switch: Option<String>,
    },
    /// Preview whether this build may replace the global lf (read-only).
    /// Reads the shared store's migration frontier and validates executable
    /// planning references against this binary without changing that frontier.
    /// Exits non-zero on refusal so a caller can gate on it.
    #[command(hide = true)]
    Preflight {},
    /// Advance the receipt-selected store with this exact candidate's registry.
    #[command(hide = true)]
    AdvanceSwitch {
        #[arg(long)]
        switch: String,
    },
    /// Promote this build to the global CLI: content-address it into ~/.lf/bin
    /// and atomically repoint the target symlink, under the exclusive promotion
    /// lock. Refuses — leaving every target unchanged — on incompatible
    /// schema or persisted executable evidence.
    #[command(hide = true)]
    Promote {
        /// The global CLI symlink to replace (e.g. ~/.local/bin/lf).
        #[arg(long)]
        cli_target: PathBuf,
        /// A staged Loopflow.app bundle to install alongside the CLI.
        #[arg(long)]
        app_source: Option<PathBuf>,
        /// The global Loopflow.app path to replace atomically.
        #[arg(long)]
        app_target: Option<PathBuf>,
        /// A retired app bundle to remove after the new app commits.
        #[arg(long)]
        legacy_app_target: Option<PathBuf>,
        /// Regenerate global skills after the promotion commits.
        #[arg(long)]
        sync_skills: bool,
        /// Validate and print the preview but change nothing.
        #[arg(long)]
        preview: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum PlanCommand {
    /// Print compact Task rows for a board
    Board {
        wave: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        selection: crate::lf::Selection,
    },
    /// Print each Wave's plan as Desktop shows it: every Task's section, condition and controls
    #[command(name = "ls", alias = "list")]
    List {
        /// One Wave; omitted reads the repository's Waves
        wave: Option<String>,
        /// Only this Task, open or closed
        #[arg(long)]
        task: Option<String>,
        /// Every repository's Waves
        #[arg(long)]
        all: bool,
        /// Print a JSON line now and each time the plan changes, until stdin closes
        #[arg(short = 's', long)]
        subscribe: bool,
        #[command(flatten)]
        selection: crate::lf::Selection,
    },
}

/// Manage the installed artifacts and exported skills.
#[derive(Debug, Subcommand)]
pub enum SelfCommand {
    /// Install the newest Loopflow on your stream from any directory
    #[command(
        after_help = "Without a stream flag, follows the stream recorded in ~/.lf/config.yaml \
(`stable` when none is recorded). A flag switches the stream and records it. \
A stream whose build cannot open this Machine's store keeps the installed lf until it can."
    )]
    Install {
        /// Follow the newest green main build (needs `gh` auth)
        #[arg(long, group = "stream")]
        dev: bool,
        /// Follow the newest release or candidate
        #[arg(long, group = "stream")]
        preview: bool,
        /// Follow GitHub's Latest stable release
        #[arg(long, group = "stream")]
        stable: bool,
        #[command(subcommand)]
        cmd: Option<InstallCommand>,
    },
    /// Export skills and Graphs into native vendor Skills directories
    #[command(name = "sync-skills")]
    SyncSkills {
        /// Confirm writes under ~/ without prompting
        #[arg(short = 'y', long = "yes")]
        yes: bool,
        /// Keep stale loopflow-generated skills
        #[arg(long = "no-prune")]
        no_prune: bool,
        /// Export repository definitions into this checkout instead of home
        #[arg(long)]
        repo: bool,
    },
}

/// Read Loopflow configuration.
#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Adopt a recovery mapping into this clone, or personal global configuration
    Import {
        path: PathBuf,
        /// JSON pointer to the authored mapping, for example /repo/owner~1project
        #[arg(long, default_value = "")]
        pointer: String,
        #[arg(long)]
        global: bool,
        /// Replace conflicting declarations explicitly
        #[arg(long)]
        replace: bool,
    },
    /// Inspect origin profile retention and explicitly keep or replace divergent files
    Retained {
        #[arg(long, conflicts_with = "keep")]
        replace: bool,
        #[arg(long)]
        keep: bool,
    },
    /// Inspect the preference cutover; explicitly accept changed file precedence
    Migrate {
        #[arg(long)]
        accept: bool,
    },
    /// Discover typed settings, destinations, combination rules and portability
    Catalog {},
    /// Inspect effective settings and declarations for Global, a checkout or a Wave
    Scope(commands::setting::ScopeArgs),
    /// Show effective settings and their sources without launching
    #[command(alias = "settings")]
    Show {
        #[arg(long)]
        skill: Option<String>,
        #[arg(long)]
        graph: Option<String>,
        #[arg(long, requires = "graph")]
        step: Option<String>,
        #[command(flatten)]
        output: commands::config::ShowOptions,
    },
    /// Read a setting declared on Work, in personal files, or in committed config
    #[command(after_help = SETTING_KEYS)]
    Get {
        key: String,
        #[command(flatten)]
        destination: commands::setting::DestinationArgs,
    },
    /// Set a repository or Work setting and sync it across your Machines
    #[command(after_help = SETTING_KEYS)]
    Set {
        key: String,
        value: String,
        #[command(flatten)]
        destination: commands::setting::DestinationArgs,
    },
    /// Clear a setting's declaration and reveal the inherited value
    #[command(after_help = SETTING_KEYS)]
    Unset {
        key: String,
        #[command(flatten)]
        destination: commands::setting::DestinationArgs,
    },
    /// Explain how a setting resolves where it would be declared: every
    /// source's candidate and the value a launch there uses
    Explain {
        key: String,
        #[command(flatten)]
        destination: commands::setting::DestinationArgs,
    },
    /// Print the configured participant display name.
    User {},
    /// Establish or print this repository's selected planning identity
    Repo {
        /// Associate this checkout with a repository identity, retaining prior IDs
        #[arg(long)]
        bind: Option<loopflow_model::durable::RepositoryId>,
        /// Reconnect retained Work after a move predating its Git locator
        #[arg(long, conflicts_with = "bind")]
        relocate: Option<loopflow_model::durable::RepositoryId>,
    },
}

/// Name and connect to machines.
#[derive(Debug, Subcommand)]
pub enum MachineCommand {
    /// Replace configured forward.files on the named Machine and optionally restart one conversation.
    Forward {
        label: String,
        /// Restart this Task's primary Session after all files arrive
        #[arg(long, conflicts_with = "session")]
        task: Option<String>,
        /// Restart this Session's provider after all files arrive
        #[arg(long)]
        session: Option<String>,
    },
    /// Sign Machines in through each provider's own login, approved in this
    /// Machine's browser; with no Machine named, this one
    Login {
        /// claude, codex, github, linear, asana, doppler or opencode
        provider: loopflow_execution::provider_auth::Provider,
        /// Added Machines to sign in; claude, asana and doppler sign
        /// in on this Machine only (Claude reaches others as a forwarded token)
        machines: Vec<String>,
        /// Open the approval page in this Chrome profile, by name or directory
        #[arg(long)]
        chrome_profile: Option<String>,
        /// Store an API key from the environment instead (OpenCode, this Machine)
        #[arg(long, conflicts_with = "machines")]
        api_key: bool,
        /// Every added Machine whose login reads signed out, or that refused a
        /// launch with none since
        #[arg(long, conflicts_with_all = ["machines", "api_key"])]
        refused: bool,
    },
    /// Sign Machines out through each provider's own logout; with no Machine
    /// named, this one
    Logout {
        /// claude, codex, github, linear, asana, doppler or opencode
        provider: loopflow_execution::provider_auth::Provider,
        /// Added Machines to sign out
        machines: Vec<String>,
    },
    /// What a Machine is signed in to, asked of its own clients; with no
    /// Machine named, this one
    Logins {
        /// An added Machine
        machine: Option<String>,
    },
    /// Receive service credentials (credential bytes use stdin only).
    #[command(hide = true)]
    Credentials {
        #[command(subcommand)]
        cmd: MachineCredentialCommand,
    },
    /// Name this Machine for teammates, or `off` to make it private again.
    /// A private Machine's ownership entries carry only its id.
    Public { name: String },
    /// Diagnose installation, storage and stray lf processes
    Doctor {
        /// Diagnose repository planning without changing it
        #[arg(long = "plan")]
        planning: bool,
        /// Show how much Session history providers still keep, and what they remove next
        #[arg(long, conflicts_with = "planning")]
        retention: bool,
    },
    /// Apply store retention: end runs and agents nobody saw exit, expire
    /// Session history past 90 days and reclaim the space
    #[command(
        after_help = "The Machine server runs this every hour. Turns are kept; history an earlier \
                      lf wrote into loopflow.db moves to history.db."
    )]
    Prune {},
    /// Finish deleting the checkouts of ended Work: every pending one, or one Work's
    #[command(hide = true)]
    Cleanup {
        #[arg(value_name = "WORK")]
        issue: Option<String>,
    },
    /// Print this machine's stable local Machine identity.
    #[command(name = "self")]
    Self_ {},
    /// List checkpoints addressed to you across registered Machines
    Ready {
        /// Print a JSON line now and each time the list changes, until stdin closes
        #[arg(short = 's', long)]
        subscribe: bool,
    },
    /// Show Works, Workspaces and Sessions across registered Machines
    State {
        /// Print a JSON line now and each time the state changes, until stdin closes
        #[arg(short = 's', long)]
        subscribe: bool,
    },
    /// Show one Run and every step it took or stopped at
    #[command(hide = true)]
    Run { run_id: String },
    /// List Runs recorded on this Machine
    #[command(hide = true)]
    Runs {
        issue: Option<String>,
        #[arg(long)]
        current: bool,
        #[arg(long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        after: Option<String>,
    },
    /// Discover a remote machine and save its SSH destination
    Add {
        target: String,
        #[arg(long)]
        label: Option<String>,
        /// The pool of machines you own it joins
        #[arg(long)]
        pool: Option<String>,
        /// What it cost you, committed when added
        #[arg(long, value_name = "USD")]
        cost_usd: Option<loopflow_storage::rental::Usd>,
        /// After this RFC 3339 time it takes no new work
        #[arg(long, value_name = "RFC3339")]
        expires_at: Option<String>,
        /// Maximum unfinished Tasks this machine holds at once (default 1)
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        slots: Option<u32>,
        /// Forward this Machine's SSH agent whenever `lf --machine` reaches it
        #[arg(long)]
        forward_agent: bool,
    },
    /// List saved machines without connecting
    #[command(name = "ls", alias = "list")]
    List { label: Option<String> },
    /// Check reachability and version without prompting
    Status { label: Option<String> },
    /// Show this Machine's hub, select an added Machine as its hub, or sync the plan with it
    #[command(args_conflicts_with_subcommands = true)]
    Hub {
        machine: Option<String>,
        /// Use this Machine as its own hub
        #[arg(long, conflicts_with = "machine")]
        clear: bool,
        #[command(subcommand)]
        cmd: Option<HubCommand>,
    },
    /// Change a saved machine's label
    Rename { label: String, name: String },
    /// Forget a connection without touching remote work
    Remove { label: String },
    /// Give a rented machine back now: copy its records, then delete it
    End {
        label: String,
        /// Delete even though it holds unpushed work, which is lost
        #[arg(long)]
        force: bool,
    },
    /// Group machines you own; a pool takes new work only on a free machine
    Pool {
        #[command(subcommand)]
        cmd: PoolCommand,
    },
    /// Rent machines from a provider within a limit and an hourly price
    Ondemand {
        #[command(subcommand)]
        cmd: OndemandCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum PoolCommand {
    /// Name a pool of machines you own
    Add { name: String },
    /// Each pool's machines, cost, expiry and what they hold
    #[command(name = "ls", alias = "list")]
    List {},
    /// Change how many unfinished Tasks a machine holds at once, without connecting
    Slots {
        machine: String,
        #[arg(value_parser = clap::value_parser!(u32).range(1..))]
        slots: u32,
    },
    /// Take no new work; what the pool holds stays
    Off { name: String },
    /// Take new work again
    On { name: String },
    /// Forget a pool; its machines stay added
    Remove { name: String },
}

#[derive(Debug, Subcommand)]
pub enum OndemandCommand {
    /// Name what to rent and the most it may cost
    Add {
        name: String,
        #[arg(long, value_enum)]
        provider: loopflow_storage::rental::Provider,
        #[arg(long)]
        vcpus: u32,
        #[arg(long)]
        memory_gb: u32,
        /// Modal sizes disk itself
        #[arg(long, default_value_t = 10)]
        disk_gb: u32,
        /// One GPU, on runpod (A40, A6000, L4, RTX4090, L40S, A100, H100),
        /// aws (L4, A10G) or modal (T4, L4, A10G, L40S, A100, H100)
        #[arg(long)]
        gpu: Option<String>,
        /// Interruptible capacity on aws or runpod, bid at the admitted price;
        /// the provider may end it early, losing unpushed work
        #[arg(long)]
        spot: bool,
        /// Reserve the full CPU and memory limits on Modal
        #[arg(long)]
        reserved: bool,
        /// Hard deadline for each machine it rents, at most 24
        #[arg(long, default_value_t = loopflow_storage::rental::DEFAULT_HOURS)]
        hours: f64,
        /// Machines rented at once
        #[arg(long)]
        max: u32,
        /// Above this hourly price nothing is rented
        #[arg(long, value_name = "USD")]
        max_usd_per_hour: loopflow_storage::rental::Usd,
        /// Providers each rental is signed in to as it starts (codex, github,
        /// linear or opencode); unset, each of those signed in here. Claude
        /// arrives with each launch as the token `forward.env` names
        #[arg(long, value_delimiter = ',', value_name = "PROVIDER")]
        logins: Vec<loopflow_execution::provider_auth::Provider>,
    },
    /// Templates, budgets and the machines each has rented
    #[command(name = "ls", alias = "list")]
    List {},
    /// Change how many machines it rents at once; current machines stay
    Max { name: String, max: u32 },
    /// Rent a machine by hand; it lasts until its hours, its cap or `lf machine end`
    Rent {
        name: String,
        #[arg(long)]
        hours: Option<f64>,
        /// Spend at most this much on it
        #[arg(long, value_name = "USD")]
        max_usd: Option<loopflow_storage::rental::Usd>,
    },
    /// Forget it; its rentals' history stays
    Remove { name: String },
}

#[derive(Debug, Subcommand)]
pub enum MachineCredentialCommand {
    /// Resume the selected conversation with the newly delivered files.
    #[command(hide = true)]
    Restart {
        /// Select the Task's primary Session
        #[arg(long)]
        task: bool,
        id: String,
    },
    /// Receive a fresh login as JSON on stdin; preserve existing accounts.
    Receive,
}

#[derive(Subcommand, Debug)]
pub enum WsCommand {
    /// Commit changes and push unless on the default branch
    Commit {
        #[arg(short = 'm', long = "message")]
        message: Option<String>,
        /// Keep the commit local
        #[arg(long)]
        no_push: bool,
        #[arg(long = "no-add")]
        no_add: bool,
        /// Commit only these paths, preserving other staged and unstaged edits
        #[arg(value_name = "PATH", conflicts_with = "no_add")]
        paths: Vec<String>,
        /// Commit everything a finished skill step left, titled `lf <SKILL>: …`, and push
        #[arg(long, value_name = "SKILL", conflicts_with_all = ["message", "no_add", "no_push", "paths"])]
        step: Option<String>,
    },
    /// Merge upstream into the current branch (default: main or stack parent)
    Sync(SyncArgs),
    /// Push and create or update a ready PR, targeting the stack parent
    Publish {
        /// Pull request title
        #[arg(long = "title")]
        title: Option<String>,
        /// Pull request body
        #[arg(long = "body")]
        body: Option<String>,
    },
    /// Sync and publish the exact head for a person to merge
    Submit(DeliveryArgs),
    /// Sync, arm exact-head auto-merge, and repair CI until merged
    Land {
        /// Return once auto-merge is armed, without watching or repairing CI
        #[arg(long)]
        no_wait: bool,
        #[command(flatten)]
        delivery: DeliveryArgs,
    },
}

#[derive(Subcommand, Debug)]
pub enum WorktreeCommand {
    /// Create a standalone worktree or a checkout for existing Work
    Create(WorkspacePlaceArgs),
    /// Print the checkout path for a name or branch
    Path { name: String },
    /// List live managed worktrees on this Machine
    #[command(alias = "list")]
    Ls {
        /// Fetch origin and fast-forward this repository's main before listing
        #[arg(long)]
        sync: bool,
    },
    /// Prune worktrees, completed build output, or finished branches
    #[command(
        after_help = "Removes checkouts whose PR merged or closed, whose Task finished, or that \
                      have no Task or PR and sat untouched for a week, and names why each other \
                      checkout is kept. Recent working notes also keep a checkout. \
                      Unpushed commits and source changes are saved under \
                      refs/lf/pruned/<branch>/ before removal."
    )]
    Prune {
        /// Remove every checkout no unfinished Task or running process holds
        #[arg(long, conflicts_with_all = ["builds", "branches"])]
        all: bool,
        /// Show what would be pruned without removing anything
        #[arg(long)]
        dry_run: bool,
        /// Reclaim old generated output from completed Tasks; retain checkouts
        #[arg(long)]
        builds: bool,
        /// Delete origin and local branches tied to merged PRs or finished Tasks
        #[arg(long, conflicts_with = "builds")]
        branches: bool,
        /// Keep output modified within this many hours
        #[arg(long, requires = "builds", default_value_t = 24)]
        retention_hours: u64,
        /// Maximum generated roots removed per invocation
        #[arg(long, requires = "builds", default_value_t = 8)]
        maximum_roots: usize,
        /// Maximum allocated bytes removed per invocation
        #[arg(long, requires = "builds", default_value_t = 64 * 1024 * 1024 * 1024)]
        maximum_bytes: u64,
    },
    /// Remove a Workspace and its local and remote branch, retaining PR and Work outcomes
    #[command(alias = "delete")]
    Rm {
        /// Worktree name to remove
        name: String,
        #[arg(short = 'f', long = "force")]
        force: bool,
    },
}

impl WorktreeCommand {
    pub fn changes_work(&self) -> bool {
        match self {
            Self::Path { .. } => false,
            Self::Ls { sync, .. } => *sync,
            Self::Prune { dry_run, .. } => !dry_run,
            Self::Create(_) | Self::Rm { .. } => true,
        }
    }
}

#[derive(Args, Debug)]
pub struct WorkspacePlaceArgs {
    /// Name of a standalone Workspace
    #[arg(conflicts_with = "work", value_name = "NAME")]
    pub name: Option<String>,
    /// Place a checkout for this Work without launching a Run
    #[arg(long, value_name = "WORK", conflicts_with_all = ["plan", "persistent", "stack"])]
    pub work: Option<String>,
    /// Print placement without creating anything
    #[arg(long)]
    pub plan: bool,
    /// Keep the standalone Workspace after delivery
    #[arg(long)]
    pub persistent: bool,
    /// Stack the standalone Workspace on the caller's branch
    #[arg(long, conflicts_with = "stack_on")]
    pub stack: bool,
    /// Override the checkout name for Work
    #[arg(long = "name", conflicts_with = "name")]
    pub branch_name: Option<String>,
    /// Stack Work on another Work's branch
    #[arg(long, value_name = "PARENT")]
    pub stack_on: Option<String>,
    /// Restore a missing Work branch from a deliberately recovered commit
    #[arg(long, value_name = "COMMIT", conflicts_with_all = ["stack_on", "branch_name"])]
    pub recover_from: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn every_provider_signs_in_and_out_through_machine_login() {
        for args in [
            vec!["lf", "--account", "claude=old@", "implement"],
            vec!["lf", "--only-account", "codex=old@", "implement"],
            vec!["lf", "session", "list", "--blocked"],
            vec!["lf", "machine", "credentials", "renew"],
            vec!["lf", "machine", "credentials", "inspect", "github", "jack"],
            vec!["lf", "machine", "login", "codex", "mini", "--refused"],
        ] {
            assert!(Cli::try_parse_from(&args).is_err(), "{args:?}");
        }
        for provider in [
            "claude", "codex", "github", "linear", "asana", "doppler", "opencode",
        ] {
            for verb in ["login", "logout"] {
                assert!(Cli::try_parse_from(["lf", "machine", verb, provider, "mini"]).is_ok());
            }
        }
        assert!(Cli::try_parse_from(["lf", "machine", "login", "claude", "--refused"]).is_ok());
        assert!(
            Cli::try_parse_from(["lf", "session", "restart", "--on", "claude", "-a", "codex"])
                .is_ok()
        );
    }

    #[test]
    fn an_ephemeral_flow_passes_as_one_yaml_argument() {
        let flow = "- cmd: help task\n- checkpoint: review\n";
        let cli = Cli::try_parse_from([
            "lf",
            "work",
            "admit",
            "LOO-1",
            "--request-id",
            "r",
            "--flow",
            flow,
        ])
        .expect("a Flow starting with `- ` parses as the --flow value");
        let Some(Commands::Task {
            cmd: TaskCommand::Admit { flow: parsed, .. },
        }) = cli.command
        else {
            panic!("expected lf work admit");
        };
        assert_eq!(parsed.as_deref(), Some(flow));
    }

    #[test]
    fn workspace_options_belong_to_open_and_exclude_one_conversation_modes() {
        for flags in [
            ["--here", "--tab"],
            ["--here", "--focus"],
            ["--tab", "--focus"],
            ["--workspace", "--here"],
            ["--workspace", "--tab"],
            ["--available", "--focus"],
            ["--available", "--workspace"],
        ] {
            assert!(Cli::try_parse_from(["lf", "open", flags[0], flags[1]]).is_err());
        }
        for option in ["--workspace", "--available", "--no-focus"] {
            assert!(Cli::try_parse_from(["lf", "open", option]).is_ok());
        }
    }

    #[test]
    fn desktop_shell_runtime_needs_no_gui_and_task_shell_is_removed() {
        assert!(Cli::try_parse_from(["lf", "task", "shell", "task-id"]).is_err());
        let cli = Cli::try_parse_from([
            "lf", "desktop", "shell", "task-id", "--id", "shell-id", "--create",
        ])
        .unwrap();
        // Only Close names the Machine that started the shell.
        assert!(Cli::try_parse_from([
            "lf",
            "desktop",
            "shell",
            "task-id",
            "--id",
            "s",
            "--started-on",
            "home_1",
        ])
        .is_err());
        let Some(Commands::Desktop { cmd }) = cli.command else {
            panic!("Desktop runtime command");
        };
        assert!(crate::lf::commands::desktop::runs_without_desktop(&cmd));
        assert!(cmd.changes_work());
        assert!(!cmd.is_read());
        let mut command = Cli::command();
        let task = command.find_subcommand_mut("task").unwrap();
        assert!(task.find_subcommand("shell").is_none());
        let desktop = command.find_subcommand_mut("desktop").unwrap();
        assert!(!desktop.render_help().to_string().contains("shell runtime"));
    }

    #[test]
    fn only_changes_to_work_record_a_process() {
        let records = |args: &[&str]| {
            Cli::try_parse_from(["lf"].iter().chain(args))
                .unwrap()
                .command
                .is_some_and(|command| command.changes_work())
        };
        assert!(!records(&["desktop", "focus"]));
        assert!(!records(&[
            "desktop",
            "dashboard",
            "rename",
            "query:q",
            "Mine",
            "--revision",
            "1"
        ]));
        assert!(records(&[
            "desktop",
            "dashboard",
            "rename",
            "task:t",
            "Mine",
            "--revision",
            "1"
        ]));
        assert!(records(&["desktop", "send", "hello"]));
        assert!(records(&["task", "create", "--title", "x"]));
        assert!(!records(&["task", "status", "x"]));
    }

    #[test]
    fn retired_surface_flags_are_rejected_for_a_valid_skill_command() {
        for flag in ["--ide", "--tui"] {
            let error = Cli::try_parse_from(["lf", flag, "skill", "debug"]).unwrap_err();
            assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
            assert!(error.to_string().contains(flag));
        }
    }

    #[test]
    fn select_belongs_to_the_reads_that_honour_it() {
        let words = |w: &[&str]| w.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(
            selected_paths(&words(&[
                "lf", "session", "list", "--json", "--select", "id,title"
            ])),
            Some(vec!["id".to_string(), "title".to_string()])
        );
        assert_eq!(
            selected_paths(&words(&["lf", "session", "list", "--json"])),
            None
        );
        assert!(
            Cli::try_parse_from(["lf", "task", "changes", "A-1", "--json", "--select", "id"])
                .is_err()
        );
    }

    #[test]
    fn session_list_selects_wave_and_optional_primary_without_changing_launch_wave() {
        use loopflow_execution::session::SessionPrimary;
        for (words, expected) in [
            (vec!["--primary"], SessionPrimary::All),
            (vec!["--primary", "task"], SessionPrimary::Task),
            (vec!["--primary=wave"], SessionPrimary::Wave),
            (vec!["--primary", "repository"], SessionPrimary::Repository),
        ] {
            let cli = Cli::try_parse_from(
                ["lf", "session", "list", "--wave", "craft", "--all"]
                    .into_iter()
                    .chain(words),
            )
            .unwrap();
            assert!(cli.wave.is_none());
            let Some(Commands::Session {
                cmd: SessionCommand::List(args),
            }) = cli.command
            else {
                panic!("session list")
            };
            assert_eq!(args.primary, Some(expected));
            assert_eq!(args.work.as_deref(), Some("craft"));
            assert!(!args.headless);
            assert!(args.all);
        }
        assert!(Cli::try_parse_from(["lf", "session", "list", "--offset", "1"]).is_err());
        assert!(Cli::try_parse_from(["lf", "session", "list", "--primary", "former"]).is_err());
    }

    #[test]
    fn session_list_adds_headless_and_rejects_history_and_mode_filters() {
        let cli = Cli::try_parse_from(["lf", "session", "list", "--headless"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Commands::Session {
                cmd: SessionCommand::List(SessionListArgs { headless: true, .. })
            })
        ));
        for flags in [
            vec!["--history"],
            vec!["--interactive", "true"],
            vec!["--interactive", "false"],
            vec!["--interactive", "all"],
        ] {
            assert!(
                Cli::try_parse_from(["lf", "session", "list"].into_iter().chain(flags)).is_err()
            );
        }
    }

    #[test]
    fn orphan_selects_inventory_and_cannot_opt_out_at_launch() {
        let cli = Cli::try_parse_from(["lf", "session", "list", "--orphan", "--json"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Commands::Session {
                cmd: SessionCommand::List(SessionListArgs { orphan: true, .. })
            })
        ));
        assert!(
            Cli::try_parse_from(["lf", "session", "list", "--orphan", "--task", "LOO-353"])
                .is_err()
        );
        assert!(Cli::try_parse_from(["lf", "--orphan", ":", "Start a conversation"]).is_err());
    }

    #[test]
    fn consolidated_commands_parse_without_old_namespaces() {
        use clap::CommandFactory;
        let command = Cli::command();
        assert!(command.find_subcommand("pm").is_none());
        assert!(command.find_subcommand("work").is_some());
        for verb in [
            "start", "stop", "pause", "resume", "catalog", "ls", "status",
        ] {
            assert!(
                command.find_subcommand(verb).is_none(),
                "removed root command {verb}"
            );
        }
        assert!(command.find_subcommand("op").is_none());
        let literal = crate::lf::navigation::normalize_args(
            ["lf", "wt", "create", "csv-export"]
                .map(String::from)
                .to_vec(),
        )
        .unwrap();
        assert_eq!(literal, ["lf", "worktree", "create", "csv-export"]);
        assert!(Cli::try_parse_from(literal).is_ok());
        assert!(command
            .find_subcommand("task")
            .unwrap()
            .find_subcommand("worktree")
            .is_none());
        assert!(command.find_subcommand("wave").is_none());
        for removed in ["start", "stop", "pause", "resume", "chat", "reply"] {
            assert!(command.find_subcommand(removed).is_none());
        }
        assert!(Cli::try_parse_from(["lf", "steer", "session_1", "m", "--repo"]).is_err());
        assert!(Cli::try_parse_from(["lf", "session", "steer", "session_1", "m"]).is_err());
        assert!(Cli::try_parse_from(["lf", "task", "steer", "LOO-1", "m"]).is_err());
        assert!(Cli::try_parse_from(["lf", "task", "admission", "LOO-1"]).is_err());
        assert!(Cli::try_parse_from(["lf", "task", "handoff", "LOO-1", "mini"]).is_err());
        for args in [
            vec!["lf", "skill", "ls"],
            vec!["lf", "work", "ls", "--named", "--json"],
            vec!["lf", "ws", "publish"],
            vec!["lf", "--work", "product", "steer", "keep attribution"],
            vec!["lf", "steer", "session_1", "keep attribution"],
            vec!["lf", "steer", "LOO-1", "keep attribution"],
            vec!["lf", "task", "move", "LOO-1", "--machine", "mini"],
            vec![
                "lf", "--work", "product", "config", "set", "machine", "mini",
            ],
            vec!["lf", "config", "unset", "agent", "--global"],
            vec!["lf", "machine", "doctor", "--plan", "--json"],
            vec!["lf", "work", "link", "sync", "product"],
            vec!["lf", "machine", "hub", "sync"],
            vec!["lf", "work", "diff", "product", "--stat"],
            vec!["lf", "work", "move", "LOO-1", "--to", "mini"],
            vec![
                "lf",
                "task",
                "auto",
                "off",
                "LOO-1",
                "--reason",
                "waiting on review",
            ],
        ] {
            assert!(Cli::try_parse_from(args.clone()).is_ok(), "{args:?}");
        }
        assert!(matches!(
            Cli::try_parse_from(["lf", "task", "unassign", "LOO-1"]).unwrap().command,
            Some(Commands::Task { cmd: TaskCommand::Unassign { issue, .. } }) if issue == "LOO-1"
        ));
        for verb in [
            "recover", "enable", "disable", "prepare", "advance", "defer", "resume", "release",
            "unclaim",
        ] {
            assert!(Cli::try_parse_from(["lf", "task", verb, "LOO-1"]).is_err());
        }
        assert!(Cli::try_parse_from(["lf", "wt", "list", "--full"]).is_err());
    }

    #[test]
    fn version_output_uses_the_embedded_build_identity() {
        let error = Cli::try_parse_from(["lf", "--version"]).expect_err("version exits");
        assert_eq!(error.kind(), clap::error::ErrorKind::DisplayVersion);
        assert_eq!(
            error.to_string(),
            format!("lf {}\n", crate::build_info::VERSION_LINE)
        );
    }

    #[test]
    fn server_access_is_separate_from_machine_routing_and_installation() {
        let args = crate::lf::navigation::normalize_args(
            ["lf", "server", "status"].map(str::to_owned).to_vec(),
        )
        .unwrap();
        assert_eq!(args, ["lf", "server", "status"]);
        let command = Cli::try_parse_from(args).unwrap().command.unwrap();
        assert!(!command.changes_work());
        assert!(matches!(
            command,
            Commands::Server {
                cmd: ServerCommand::Status
            }
        ));
        let describe = Cli::try_parse_from(["lf", "server", "describe", "--json"])
            .unwrap()
            .command
            .unwrap();
        assert!(!describe.changes_work());
        assert!(Cli::try_parse_from(["lf", "machine", "service", "run"]).is_err());
        assert!(Cli::try_parse_from(["lf", "server", "ensure"]).is_err());
        let tree = crate::lf::navigation::command_tree();
        let install = tree
            .find_subcommand("self")
            .unwrap()
            .find_subcommand("install")
            .unwrap();
        assert!(install.find_subcommand("server").unwrap().is_hide_set());
        let (machine, remote) = crate::lf::navigation::machine_invocation(
            &["lf", "--machine", "worker", "server", "status"].map(str::to_owned),
        )
        .unwrap()
        .unwrap();
        assert_eq!(machine, "worker");
        assert_eq!(remote, ["server", "status"]);
    }

    #[test]
    fn install_exposes_refresh_and_schedule_but_hides_transaction_commands() {
        let mut command = Cli::command();
        let installation = command.find_subcommand_mut("self").unwrap();
        assert!(installation
            .render_long_help()
            .to_string()
            .contains("install"));
        let help = installation
            .find_subcommand_mut("install")
            .unwrap()
            .render_long_help()
            .to_string();
        assert!(help.contains("schedule"));
        assert!(!help.contains("preflight"));
        assert!(matches!(
            Cli::try_parse_from(["lf", "self", "install"])
                .unwrap()
                .command,
            Some(Commands::Self_ {
                cmd: crate::lf::SelfCommand::Install {
                    dev: false,
                    preview: false,
                    stable: false,
                    cmd: None
                }
            })
        ));
        assert!(Cli::try_parse_from(["lf", "machine", "install"]).is_err());
        assert!(Cli::try_parse_from(["lf", "self", "install", "schedule"]).is_ok());
        assert!(Cli::try_parse_from(["lf", "self", "install", "status"]).is_err());
        let error = Cli::try_parse_from(["lf", "self", "install", "rollback"]).unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
        assert!(Cli::try_parse_from(["lf", "self", "install", "preflight"]).is_ok());
        assert!(matches!(
            Cli::try_parse_from(["lf", "self", "install", "--preview"])
                .unwrap()
                .command,
            Some(Commands::Self_ {
                cmd: crate::lf::SelfCommand::Install {
                    dev: false,
                    preview: true,
                    stable: false,
                    cmd: None
                }
            })
        ));
        assert!(Cli::try_parse_from(["lf", "self", "install", "--dev", "--stable"]).is_err());
        assert!(Cli::try_parse_from(["lf", "self", "install", "--main"]).is_err());
    }

    #[test]
    fn discovery_and_named_work_reads_have_distinct_owners() {
        let root = Cli::command();
        assert!(root.find_subcommand("list").is_none());
        assert!(root.find_subcommand("docs").is_none());
        assert!(Cli::try_parse_from(["lf", "--list"]).is_err());
        let waves = Cli::try_parse_from(["lf", "work", "ls", "--named", "--json"])
            .and_then(Cli::checked)
            .unwrap();
        assert!(waves.json);
        assert!(matches!(
            waves.command,
            Some(Commands::Task {
                cmd: TaskCommand::List(TaskListArgs { named: true, .. })
            })
        ));
        assert!(Cli::command().find_subcommand("wave").is_none());
        assert!(Cli::try_parse_from(["lf", "repo", "ci", "--since", "7d"]).is_ok());
        assert!(Cli::try_parse_from(["lf", "machine", "probe", "product"]).is_err());
        assert!(Cli::try_parse_from(["lf", "wt", "ci"]).is_err());
    }

    #[test]
    fn task_creation_needs_no_project_selector() {
        let task = Cli::try_parse_from([
            "lf",
            "task",
            "create",
            "--wave",
            "product",
            "--title",
            "Ship the outcome",
        ])
        .unwrap();
        assert!(
            matches!(task.command, Some(Commands::Task { cmd: TaskCommand::Create(TaskCreateArgs { wave: Some(wave), .. }) }) if wave == "product")
        );
        assert!(Cli::try_parse_from(["lf", "--project", "old", "research"]).is_err());
    }

    #[test]
    fn direct_work_selector_accepts_an_inline_question() {
        let cli = Cli::try_parse_from([
            "lf",
            "--batch",
            "--work",
            "product",
            ":",
            "Which Task matters?",
        ])
        .expect("parse bound inline prompt");

        assert_eq!(cli.work.as_deref(), Some("product"));
        assert!(matches!(
            cli.command,
            Some(Commands::Inline { prompt }) if prompt == vec!["Which Task matters?"]
        ));
    }

    #[test]
    fn ci_report_accepts_machine_wide_filters() {
        let cli = Cli::try_parse_from([
            "lf",
            "repo",
            "ci",
            "--since",
            "24h",
            "--wave",
            "infrastructure",
            "--repo",
            "loopflowstudio/loopflow",
            "--json",
        ])
        .expect("parse CI report");
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Some(Commands::Repo {
                cmd: Some(RepoCommand::Ci {
                    since,
                    wave: Some(wave),
                    repo: Some(repo),

                }),
                ..
            }) if since == "24h" && wave == "infrastructure" && repo == "loopflowstudio/loopflow"
        ));
    }

    /// A provider running across an lf upgrade keeps the Stop hook an older lf
    /// declared, so that spelling still reaches the turn-end boundary.
    #[test]
    fn a_retained_stop_hook_spelling_reaches_the_turn_end() {
        let cli = Cli::try_parse_from(["lf", "__planning-check"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Commands::ContextBlock {
                delivery: None,
                moment: loopflow_execution::context_block::ContextMoment::Stop,
                harness: None,
            })
        ));
    }

    #[test]
    fn plumbing_is_hidden_without_hidden_root_flags() {
        let root = Cli::command();
        let hidden = root
            .get_subcommands()
            .filter(|command| command.is_hide_set())
            .map(|command| command.get_name().to_string())
            .collect::<Vec<_>>();
        assert_eq!(hidden, ["__step", "graph", "holder", "__context-block"]);
        fn internal(command: &clap::Command) -> Vec<String> {
            command
                .get_subcommands()
                .flat_map(|child| {
                    let mut names = internal(child);
                    if child.get_name().starts_with("__") {
                        names.push(child.get_name().to_string());
                    }
                    names
                })
                .collect()
        }
        assert_eq!(internal(&root), ["__step", "__context-block"]);
        assert!(!root.get_arguments().any(|arg| arg.is_hide_set()));
    }

    #[test]
    fn task_checkout_accepts_worktree_options_without_starting_a_worker() {
        let cli = Cli::try_parse_from([
            "lf",
            "task",
            "checkout",
            "INF-123",
            "--name",
            "runtime-research",
            "--stack-on",
            "INF-122",
            "--directive",
            "collect both reports",
            "--design",
            "scratch/child.md",
            "--json",
        ])
        .expect("parse task checkout");
        let Some(Commands::Task {
            cmd:
                TaskCommand::Checkout {
                    issue,
                    name,
                    stack_on,
                    directive,
                    design,
                    ..
                },
        }) = cli.command
        else {
            panic!("expected task checkout command");
        };
        assert_eq!(issue.as_deref(), Some("INF-123"));
        assert_eq!(name.as_deref(), Some("runtime-research"));
        assert_eq!(stack_on.as_deref(), Some("INF-122"));
        assert_eq!(directive.as_deref(), Some("collect both reports"));
        assert_eq!(
            design.as_deref(),
            Some(std::path::Path::new("scratch/child.md"))
        );
        assert!(cli.json);
    }

    #[test]
    fn task_create_uses_wave_and_allows_piped_title_omission() {
        let cli = Cli::try_parse_from(["lf", "task", "create", "--wave", "product"])
            .expect("parse Task create with Wave");
        let Some(Commands::Task {
            cmd: TaskCommand::Create(TaskCreateArgs { wave, title, .. }),
        }) = cli.command
        else {
            panic!("expected task create command");
        };
        assert_eq!(wave.as_deref(), Some("product"));
        assert_eq!(title, None);
        assert!(Cli::try_parse_from(["lf", "task", "create"]).is_ok());
        assert!(Cli::try_parse_from(["lf", "task", "start", "old entry"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["lf", "pm", "task", "create", "--title", "old entry"])
                .unwrap()
                .command,
            Some(Commands::External(_))
        ));
        for owner in ["work", "task"] {
            let cli = Cli::try_parse_from(["lf", owner, "create", "--name", "placed"]).unwrap();
            assert!(matches!(cli.command, Some(Commands::Task {
                cmd: TaskCommand::Create(TaskCreateArgs { name: Some(name), .. })
            }) if name == "placed"));
        }
        assert!(Cli::try_parse_from(["lf", "task", "create", "--graph", "proof"]).is_err());
        assert!(
            Cli::try_parse_from(["lf", "graph", "start", "proof"]).is_ok_and(|cli| !matches!(
                cli.command,
                Some(Commands::Graph {
                    cmd: GraphCommand::List { .. } | GraphCommand::Show { .. }
                })
            ))
        );
        let cli = Cli::try_parse_from(["lf", "-b", "task", "run", "INF-123", "proof"]).unwrap();
        assert!(cli.batch);
        assert!(matches!(
            cli.command,
            Some(Commands::Task {
                cmd: TaskCommand::Run(TaskRunArgs { issue, graph: Some(graph), .. })
            }) if issue.as_deref() == Some("INF-123") && graph == "proof"
        ));
    }

    #[test]
    fn land_waits_by_default_and_accepts_no_wait() {
        for (args, expected) in [
            (vec!["lf", "ws", "land"], false),
            (vec!["lf", "ws", "land", "--no-wait"], true),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert!(matches!(
                cli.command,
                Some(Commands::Ws { cmd: WsCommand::Land { no_wait, .. } }) if no_wait == expected
            ));
        }
        for args in [
            vec!["lf", "ws", "land", "--wait-and-fix"],
            vec!["lf", "ws", "land", "--local"],
            vec!["lf", "ws", "publish", "--draft"],
            vec!["lf", "repo", "people"],
        ] {
            assert_eq!(Cli::try_parse_from(args).unwrap_err().exit_code(), 2);
        }
    }

    #[test]
    fn bare_verbs_normalize_to_their_noun_spelling() {
        for (bare, nested) in [
            (
                vec!["lf", "attend", "LOO-42"],
                vec!["lf", "work", "attend", "LOO-42"],
            ),
            (
                vec!["lf", "unattend", "LOO-42"],
                vec!["lf", "work", "unattend", "LOO-42"],
            ),
            (vec!["lf", "land"], vec!["lf", "ws", "land"]),
            (
                vec!["lf", "abandon", "LOO-42"],
                vec!["lf", "work", "abandon", "LOO-42"],
            ),
            (
                vec!["lf", "complete", "LOO-42"],
                vec!["lf", "work", "complete", "LOO-42"],
            ),
            (vec!["lf", "commit"], vec!["lf", "ws", "commit"]),
            (vec!["lf", "sync"], vec!["lf", "ws", "sync"]),
            (vec!["lf", "publish"], vec!["lf", "ws", "publish"]),
            (vec!["lf", "submit"], vec!["lf", "ws", "submit"]),
            (vec!["lf", "resume"], vec!["lf", "session", "resume"]),
            (vec!["lf", "restart"], vec!["lf", "session", "restart"]),
            (vec!["lf", "ready"], vec!["lf", "machine", "ready"]),
            (
                vec!["lf", "answer", "run_1@2", "continue"],
                vec!["lf", "run", "answer", "run_1@2", "continue"],
            ),
        ] {
            let bare =
                navigation::normalize_args(bare.into_iter().map(String::from).collect()).unwrap();
            assert_eq!(bare, nested);
        }
    }

    #[test]
    fn run_resume_accepts_the_same_work_and_flags_as_run() {
        for verb in [vec!["lf", "run"], vec!["lf", "run", "start"]] {
            let cli = Cli::try_parse_from(verb.into_iter().chain(["LOO-42", "--json"]))
                .unwrap()
                .checked()
                .unwrap();
            assert!(matches!(
                cli.command,
                Some(Commands::Task {
                    cmd: TaskCommand::Run(TaskRunArgs { issue: Some(issue) , .. })
                }) if issue == "LOO-42"
            ));
        }
    }

    #[test]
    fn task_run_open_is_optional_and_has_no_start_alias() {
        for (args, expected) in [
            (vec!["lf", "task", "run", "LOO-42"], false),
            (vec!["lf", "task", "run", "LOO-42", "--open"], true),
            (
                vec!["lf", "--work", "LOO-42", "task", "run", "--open"],
                true,
            ),
            (vec!["lf", "task", "run", "--open"], true),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert!(matches!(cli.command, Some(Commands::Task {
                cmd: TaskCommand::Run(TaskRunArgs { open, .. })
            }) if open == expected));
        }
        assert!(Cli::try_parse_from(["lf", "task", "start", "LOO-42"]).is_err());
    }

    #[test]
    fn task_run_takes_a_step_and_completion_is_its_own_command() {
        let cli =
            Cli::try_parse_from(["lf", "task", "run", "LOO-42", "--from", "implement"]).unwrap();
        assert!(matches!(cli.command,
            Some(Commands::Task { cmd: TaskCommand::Run(TaskRunArgs { issue, graph: None, from, .. }) })
                if issue.as_deref() == Some("LOO-42") && from.as_deref() == Some("implement")));
        assert!(Cli::try_parse_from(["lf", "task", "workflow", "move", "LOO-42", "end"]).is_err());
        let cli =
            Cli::try_parse_from(["lf", "task", "complete", "LOO-42", "--reason", "Delivered"])
                .unwrap();
        assert!(matches!(cli.command,
            Some(Commands::Task { cmd: TaskCommand::Complete { issue, reason, .. } })
                if issue == "LOO-42" && reason.as_deref() == Some("Delivered")));
        assert!(Cli::try_parse_from([
            "lf",
            "task",
            "complete",
            "LOO-42",
            "--summary",
            "Delivered"
        ])
        .is_err());
        assert!(matches!(
            Cli::try_parse_from(["lf", "pm", "task", "done", "--id", "LOO-42"])
                .unwrap()
                .command,
            Some(Commands::External(_))
        ));
    }

    #[test]
    fn task_interrupt_authors_no_direction() {
        let cli = Cli::try_parse_from(["lf", "task", "interrupt", "INF-123"])
            .expect("parse task interrupt");
        let Some(Commands::Task {
            cmd: TaskCommand::Interrupt { issue },
        }) = cli.command
        else {
            panic!("expected task interrupt command");
        };
        assert_eq!(issue, "INF-123");
        assert!(!cli.json);
        assert!(Cli::try_parse_from([
            "lf",
            "task",
            "interrupt",
            "INF-123",
            "--message",
            "take the smaller approach",
        ])
        .is_err());
    }

    #[test]
    fn open_target_is_a_session_or_work() {
        let session = "session_852fd804b7fb4dd4bd94c74474b01c9f";
        let cli = Cli::try_parse_from(["lf", "open", session, "--machine", "m1"])
            .unwrap()
            .checked()
            .unwrap();
        let Some(Commands::Open(open)) = cli.command else {
            panic!("expected open");
        };
        assert_eq!(open.selection.session.as_deref(), Some(session));
        assert!(open.selection.url.is_none());
        let cli = Cli::try_parse_from(["lf", "open", "LOO-12"])
            .unwrap()
            .checked()
            .unwrap();
        assert_eq!(cli.work.as_deref(), Some("LOO-12"));
    }

    #[test]
    fn steer_takes_a_message() {
        let steer = Cli::try_parse_from(["lf", "steer", "INF-123", "take the smaller approach"])
            .expect("parse steer");
        let Some(Commands::Steer {
            target,
            message,
            after_turn,
        }) = steer.command
        else {
            panic!("expected steer command");
        };
        assert_eq!(target.as_deref(), Some("INF-123"));
        assert_eq!(message, "take the smaller approach");
        assert!(!after_turn);
        assert!(Cli::try_parse_from(["lf", "steer"]).is_err());
        assert!(Cli::try_parse_from(["lf", "task", "report", "INF-123", "landed"]).is_err());
        assert!(Cli::try_parse_from(["lf", "task", "comment", "INF-123", "landed"]).is_err());
        assert!(
            Cli::try_parse_from(["lf", "task", "update", "INF-123", "--notes", "revised"]).is_ok()
        );
        for removed in ["update", "comments"] {
            assert!(matches!(
                Cli::try_parse_from(["lf", "pm", "task", removed, "--id", "INF-123"])
                    .unwrap()
                    .command,
                Some(Commands::External(_))
            ));
        }
        assert!(!steer.json);

        for removed in ["acknowledge", "decide", "request-decision"] {
            assert!(
                Cli::try_parse_from(["lf", "task", removed, "INF-123"]).is_err(),
                "{removed} must not remain as a compatibility command"
            );
        }
    }

    #[test]
    fn navigation_belongs_to_graph_decisions() {
        for args in [
            vec!["lf", "task", "run", "LOO-1", "--session", "review"],
            vec!["lf", "session", "advance", "review", "approved"],
            vec!["lf", "session", "iterate", "review", "revise"],
        ] {
            assert!(Cli::try_parse_from(args).is_err());
        }
        assert!(Cli::try_parse_from(["lf", "session", "complete", "review"]).is_err());
    }

    #[test]
    fn session_work_flags_normalize_before_machine_routing() {
        let cli = Cli::try_parse_from(["lf", "session", "resume", "session-id"])
            .unwrap()
            .checked()
            .unwrap();
        assert!(matches!(
            cli.command,
            Some(Commands::Session {
                cmd: SessionCommand::Resume { id: Some(id), .. }
            }) if id == "session-id"
        ));
        for command in ["resume", "restart"] {
            for value in ["LOO-1", "infra"] {
                let flag = "--work";
                for argv in [
                    vec!["lf", flag, value, "session", command, "--prepare"],
                    vec!["lf", "session", command, flag, value, "--prepare"],
                ] {
                    let cli = Cli::try_parse_from(argv).unwrap().checked().unwrap();
                    assert_eq!(cli.work.as_deref(), Some(value));
                    assert!(!cli.may_launch_agent());
                }
            }
        }
        // Auto on, and the Graph run `lf task run -a` starts, carry the
        // run's agent to the steps they start.
        let checked = |argv: &[&str]| Cli::try_parse_from(argv).unwrap().checked().unwrap();
        for tail in [&["task", "auto", "on"][..], &["graph", "run"]] {
            let argv = [
                &["lf", "--agent", "claude:opus", "--work", "LOO-1"][..],
                tail,
            ]
            .concat();
            assert!(checked(&argv).may_launch_agent(), "{argv:?}");
        }
        assert!(!checked(&["lf", "--work", "LOO-1", "task", "auto", "off"]).may_launch_agent());
        // `lf task auto on ISSUE` selects its Task as `--work` does.
        let on = checked(&[
            "lf", "task", "auto", "on", "LOO-1", "--graph", "code", "--reason", "go", "--json",
        ]);
        assert!(on.json);
        assert_eq!(on.task.as_deref(), Some("LOO-1"));
        assert!(matches!(
            &on.command,
            Some(Commands::Task { cmd: TaskCommand::Auto { cmd: AutoCommand::On {
                issue: None, graph: Some(graph), reason: Some(reason)
            } } }) if reason == "go" && graph == "code"
        ));
        // `lf ship` is no command of its own: it would name a skill.
        assert!(matches!(
            Cli::try_parse_from(["lf", "ship", "LOO-1"])
                .unwrap()
                .command,
            Some(Commands::External(_))
        ));
        // A graph is taken up as auto goes on; off takes none.
        assert!(Cli::try_parse_from(["lf", "task", "auto", "off", "--graph", "code"]).is_err());
        // A Session id beside its Work selects the Session; Task and Wave
        // together stay one selection too many.
        for argv in [
            vec!["lf", "--work", "LOO-1", "session", "resume", "session-id"],
            vec!["lf", "session", "resume", "session-id", "--work", "infra"],
        ] {
            let cli = checked(&argv);
            let Some(Commands::Session {
                cmd: SessionCommand::Resume { id, connection, .. },
            }) = &cli.command
            else {
                panic!("not a resume");
            };
            assert!(matches!(
                connection.target(&cli, id.as_deref()).unwrap(),
                loopflow_execution::ops::session::SessionTarget::Session("session-id")
            ));
        }
        assert!(Cli::try_parse_from([
            "lf", "--work", "infra", "session", "resume", "--work", "LOO-1",
        ])
        .and_then(Cli::checked)
        .is_err());
    }

    #[test]
    fn cli_rejects_review_handshake_and_preserves_native_open() {
        assert!(Cli::try_parse_from(["lf", "session", "ask", "Help"]).is_err());
        for args in [
            vec!["lf", "session", "ready", "Ready for review"],
            vec!["lf", "session", "complete", "review"],
            vec!["lf", "session", "advance", "review"],
            vec!["lf", "session", "iterate", "review"],
        ] {
            assert!(Cli::try_parse_from(args).is_err());
        }

        let open = Cli::try_parse_from(["lf", "session", "resume", "run_123", "--fork"])
            .expect("parse forked open");
        assert!(!open.json);
        assert!(matches!(
            open.command,
            Some(Commands::Session {
                cmd: SessionCommand::Resume {
                    id,
                    fork: true,
                    ..
                }
            }) if id.as_deref() == Some("run_123")
        ));
        for removed in [
            vec!["lf", "session", "connect", "run_123"],
            vec!["lf", "session", "resume", "run_123", "--takeover"],
            vec!["lf", "session", "resume", "run_123", "--try"],
            vec!["lf", "session", "resume", "--fresh"],
            vec!["lf", "session", "resume", "--all"],
        ] {
            assert!(Cli::try_parse_from(removed.clone()).is_err(), "{removed:?}");
        }

        let rename = Cli::try_parse_from([
            "lf",
            "session",
            "rename",
            "run_123",
            "Release",
            "notes",
            "--suggest",
        ])
        .expect("parse Session rename");
        assert!(matches!(
            rename.command,
            Some(Commands::Session {
                cmd: SessionCommand::Rename { id, name, suggest: true }
            }) if id == "run_123" && name == ["Release", "notes"]
        ));
        assert!(Cli::try_parse_from(["lf", "session", "rename", "run_123"]).is_err());
    }

    #[test]
    fn retired_loop_and_stack_surfaces_are_not_first_class_commands() {
        let loop_cli = Cli::try_parse_from(["lf", "loop", "infrastructure"])
            .expect("unknown names remain eligible for skill discovery");
        assert!(matches!(loop_cli.command, Some(Commands::External(_))));
        assert!(Cli::try_parse_from(["lf", "wt", "create", "child", "--child"]).is_err());
        assert!(Cli::try_parse_from(["lf", "wt", "up"]).is_err());
        assert!(Cli::try_parse_from(["lf", "wt", "down"]).is_err());
    }

    #[test]
    fn sync_manual_recovery_modes_are_explicit_and_exclusive() {
        let manual = Cli::try_parse_from(["lf", "ws", "sync", "--manual", "origin/main"])
            .expect("parse manual sync");
        assert!(matches!(
            manual.command,
            Some(Commands::Ws { cmd: WsCommand::Sync(SyncArgs {
                manual: true,
                continue_sync: false,
                abort: false,
                onto: Some(ref onto),
                ..
            }) }) if onto == "origin/main"
        ));

        assert!(Cli::try_parse_from(["lf", "ws", "sync", "--continue", "--abort"]).is_err());
        assert!(Cli::try_parse_from(["lf", "ws", "sync", "--plan", "--manual"]).is_err());
    }

    #[test]
    fn radio_is_not_a_first_class_command() {
        assert!(Cli::command().find_subcommand("radio").is_none());
        assert!(matches!(
            Cli::try_parse_from(["lf", "radio", "pub", "status"])
                .expect("unknown names remain eligible for skill discovery")
                .command,
            Some(Commands::External(parts)) if parts[0] == "radio"
        ));
    }

    #[test]
    fn evidence_receipt_command_is_absent() {
        assert!(Cli::command().find_subcommand("receipt").is_none());
        let cli = Cli::try_parse_from(["lf", "receipt", "show", "chat_turn:turn-3"])
            .expect("unknown names remain eligible for skill discovery");
        assert!(matches!(cli.command, Some(Commands::External(_))));
    }
}
