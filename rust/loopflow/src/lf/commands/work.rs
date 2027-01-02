//! Commands that operate on Work planning independently of checkout and Graph state.
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::Path;

use anyhow::{ensure, Context, Result};
use loopflow_execution::command::CommandIo;
use loopflow_execution::ops::{planning_sync, tracker, work};
use loopflow_execution::repository::{discover, location};
use loopflow_execution::runtime::block_on;
use loopflow_execution::set_aside::describe_machines;
use loopflow_execution::store::{read_existing_registry, Store};
use loopflow_model::contract::{
    Checkpoint, FleetState, FollowUp, LandedRow, SetAside, Work, WorkDetail, WorkExecution,
};
use loopflow_model::id::WorkId;
use loopflow_model::plan::PlanField;
use loopflow_storage::planning_sync::TrackerKind;
use loopflow_storage::sqlite::work_tree::{WorkAccess, WorkLink, WorkRow};
use loopflow_storage::sqlite::SqliteStore;
use serde_json::json;

/// `directory` scopes a selector; an ID needs none.
fn read_saved<T>(
    directory: Option<&Path>,
    address: &str,
    read: impl FnOnce(Option<&Path>, Option<&Path>, &str) -> Result<Option<T>>,
) -> Result<T> {
    let repo = directory
        .map(loopflow_execution::repository::containing)
        .transpose()?
        .flatten();
    let checkout =
        directory.and_then(|directory| loopflow_execution::git::worktree_root(directory).ok());
    read(
        repo.as_ref().map(|repo| repo.as_path()),
        checkout.as_deref(),
        address,
    )?
    .ok_or_else(|| not_found(address))
}

pub fn not_found(address: &str) -> anyhow::Error {
    loopflow_execution::engine::Error::new(
        loopflow_execution::engine::ErrorCode::NotFound,
        format!("Work {address:?} was not found"),
    )
    .with(json!({ "work": address }))
    .into()
}

pub(super) fn detail(directory: Option<&Path>, address: &str) -> Result<WorkDetail> {
    read_saved(directory, address, work::detail)
}

/// Prefer a short name or tracker key. Only Task IDs resolve by hex prefix.
fn work_label(work: &Work) -> String {
    work.short_name
        .as_deref()
        .or_else(|| work.tracker.as_ref()?.identifier.as_deref())
        .or_else(|| work.is_repository().then_some(work.id.as_str()))
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let id = work.id.as_str();
            let id = id.split_once('_').map_or(id, |(_, rest)| rest);
            id.chars().take(6).collect()
        })
}

pub(super) fn name(directory: &Path, address: &str) -> Result<String> {
    Ok(work_label(&detail(Some(directory), address)?.work))
}

pub(super) fn review(
    directory: Option<&Path>,
    address: &str,
    limit: Option<u32>,
    after: Option<&WorkId>,
) -> Result<loopflow_model::contract::WorkReview> {
    read_saved(directory, address, |repo, checkout, address| {
        work::review(repo, checkout, address, limit, after)
    })
}

pub(super) fn review_page(
    directory: Option<&Path>,
    address: &str,
    path: &str,
) -> Result<loopflow_model::contract::RetainedReviewPage> {
    work::review_page(read_saved(directory, address, work::select)?, path)
}

pub(super) fn review_pr(
    directory: Option<&Path>,
    address: &str,
) -> Result<loopflow_model::contract::LandedPr> {
    read_saved(directory, address, work::review_pr)
}

pub fn show_review(
    directory: &Path,
    address: &str,
    page: Option<&str>,
    pr: bool,
    limit: Option<u32>,
    after: Option<&WorkId>,
    json: bool,
) -> Result<()> {
    if let Some(path) = page {
        let page = review_page(Some(directory), address, path)?;
        if json {
            println!("{}", serde_json::to_string(&page)?);
        } else {
            print!("{}", page.html);
        }
        return Ok(());
    }
    if pr {
        use loopflow_model::contract::PrBody;
        let pr = review_pr(Some(directory), address)?;
        if json {
            println!("{}", serde_json::to_string(&pr)?);
            return Ok(());
        }
        println!("{}", pr.title);
        if let Some(commit) = pr.merge_commit {
            println!("Merge commit · {commit}");
        }
        if let Some(at) = pr.merged_at {
            println!("Merged at · {}", at.0);
        }
        match pr.body {
            PrBody::Available { text } => println!("{text}"),
            PrBody::Empty => println!("No PR body"),
            PrBody::Unavailable { reason } => println!("PR body unavailable · {reason}"),
        }
        return Ok(());
    }
    let review = review(Some(directory), address, limit, after)?;
    if json {
        println!("{}", serde_json::to_string(&review)?);
        return Ok(());
    }
    println!("Review pages ({})", review.pages.len());
    for page in &review.pages {
        println!(
            "  {} · {} · {}",
            page_label(page.title.as_deref(), &page.path),
            page.work_title,
            page.workspace_branch
        );
    }
    let (open, landed) = review
        .landed
        .split_at(review.landed.partition_point(|row| row.open));
    if !open.is_empty() {
        println!("Open merged ({})", open.len());
        print_landings(open, &review.follow_ups);
    }
    println!("Landed ({})", landed.len());
    print_landings(landed, &review.follow_ups);
    if let Some(next) = review.landed_next {
        println!("Show earlier with --after {next}");
    }
    Ok(())
}

fn page_label(title: Option<&str>, path: &str) -> String {
    match title {
        Some(title) => format!("{title} · {path}"),
        None => path.to_owned(),
    }
}

fn print_landings(rows: &[LandedRow], follow_ups: &[FollowUp]) {
    for row in rows {
        if row.open {
            println!(
                "  #{} {} · {} · {}",
                row.number, row.title, row.url, row.work_id
            );
        } else {
            println!("  #{} {} · {}", row.number, row.title, row.url);
        }
        for page in &row.pages {
            println!(
                "    Page · {}",
                page_label(page.title.as_deref(), &page.path)
            );
        }
        for link in follow_ups.iter().filter(|link| link.follows == row.work_id) {
            let kind = match link.kind {
                loopflow_model::contract::FollowUpKind::Revert => "Revert",
                _ => "Follow-up",
            };
            println!("    {kind} · {} · {}", link.title, link.work_id);
        }
    }
}

pub(super) fn execution_line(state: &WorkExecution) -> Cow<'_, str> {
    match &state.agent {
        Some(agent) => Cow::Owned(format!("{} · {}", state.sentence, agent.label)),
        None => Cow::Borrowed(&state.sentence),
    }
}

pub(super) fn print_checkpoint(
    checkpoint: &Checkpoint,
    work: &WorkId,
    here: Option<&SqliteStore>,
    checkout: Option<&Path>,
) -> Result<()> {
    if let Some(page) = checkpoint
        .page_path
        .as_deref()
        .filter(|p| !p.contains(char::is_control))
    {
        println!("    page: {page}");
        if let Some(lines) = checkout.and_then(|root| review_controls(work, root, page)) {
            println!("    Open review controls — pass chosen lines with `--reason - <<'EOF'` on `lf run`:\n      {lines}");
        }
    }
    let generation = checkpoint.generation;
    let stop = if let Some(store) = here {
        store.reply_command(work, &checkpoint.run_step_id, generation)?
    } else {
        // A Run id routes to another Machine without a saved label here.
        format!("lf run {}@{generation}", checkpoint.run_id)
    };
    for option in &checkpoint.options {
        let decision = if option.value == "continue" {
            String::new()
        } else {
            format!(" --decision {}", option.value)
        };
        println!("    {stop}{decision}");
    }
    Ok(())
}

pub(super) fn review_controls(work: &WorkId, checkout: &Path, page: &str) -> Option<String> {
    let lines =
        loopflow_execution::ops::review_evidence::open_reply_lines(work, checkout, Path::new(page));
    (!lines.is_empty()).then(|| lines.join("\n      "))
}

pub fn show(directory: &Path, address: &str, json: bool, subscribe: bool) -> Result<()> {
    if subscribe {
        return subscribe_detail(
            Some(directory.to_owned()),
            address.to_owned(),
            loopflow_execution::read_stream::Transport::Stdio,
        )
        .map(drop);
    }
    let detail = detail(Some(directory), address)?;
    if json {
        println!(
            "{}",
            loopflow_execution::read_stream::selected_answer(&detail)?
        );
        return Ok(());
    }
    let personal = !detail.lineage.iter().any(|work| work.is_repository());
    if personal {
        println!("{}", detail.work.title);
    } else {
        println!("{} · {}", work_label(&detail.work), detail.work.title);
    }
    if !detail.brief.is_empty() && detail.brief.trim() != detail.work.title.trim() {
        println!("{}", detail.brief);
    }
    if personal {
        return Ok(());
    }
    let auto = work::local_auto(&detail.work.id)?
        .map(|auto| super::task_row::auto_phrase(&auto))
        .unwrap_or_default();
    if let Some(state) = detail.execution {
        let completion = state.completion.as_ref();
        if completion.is_some_and(|queued| queued.sentence == state.sentence) {
            println!("  completion: {}{auto}", state.sentence);
        } else {
            println!("{}{auto}", execution_line(&state));
            if let Some(queued) = completion {
                println!("  completion: {}", queued.sentence);
            }
        }
        if let Some(run) = state.primary_run {
            println!("  Run {}", run.id);
        }
        for workspace in &state.workspaces {
            println!("  Workspace {} · {}", workspace.branch, workspace.path);
            if let Some(retirement) = &workspace.retirement {
                if retirement.sentence != state.sentence {
                    println!("  {}", retirement.sentence);
                }
            }
            if let Some(landing) = &workspace.landing {
                if !landing.state.is_terminal() && !state.sentence.contains(&landing.sentence) {
                    println!("  {}", landing.sentence);
                }
            }
            if let Some(pr) = &workspace.pull_request {
                if let (Some(number), Some(url)) = (pr.number, &pr.url) {
                    println!("  PR #{number} · {} · {url}", pr.phase.as_str());
                }
            }
        }
        if !state.checkpoints.is_empty() {
            let store = read_existing_registry()?
                .context("Work registry unavailable")?
                .sqlite;
            let work = &state.work_id;
            for checkpoint in &state.checkpoints {
                println!("  Waiting checkpoint · {}", checkpoint.question);
                let checkout = state
                    .workspaces
                    .iter()
                    .find(|ws| ws.primary_run_id.as_ref() == Some(&checkpoint.run_id))
                    .map(|ws| Path::new(&ws.path));
                print_checkpoint(checkpoint, work, Some(&store), checkout)?;
            }
        }
        for session in state.sessions {
            println!("  Session {} · {}", session.id, session.title);
        }
    } else if let Some(machine) = detail
        .work
        .owner
        .as_ref()
        .and_then(|owner| owner.machine_id.as_ref())
        .map(work::remote_owner)
        .transpose()?
        .flatten()
    {
        let id = &detail.work.id;
        println!(
            "Runs on {machine} (execution unobserved here; run lf --machine {machine} work show {id}){auto}"
        );
    } else {
        println!("No live execution recorded here.{auto}");
    }
    Ok(())
}

pub(crate) fn subscribe_tree(
    root: Option<WorkId>,
    depth: Option<u32>,
    include_ended: bool,
    transport: loopflow_execution::read_stream::Transport,
) -> Result<Option<loopflow_execution::read_stream::Subscription>> {
    use loopflow_execution::read_stream::{start, Watch};
    start(
        Watch::Planning,
        (root, depth, include_ended),
        |store, (root, depth, include_ended)| async move {
            work::tree_in(
                store.as_deref().map(|store| &store.sqlite),
                root.as_ref(),
                depth,
                include_ended,
            )
        },
        transport,
    )
}

pub(crate) fn subscribe_detail(
    directory: Option<std::path::PathBuf>,
    work: String,
    transport: loopflow_execution::read_stream::Transport,
) -> Result<Option<loopflow_execution::read_stream::Subscription>> {
    #[derive(Clone, serde::Deserialize)]
    struct Args {
        work: String,
    }
    use loopflow_execution::read_stream::{start, Watch};
    start(
        Watch::State,
        Args { work },
        move |_, args| {
            let directory = directory.clone();
            async move { detail(directory.as_deref(), &args.work) }
        },
        transport,
    )
}

/// Default closed Work page size, also used by the released Desktop reader.
pub const CLOSED_TASK_PAGE: usize = 50;

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct InventoryFilters {
    query: Option<String>,
    #[serde(alias = "wave")]
    work: Option<String>,
    project: Option<String>,
    state: Option<String>,
    named: Option<bool>,
    pinned: Option<bool>,
    depth: Option<u32>,
}

impl InventoryFilters {
    fn as_query(&self) -> loopflow_storage::sqlite::work_tree::WorkListQuery<'_> {
        loopflow_storage::sqlite::work_tree::WorkListQuery {
            scope: self.work.as_deref(),
            text: self.query.as_deref(),
            project: self.project.as_deref(),
            state: self.state.as_deref(),
            named: self.named.unwrap_or(false),
            pinned: self.pinned.unwrap_or(false),
            depth: self.depth,
            ..Default::default()
        }
    }
}

#[derive(serde::Serialize)]
struct InventoryItem {
    task: super::task_row::TaskRow,
    execution: Option<WorkExecution>,
    lifecycle: Option<&'static str>,
    section: loopflow_storage::execution::TaskSection,
    owner: Option<loopflow_model::durable::TaskOwner>,
    runs_on: Option<loopflow_model::durable::TaskRunsOn>,
    pr: Option<loopflow_model::plan::PublishedPullRequest>,
    held: bool,
}

impl From<work::InventoryRow> for InventoryItem {
    fn from(row: work::InventoryRow) -> Self {
        Self {
            task: row.planning.work.into(),
            execution: row.execution,
            lifecycle: row.lifecycle,
            section: row.section,
            owner: row.planning.owner,
            runs_on: row.planning.runs_on,
            pr: row.planning.pr,
            held: row.planning.held,
        }
    }
}

pub fn list(directory: &Path, args: &crate::lf::TaskListArgs, json: bool) -> Result<()> {
    use loopflow_execution::read_stream::{run, selected_answer, Watch};

    let repository = loopflow_execution::repository::containing(directory)?;
    let Some(repo) = repository.as_ref().filter(|_| !args.all) else {
        return list_saved(directory, args, json);
    };
    let heading = repo
        .as_path()
        .file_name()
        .and_then(|name| name.to_str())
        .map_or_else(|| repo.to_string(), str::to_owned);
    let repo = repo.to_string();
    let filters = InventoryFilters {
        query: args.query.clone(),
        work: args.work.clone(),
        project: args.project.clone(),
        state: args.state.clone(),
        named: args.named.then_some(true),
        pinned: args.attended.then_some(true),
        depth: args.depth,
    };
    if args.subscribe {
        return run(Watch::State, filters, move |store, filters| {
            let repo = repo.clone();
            async move {
                let rows = match store {
                    Some(store) => work::inventory_in(&store.sqlite, &repo, &filters.as_query())?,
                    None => Vec::new(),
                };
                Ok(rows
                    .into_iter()
                    .map(InventoryItem::from)
                    .collect::<Vec<_>>())
            }
        });
    }
    let since = args
        .since
        .as_deref()
        .map(|since| {
            let since =
                loopflow_execution::output::parse_since(since, time::OffsetDateTime::now_utc())?;
            Ok::<_, anyhow::Error>(
                since
                    .to_offset(time::UtcOffset::UTC)
                    .replace_nanosecond(0)?
                    .format(&time::format_description::well_known::Rfc3339)?,
            )
        })
        .transpose()?;
    let mut rows = work::inventory(
        &repo,
        &loopflow_storage::sqlite::work_tree::WorkListQuery {
            closed: args.closed,
            since: since.as_deref(),
            after: args.after.as_deref(),
            limit: args.limit,
            ..filters.as_query()
        },
    )?;
    let next = if args.closed && rows.len() > args.limit {
        rows.truncate(args.limit);
        rows.last().map(|row| row.planning.work.id.clone())
    } else {
        None
    };
    if json {
        let tasks: Vec<_> = rows.into_iter().map(InventoryItem::from).collect();
        if args.closed {
            println!(
                "{}",
                selected_answer(&json!({ "tasks": tasks, "next": next }))?
            );
        } else {
            println!("{}", selected_answer(&tasks)?);
        }
    } else {
        let state = if args.closed { "closed" } else { "open" };
        println!("{heading} · {state} Work");
        // Group only after choosing the chronological page and its cursor.
        rows.sort_by(|a, b| a.planning.earlier_id.cmp(&b.planning.earlier_id));
        for group in rows.chunk_by(|a, b| a.planning.earlier_id == b.planning.earlier_id) {
            if let Some(id) = &group[0].planning.earlier_id {
                println!("\nEarlier ID {id} · work on it with `lf repo --bind {id}`");
            }
            if !args.closed {
                print_tree(group);
                continue;
            }
            for row in group {
                let task = &row.planning.work;
                let ended = task
                    .ended_at
                    .map(loopflow_execution::output::format_time)
                    .unwrap_or_else(|| "-".into());
                let state = inventory_state(row.word, "");
                println!("{}{state} · {ended} · {}", task.identifier, task.title);
            }
        }
        if let Some(next) = next {
            println!("more: lf work ls --closed --after {next} (keep the same filters)");
        }
    }
    Ok(())
}

fn list_saved(directory: &Path, args: &crate::lf::TaskListArgs, json: bool) -> Result<()> {
    ensure!(
        args.query.is_none()
            && !args.named
            && !args.attended
            && args.project.is_none()
            && args.state.is_none()
            && !args.closed,
        "search and inventory filters require a Git checkout without --all"
    );
    let root = args
        .work
        .as_deref()
        .map(|address| read_saved(Some(directory), address, work::select))
        .transpose()?;
    if args.subscribe {
        subscribe_tree(
            root,
            args.depth,
            false,
            loopflow_execution::read_stream::Transport::Stdio,
        )?;
        return Ok(());
    }

    let tree = work::tree(root.as_ref(), args.depth, false)?;
    if json {
        println!(
            "{}",
            loopflow_execution::read_stream::selected_answer(&tree)?
        );
        return Ok(());
    }

    let notice = match super::machine::fleet(None) {
        Ok(fleet) => match &fleet.set_aside {
            SetAside::Known { repositories } => {
                let hidden = print_saved_tree(&tree.works, repositories);
                if !hidden.is_empty() {
                    print_set_aside(&hidden, &fleet);
                }
                return Ok(());
            }
            SetAside::Unknown { sentence } => Some(format!("Nothing set aside. {sentence}")),
            _ => None,
        },
        Err(error) => Some(format!("Set-aside standing unavailable: {error}")),
    };
    print_saved_tree(&tree.works, &[]);
    if let Some(notice) = notice {
        println!("\n{notice}");
    }
    Ok(())
}

fn print_saved_tree<'a>(works: &'a [Work], aside: &[WorkId]) -> Vec<&'a Work> {
    let Some((root, descendants)) = works.split_first() else {
        println!("My Work · saved plan");
        return Vec::new();
    };
    let mut children = HashMap::<_, Vec<_>>::new();
    for work in descendants {
        children
            .entry(work.parent_id.as_ref())
            .or_default()
            .push(work);
    }
    let mut hidden = Vec::new();
    let mut stack = vec![(root, 0)];
    while let Some((work, depth)) = stack.pop() {
        if depth == 0 {
            println!("{} · saved plan", work.title);
        } else if work.is_repository()
            && aside
                .binary_search_by_key(&work.id.as_str(), WorkId::as_str)
                .is_ok()
        {
            hidden.push(work);
            continue;
        } else {
            let indent = "  ".repeat(depth);
            println!("{indent}{} · {}", work_label(work), work.title);
        }
        if let Some(children) = children.remove(&Some(&work.id)) {
            stack.extend(children.into_iter().rev().map(|child| (child, depth + 1)));
        }
    }
    hidden
}

fn print_set_aside(hidden: &[&Work], fleet: &FleetState) {
    let mut reasons: HashMap<_, BTreeMap<&str, Vec<_>>> = hidden
        .iter()
        .map(|work| (&work.id, BTreeMap::new()))
        .collect();
    for machine in &fleet.machines {
        let Some(state) = machine.reading.held() else {
            continue;
        };
        for registration in &state.repositories {
            if let Some(group) = reasons.get_mut(&registration.repository_id) {
                group
                    .entry(&registration.sentence)
                    .or_default()
                    .push(machine);
            }
        }
    }
    println!("\nSet aside ({})", hidden.len());
    for work in hidden {
        let detail = reasons[&work.id]
            .iter()
            .map(|(sentence, machines)| format!("{sentence} ({})", describe_machines(machines)))
            .collect::<Vec<_>>()
            .join(" · ");
        println!("  {} — {detail}", work_label(work));
    }
}

fn inventory_state(word: Option<&str>, detail: &str) -> String {
    let mut output = String::new();
    if let Some(label) = word.filter(|label| !detail.starts_with(label)) {
        output = format!(" · {label}");
    }
    if !detail.is_empty() {
        output.push_str(" · ");
        output.push_str(detail);
    }
    output
}

fn print_tree(rows: &[work::InventoryRow]) {
    use std::collections::{HashMap, HashSet};

    let visible: HashSet<_> = rows.iter().map(|row| &row.planning.work.id).collect();
    let mut children = HashMap::<_, Vec<_>>::new();
    let mut roots = Vec::new();
    for row in rows {
        let parent = row.planning.work.parent_id.as_ref();
        if let Some(parent) = parent.filter(|id| visible.contains(id)) {
            children.entry(parent).or_default().push(row);
        } else {
            roots.push(row);
        }
    }
    let mut stack: Vec<_> = roots.into_iter().rev().map(|row| (row, 0)).collect();
    let mut previous_parent = None;
    while let Some((row, mut depth)) = stack.pop() {
        let work = &row.planning.work;
        if depth == 0 {
            if let Some(parent) = &row.planning.context_parent {
                if work.parent_id.as_ref() != previous_parent {
                    let suffix = if parent.ended { " (ended)" } else { "" };
                    println!("{} · {}{suffix}", parent.label, parent.title);
                }
                depth += 1;
            }
            previous_parent = work.parent_id.as_ref();
        }
        let indent = "  ".repeat(depth);
        let detail = match (&row.moving, &row.planning.runs_on) {
            (Some(moving), _) => moving.as_str(),
            (None, Some(remote)) => &format!(
                "{} (execution unobserved)",
                loopflow_execution::ops::task_ownership::runs_elsewhere(remote)
            ),
            (None, None) if row.planning.held => "Held",
            (None, None) => row
                .execution
                .as_ref()
                .filter(|_| row.section != loopflow_storage::execution::TaskSection::Area)
                .map_or("", |state| state.sentence.as_str()),
        };
        let state = inventory_state(row.word, detail);
        let owner = row
            .planning
            .owner
            .as_ref()
            .filter(|_| row.planning.runs_on.is_none())
            .map_or_else(String::new, |owner| format!(" · {}", owner.who()));
        let pr = row.planning.pr.as_ref().map_or_else(String::new, |pr| {
            format!(" · #{} {}", pr.number, pr.phase.as_str())
        });
        println!(
            "{indent}{}{owner}{state}{pr} · {}",
            work.identifier, work.title
        );
        if let Some(children) = children.remove(&work.id) {
            stack.extend(children.into_iter().rev().map(|child| (child, depth + 1)));
        }
    }
}

/// Print a Work subtree's recorded spend, one line per Machine.
pub fn print_spend(directory: &Path, address: &str) -> Result<()> {
    let spend = read_saved(Some(directory), address, work::spend)?;
    println!("SPEND (all Machines)");
    for line in spend_lines(&spend) {
        println!("{line}");
    }
    Ok(())
}

fn spend_lines(spend: &loopflow_model::contract::WorkSpend) -> Vec<String> {
    if spend.machines.is_empty() {
        return vec!["No recorded spend.".to_owned()];
    }
    let tokens =
        |count: Option<u64>| count.map_or_else(|| "unknown".to_owned(), |count| count.to_string());
    spend
        .machines
        .iter()
        .map(|value| {
            let cost = value
                .usage
                .cost_usd
                .map_or_else(|| "unpriced".to_owned(), |cost| format!("${cost:.2}"));
            format!(
                "{} · {:?} · {cost} · {} in / {} out",
                value.machine_id,
                value.completeness,
                tokens(value.usage.input_tokens),
                tokens(value.usage.output_tokens)
            )
        })
        .collect()
}

pub(super) fn lookup_for_edit(directory: &Path, address: &str) -> Result<Option<WorkRow>> {
    let Some(store) = read_existing_registry()? else {
        return Ok(None);
    };
    let repo = discover(directory)?;
    Ok(store.sqlite.work_in_checkout(
        &repo.to_string(),
        address,
        Some(directory),
        WorkAccess::Edit,
    )?)
}

pub fn lookup(directory: &Path, address: &str) -> Result<Option<WorkRow>> {
    let Some(store) = read_existing_registry()? else {
        return Ok(None);
    };
    select(&store.sqlite, directory, address, false)
}

pub(super) fn select(
    store: &SqliteStore,
    directory: &Path,
    address: &str,
    across_repositories: bool,
) -> Result<Option<WorkRow>> {
    let repo = loopflow_execution::repository::containing(directory)?;
    if let Some(repo) = repo {
        let selected = store.work_in_checkout(
            &repo.to_string(),
            address,
            Some(directory),
            WorkAccess::Read,
        )?;
        if selected.is_some() || !across_repositories {
            return Ok(selected);
        }
    } else if !across_repositories {
        return Ok(None);
    }
    // A stable ID travels between checkouts. Released issue identifiers also
    // have a registry-wide lookup when the caller did not choose a repository.
    if let Ok(id) = WorkId::parse(address) {
        if let Some(work) = store.work_by_id(&id)? {
            return Ok(Some(work));
        }
    }
    let Some(id) = loopflow_execution::machine::task::resolve_task_id(store, address, None)? else {
        return Ok(None);
    };
    Ok(store.work_by_id(&id)?)
}

pub fn label(id: &WorkId) -> Result<String> {
    let store = read_existing_registry()?.context("no saved Work")?;
    Ok(store.sqlite.work_label(id)?)
}

fn require_work(store: &Store, repo: &str, address: &str) -> Result<WorkRow> {
    store
        .sqlite
        .work_in_checkout(repo, address, None, WorkAccess::Edit)?
        .with_context(|| format!("unknown Work {address:?}"))
}

pub fn reason_or_stdin(reason: Option<&str>) -> Result<Option<String>> {
    reason
        .map(|value| {
            let text = text_or_stdin(value, &mut std::io::stdin())?;
            ensure!(!text.trim().is_empty(), "--reason cannot be empty");
            Ok(text)
        })
        .transpose()
}

pub(crate) fn text_or_stdin(value: &str, stdin: &mut dyn Read) -> Result<String> {
    if value != "-" {
        return Ok(value.to_owned());
    }
    let mut text = String::new();
    stdin.read_to_string(&mut text)?;
    Ok(text)
}

pub(crate) fn create_named(
    directory: &Path,
    name: &str,
    title: Option<&str>,
    description: Option<String>,
    parent: Option<&str>,
    project: bool,
) -> Result<WorkRow> {
    loopflow_storage::work::edit::validate_work_name(name)?;
    let repo = discover(directory)?;
    block_on(async {
        let store = planning_sync::planning_store().await?;
        let project_tracker = if project {
            Some(
                tracker::local_tracker(&store.sqlite, repo.as_path()).context(
                    "configure the tracker and create the Project on the repository's plan hub",
                )?,
            )
        } else {
            None
        };
        let root = location::ensure_repository(&store.sqlite, &repo.to_string())?;
        let parent = parent
            .filter(|parent| *parent != "none")
            .map(|parent| require_work(&store, &repo.to_string(), parent).map(|work| work.id))
            .transpose()?
            .unwrap_or_else(|| root.into());
        let title = title.unwrap_or(name).trim();
        ensure!(!title.is_empty(), "Work title cannot be empty");
        let mut fields = vec![
            PlanField::Parent(Some(parent)),
            PlanField::ShortName(Some(name.to_owned())),
            PlanField::Title(Some(title.to_owned())),
            PlanField::Status(Some("unstarted".into())),
        ];
        if let Some(description) = description {
            fields.push(PlanField::Description(Some(description)));
        }
        let work = work::create(&store.sqlite, &fields)?;
        let work = if let Some(provider) = project_tracker {
            tracker::link_work_project(&store, repo.as_path(), &work, provider, None)
                .await
                .with_context(|| {
                    format!(
                        "Work {} was saved. Retry with `{}`",
                        work.identifier,
                        tracker::make_project_command(&work.identifier, provider)
                    )
                })?;
            require_work(&store, &repo.to_string(), work.id.as_str())?
        } else {
            work
        };
        planning_sync::sync_after_save(&store, &repo.to_string(), None).await;
        Ok(work)
    })
}

pub(crate) fn edited_description(directory: &Path, current: Option<&str>) -> Result<String> {
    let mut draft = tempfile::Builder::new().suffix(".md").tempfile()?;
    draft.write_all(current.unwrap_or_default().as_bytes())?;
    draft.flush()?;
    let editor = loopflow_execution::git::git_stdout(directory, &["var", "GIT_EDITOR"])?;
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{} \"$1\"", editor.trim()))
        .arg("lf work update")
        .arg(draft.path())
        .current_dir(directory)
        .status()?;
    ensure!(status.success(), "editor exited with {status}");
    Ok(std::fs::read_to_string(draft.path())?)
}

pub(crate) fn update(
    directory: &Path,
    id: &WorkId,
    mut fields: Vec<PlanField>,
    parent: Option<&str>,
    rank: Option<u32>,
) -> Result<WorkRow> {
    let repo = discover(directory)?;
    block_on(async {
        let store = planning_sync::planning_store().await?;
        if let Some(parent) = parent {
            let parent = if parent == "none" {
                let id = store
                    .sqlite
                    .repository_id(&repo.to_string())?
                    .context("repository is not registered")?;
                WorkId::from(id)
            } else {
                require_work(&store, &repo.to_string(), parent)?.id
            };
            fields.push(PlanField::Parent(Some(parent)));
        }
        ensure!(
            !fields.is_empty() || rank.is_some(),
            "work update requires --name, --title, --description, --edit, --rank, --assignee or --parent"
        );
        let tracker = tracker::local_tracker(&store.sqlite, repo.as_path());
        let work = work::update(&store.sqlite, id, &fields, tracker, rank)?;
        let owner = loopflow_storage::sqlite::tracker_actions::ActionOwner::Task(id.clone());
        planning_sync::sync_after_save(&store, &repo.to_string(), Some(&owner)).await;
        Ok(work)
    })
}

/// The tracker links on Work and its ancestors.
pub(crate) fn work_links(work: &WorkId) -> Result<Vec<WorkLink>> {
    let store = read_existing_registry()?.context("no saved Work")?;
    Ok(store.sqlite.work_links(work)?)
}

pub fn links(directory: &Path, address: &str, json: bool) -> Result<()> {
    let store = read_existing_registry()?.context("no saved Work")?;
    let work = select(&store.sqlite, directory, address, false)?
        .with_context(|| format!("unknown Work {address:?}"))?;
    let links = store.sqlite.work_links(&work.id)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&links)?);
    } else if links.is_empty() {
        println!("No links on {}.", work.identifier);
    } else {
        for link in links {
            let inherited = if link.work_id == work.id {
                ""
            } else {
                " (inherited)"
            };
            println!(
                "{}:{} {}{inherited}",
                link.provider,
                link.kind,
                link.url.unwrap_or(link.external_id)
            );
        }
    }
    Ok(())
}

pub(crate) fn change_project_link(
    directory: &Path,
    address: &str,
    target: &str,
    project: Option<&str>,
    unlink: bool,
) -> Result<WorkRow> {
    let repo = discover(directory)?;
    let Some((provider, "project")) = target.split_once(':') else {
        return Err(loopflow_execution::engine::Error::new(
            loopflow_execution::engine::ErrorCode::Invalid,
            "expected provider:project",
        )
        .into());
    };
    let provider = TrackerKind::parse(provider)?;
    block_on(async {
        let store = planning_sync::planning_store().await?;
        let work = require_work(&store, &repo.to_string(), address)?;
        if unlink {
            tracker::unlink_work_project(&store, repo.as_path(), &work.id, provider).await?;
        } else {
            tracker::link_work_project(&store, repo.as_path(), &work, provider, project).await?;
        }
        planning_sync::sync_after_save(&store, &repo.to_string(), None).await;
        require_work(&store, &repo.to_string(), work.id.as_str())
    })
}

/// `run.continue` on the Machine that runs the Task.
pub(super) fn continue_run(
    work: &WorkId,
    request: loopflow_execution::engine::task::TaskRunRequest,
    environment: &[(String, String)],
) -> Result<loopflow_execution::engine::task::TaskRun> {
    let store = block_on(super::session::open_shared_store())?;
    store.sqlite.require_selected_plan(work)?;
    let repo = location::task_checkout(&store.sqlite, work)?;
    Ok(loopflow_execution::engine::task::run(
        repo.as_path(),
        work.as_str(),
        &request,
        environment,
    )?)
}

/// `work.auto` on the Machine that runs the Task.
pub(super) fn set_auto(
    work: &WorkId,
    auto: bool,
    reason: Option<&str>,
    environment: &[(String, String)],
) -> Result<loopflow_model::contract::WorkAutoChange> {
    use loopflow_execution::engine::task;
    use loopflow_storage::sqlite::AutoState;

    let store = block_on(super::session::open_shared_store())?;
    let was_on = store
        .sqlite
        .task_auto(work)?
        .is_some_and(|mark| mark.state == AutoState::On);
    if auto {
        let repo = location::task_checkout(&store.sqlite, work)?;
        task::auto_on(repo.as_path(), work.as_str(), environment)?;
    } else {
        task::auto_off(work.as_str(), reason)?;
    }
    Ok(loopflow_model::contract::WorkAutoChange {
        machine_id: store.sqlite.saved_local_machine()?.id,
        was_on,
        execution: loopflow_execution::ops::machine_state::execution(&store.sqlite, work)?,
    })
}

pub(crate) fn set_attended(
    directory: &Path,
    address: &str,
    attended: bool,
) -> Result<WorkExecution> {
    let repo = discover(directory)?;
    let work = block_on(async {
        let store = planning_sync::planning_store().await?;
        require_work(&store, &repo.to_string(), address)
    })?;
    let super::write::WriteResult::WorkAttend(attendance) = (super::write::Write::WorkAttend {
        work_id: work.id,
        attended,
        machine: None,
    })
    .run()?
    else {
        unreachable!("work.attend answers with WorkAttendance")
    };
    Ok(attendance.execution)
}

pub(crate) fn print(work: &WorkRow, json: bool, io: &mut CommandIo<'_>) -> Result<()> {
    if json {
        writeln!(
            io.output,
            "{}",
            serde_json::to_string_pretty(
                &json!({ "task": super::task_row::TaskRow::from(work.clone()) })
            )?
        )?;
    } else {
        writeln!(io.output, "{} · {}", work.identifier, work.title)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{inventory_state, spend_lines};

    #[test]
    fn inventory_state_joins_the_word_and_detail_once() {
        assert_eq!(
            inventory_state(Some("Waiting"), "Waiting for you"),
            " · Waiting for you"
        );
        assert_eq!(inventory_state(None, ""), "");
    }

    fn spend(machines: serde_json::Value) -> loopflow_model::contract::WorkSpend {
        serde_json::from_value(serde_json::json!({ "machines": machines })).expect("spend")
    }

    #[test]
    fn spend_prints_one_line_per_machine_and_names_what_is_unknown() {
        let lines = spend_lines(&spend(serde_json::json!([
            {"machine_id": "mini", "completeness": "complete", "synced_at": null,
             "usage": {"input_tokens": 120, "cached_input_tokens": null, "output_tokens": 30, "cost_usd": 1.5}},
            {"machine_id": "air", "completeness": "partial", "synced_at": null,
             "usage": {"input_tokens": null, "cached_input_tokens": null, "output_tokens": null, "cost_usd": null}},
        ])));
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("Complete") && lines[0].contains("$1.50"));
        assert!(lines[0].contains("120 in / 30 out"));
        assert!(lines[1].contains("unpriced") && lines[1].contains("unknown in / unknown out"));
    }

    #[test]
    fn no_machines_says_so() {
        assert_eq!(
            spend_lines(&spend(serde_json::json!([]))),
            ["No recorded spend."]
        );
    }
}
