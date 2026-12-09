use anyhow::Context;
use clap::Subcommand;

use crate::lf::commands::session_history::SessionView;
use loopflow_execution::store::{open_store, storage_config_from_env};

/// `session.usage`: provider-authored usage from recorded Session inputs.
#[derive(Debug, clap::Args)]
pub struct UsageArgs {
    /// A Session ID, provider conversation ID, or Work; defaults to the current scope
    #[arg(value_name = "TARGET", conflicts_with_all = ["project", "parent", "binds"])]
    pub target: Option<String>,
    /// The Session `TARGET` named, filled in when the command is parsed
    #[arg(skip)]
    pub session: Option<String>,
    /// The Work `TARGET` or a global scope flag named, filled in when the command is parsed
    #[arg(skip)]
    pub work: Option<String>,
    /// Observation window, in days (zero means all time)
    #[arg(long, default_value_t = 30)]
    pub days: u32,
    /// Report context cost and turn time by week since 2026-09-30
    #[arg(long, conflicts_with_all = ["days", "parent"])]
    pub weekly: bool,
    /// Compare Task and Wave usage under prospective and post-hoc bind attribution
    #[arg(long, conflicts_with_all = ["days", "parent", "weekly", "context", "project"])]
    pub binds: bool,
    /// Inputs issued by this Session or retained capture
    #[arg(long, conflicts_with = "project")]
    pub parent: Option<String>,
    #[arg(long, hide = true)]
    pub project: Option<String>,
    /// Break each step's submitted input down by source, flagged against budgets
    #[arg(long)]
    pub context: bool,
}

#[derive(Debug, Subcommand)]
pub enum HistoryCommand {
    /// Find text in the conversations of recent Sessions
    Search {
        text: String,
        /// Relative window (7d, 24h, 30m) or RFC3339 start
        #[arg(long, default_value = "7d")]
        since: String,
        /// Search Sessions on this Work and its descendants
        #[arg(long, aliases = ["wave", "task"], conflicts_with = "project")]
        work: Option<String>,
        /// Scope to a linked Project by slug
        #[arg(long, hide = true)]
        project: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Launch a new execution from a captured provider request, while this Machine retains its capture
    #[command(hide = true)]
    Replay {
        /// Captured input identity or an unambiguous displayed prefix
        run: String,
    },
    /// Export Session history, transcripts, usage and captures as JSON lines
    #[command(hide = true)]
    Export {
        /// Resume at the checkpoint from an earlier export
        #[arg(long)]
        after: Option<String>,
        /// Relative window (7d, 24h, 30m) or RFC3339 start
        #[arg(long)]
        since: String,
    },
}

impl HistoryCommand {
    /// Whether this command changes state, and so writes a journal trace.
    pub fn changes_work(&self) -> bool {
        match self {
            Self::Search { .. } | Self::Export { .. } => false,
            Self::Replay { .. } => true,
        }
    }
}

fn export(since: &str, after: Option<&str>) -> anyhow::Result<()> {
    let since = loopflow_execution::output::parse_since(since, time::OffsetDateTime::now_utc())?;
    let store = loopflow_execution::runtime::block_on(open_store(&storage_config_from_env()?))?;
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    loopflow_execution::machine_records::export(
        &store.sqlite,
        &loopflow_execution::store::lf_home_dir(),
        since.unix_timestamp(),
        after.map(serde_json::from_str).transpose()?,
        std::env::var_os(loopflow_execution::machine_records::CHECKOUT_SCRATCH_ENV).is_some(),
        &mut out,
    )?;
    std::io::Write::flush(&mut out)?;
    Ok(())
}

/// `lf usage`.
pub fn usage(args: &UsageArgs, work: Option<&str>, json: bool) -> anyhow::Result<()> {
    let work = args.work.as_deref().or(work);
    let filter = super::WorkFilter {
        work,
        current_repository: args.parent.is_none(),
        project: args.project.as_deref(),
        ..Default::default()
    };
    if let Some(session) = &args.session {
        return super::usage::session(session, json);
    }
    if args.binds {
        return super::bind_attribution::run(json);
    }
    if args.weekly {
        return super::context_cost::run(json, filter);
    }
    if let (Some(work), false, false) = (work, json, args.context) {
        println!("SPEND (all Machines)");
        super::work::print_spend(&std::env::current_dir()?, work)?;
        println!();
    }
    super::usage::run(
        args.context,
        json,
        args.days,
        filter,
        args.parent.as_deref(),
    )
}

pub fn run(command: &HistoryCommand, json: bool) -> anyhow::Result<()> {
    match command {
        HistoryCommand::Replay { run } => super::replay::run(run),
        HistoryCommand::Export { since, after } => export(since, after.as_deref()),
        HistoryCommand::Search {
            text,
            since,
            work,
            project,
            limit,
        } => super::history_transcript::search(
            text,
            since,
            super::WorkFilter {
                work: work.as_deref(),
                project: project.as_deref(),
                current_repository: work.is_some(),
                ..Default::default()
            },
            *limit,
            json,
        ),
    }
}

/// `lf session show <ID>` with a view flag: one Session's recorded history.
pub fn show_view(id: &str, json: bool, views: &ShowViews) -> anyhow::Result<()> {
    let view = [
        (views.final_answer, SessionView::Final),
        (views.context, SessionView::Context),
        (views.instructions, SessionView::Instructions),
        (views.transcript, SessionView::Transcript),
    ]
    .into_iter()
    .find_map(|(asked, view)| asked.then_some(view))
    .unwrap_or(SessionView::Summary);
    show(id, json, views.input.as_deref(), view)
}

/// The history views `lf session show` can print instead of the Session card.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct ShowViews {
    /// Print the recorded history: turns and inputs
    #[arg(long)]
    pub history: bool,
    /// Print the Session's turns and observed receipts: start, usage, completion
    #[arg(long, conflicts_with_all = ["history", "final_answer", "input", "context", "instructions", "transcript"])]
    pub receipts: bool,
    /// With --receipts: continue after an observed event sequence
    #[arg(long, default_value_t = 0, requires = "receipts")]
    pub after: i64,
    /// With --receipts: maximum receipts
    #[arg(long, default_value_t = 50, requires = "receipts")]
    pub limit: usize,
    /// Print a Session's last recorded provider conclusion
    #[arg(long = "final")]
    pub final_answer: bool,
    /// Inspect an exact retained input belonging to this Session
    #[arg(long)]
    pub input: Option<String>,
    /// Print only what the step's submitted input was made of, by source
    #[arg(long, conflicts_with_all = ["final_answer", "instructions"])]
    pub context: bool,
    /// Explain recorded instruction inclusion and omission
    #[arg(long, conflicts_with_all = ["final_answer", "context"])]
    pub instructions: bool,
    /// Print only the Session's conversation, as its providers kept it
    #[arg(long, conflicts_with_all = ["final_answer", "context", "instructions", "input"])]
    pub transcript: bool,
}

impl ShowViews {
    /// Whether any flag asks for recorded history rather than the card.
    pub fn any(&self) -> bool {
        self.history
            || self.receipts
            || self.final_answer
            || self.input.is_some()
            || self.context
            || self.instructions
            || self.transcript
    }
}

fn show(id: &str, json: bool, input: Option<&str>, view: SessionView) -> anyhow::Result<()> {
    print!("{}", render(id, json, input, view)?);
    Ok(())
}

pub(crate) fn render(
    id: &str,
    json: bool,
    input: Option<&str>,
    view: SessionView,
) -> anyhow::Result<String> {
    let store = loopflow_execution::runtime::block_on(open_store(&storage_config_from_env()?))?;
    if loopflow_execution::runtime::block_on(store.session(id))?.is_some() {
        if let Some(input) = input {
            let captured =
                loopflow_execution::store::sessions::input_history(&store.sqlite, input)?;
            anyhow::ensure!(
                captured.session_id == id,
                "Input does not belong to Session {id}"
            );
        }
        return super::session_history::render(input.unwrap_or(id), view, json);
    }
    let copied = loopflow_execution::store::machines::copied_history(&store.sqlite, id)?
        .with_context(|| format!("Session {id} was not found"))?;
    let origin = copied.session.origin_name();
    match (view, input) {
        (SessionView::Final, _) => anyhow::bail!(
            "The copy of {id} from {origin} keeps no final answer here; `--transcript` shows how it ended"
        ),
        (SessionView::Transcript, _) => {
            super::history_transcript::copied(&store.sqlite, &copied, json)
        }
        (SessionView::Summary, None) if json => {
            Ok(format!("{}\n", serde_json::to_string(&copied)?))
        }
        (SessionView::Summary, None) => Ok(format!(
            "{}\n",
            loopflow_execution::machine_records::render(
                &copied,
                &loopflow_execution::store::lf_home_dir()
            )
        )),
        // An input's own views read its copied capture.
        (SessionView::Summary | SessionView::Context | SessionView::Instructions, input) => {
            let mut captures = copied
                .events
                .iter()
                .filter_map(|event| event.artifact_key.as_deref())
                .filter(|key| input.is_none_or(|input| key.starts_with(input)));
            let key = captures.next_back().with_context(|| match input {
                Some(_) => format!("Input does not belong to Session {id}"),
                None => format!("The copy of {id} from {origin} recorded no input"),
            })?;
            super::session_history::render(key, view, json)
        }
    }
}
