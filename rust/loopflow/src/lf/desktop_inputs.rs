//! Desktop command parsing, converted into the shared operation's inputs.
use clap::Args;

/// Private Desktop shell inputs; the server routes them to the Task's Machine.
#[derive(Args, Debug)]
pub struct ShellArgs {
    #[arg(required_unless_present = "workspace", conflicts_with = "workspace")]
    pub issue: Option<String>,
    /// Target one exact checkout, including an unbound Workspace.
    #[arg(long, conflicts_with = "started_on")]
    pub workspace: Option<loopflow_model::id::WorkspaceId>,
    #[arg(long, requires = "workspace")]
    pub machine: Option<loopflow_model::durable::MachineId>,
    #[arg(long)]
    pub id: String,
    /// Create once; retrying the identity never replays startup.
    #[arg(long, conflicts_with = "close")]
    pub create: bool,
    #[arg(long)]
    pub close: bool,
    /// The Machine that started the shell, which keeps it after the Task moves.
    #[arg(long, requires = "close", value_name = "MACHINE_ID")]
    pub started_on: Option<loopflow_model::durable::MachineId>,
    /// Desktop startup script and relative UTF-8 resources, only for creation.
    #[arg(long, requires = "create")]
    pub bootstrap: Option<String>,
    #[arg(last = true)]
    pub command: Vec<String>,
}
