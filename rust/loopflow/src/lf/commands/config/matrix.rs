use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use loopflow_execution::config::files::{Destination, IgnoredPrivateFile};
use loopflow_execution::engine::config::{self, SettingEdit};
use loopflow_execution::journal;
use loopflow_execution::ops::work::usage_report;
use loopflow_execution::output::{format_cost, truncate};
use loopflow_execution::repo::discover_repo_root;
use loopflow_execution::work_context::WorkContextWalk;
use loopflow_model::contract::{SkillRoute, SkillUsage, UsageReport};
use loopflow_model::id::WorkId;
use serde::Serialize;
use time::{Date, Duration, Month, OffsetDateTime};

mod terminal;

#[derive(Debug, clap::Args)]
pub struct MatrixOptions {
    /// Inspect My Work across repositories and Machines
    #[arg(long)]
    global: bool,
    /// UTC usage window, including today
    #[arg(long, value_enum, default_value = "30d")]
    window: Window,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum Window {
    #[value(name = "7d")]
    Week,
    #[value(name = "30d")]
    Month,
    All,
}

impl Window {
    fn next(self) -> Self {
        match self {
            Self::Week => Self::Month,
            Self::Month => Self::All,
            Self::All => Self::Week,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Week => "7d",
            Self::Month => "30d",
            Self::All => "all",
        }
    }

    fn days(self, today: Date) -> (Date, Date) {
        let before = today + Duration::days(1);
        let from = match self {
            Self::Week => before - Duration::days(7),
            Self::Month => before - Duration::days(30),
            Self::All => Date::from_calendar_date(1, Month::January, 1).expect("valid date"),
        };
        (from, before)
    }
}

#[derive(Debug)]
enum Scope {
    Global,
    Repository,
    Work { address: String, id: WorkId },
}

impl Scope {
    fn select(repo: Option<&Path>, address: &str) -> Result<Self> {
        match (repo, address) {
            (_, "*") | (None, "") => Ok(Self::Global),
            (Some(_), "") => Ok(Self::Repository),
            (Some(repo), address) => {
                let walk = WorkContextWalk::load(
                    Some(repo),
                    &[address],
                    &loopflow_execution::store::lf_home_dir(),
                )?;
                let work = walk.matched_work().with_context(|| {
                    format!("Work {address:?} is not registered in this repository")
                })?;
                Ok(if work.id == WorkId::personal_root() {
                    Self::Global
                } else if work.is_repository() {
                    Self::Repository
                } else {
                    Self::Work {
                        address: address.into(),
                        id: work.id.clone(),
                    }
                })
            }
            (None, _) => bail!("Run lf config --work from the Work's repository"),
        }
    }

    fn label(&self, repo: Option<&Path>) -> String {
        match self {
            Self::Global => "My Work".into(),
            Self::Repository => format!(
                "Repository ({})",
                repo.and_then(Path::file_name)
                    .map_or_else(|| "checkout".into(), |name| name.to_string_lossy())
            ),
            Self::Work { address, .. } => format!("Work ({address})"),
        }
    }

    fn read_usage(&self, repo: Option<&Path>, from: Date, before: Date) -> Result<UsageReport> {
        let id = match self {
            Self::Global => None,
            Self::Work { id, .. } => Some(id.clone()),
            Self::Repository => {
                let walk =
                    WorkContextWalk::load(repo, &[], &loopflow_execution::store::lf_home_dir())?;
                let Some(work) = walk.repository_work() else {
                    return Ok(UsageReport::empty());
                };
                Some(work.id.clone())
            }
        };
        usage_report(id.as_ref(), from, before)
    }

    fn destination(&self, repo: Option<&Path>) -> Destination {
        match self {
            Self::Global => Destination::PersonalGlobal {},
            Self::Repository => Destination::PersonalRepository {
                repository: repo.expect("repository scope needs a checkout").to_owned(),
            },
            Self::Work { id, .. } => Destination::Work {
                work_id: id.clone(),
            },
        }
    }

    fn edit(&self, repo: Option<&Path>, key: &str, edit: SettingEdit<'_>) -> Result<()> {
        match self {
            Self::Global => config::destination_declaration(&self.destination(repo), key, edit)?,
            Self::Repository => config::work_declaration(
                repo.expect("repository scope needs a checkout"),
                None,
                false,
                key,
                edit,
            )?,
            Self::Work { id, .. } => config::work_declaration(
                repo.expect("Work scope needs a checkout"),
                Some(id.as_str()),
                false,
                key,
                edit,
            )?,
        };
        Ok(())
    }
}

#[derive(Debug, Serialize)]
struct Matrix {
    ignored_private_file: Option<IgnoredPrivateFile>,
    scope: String,
    window: &'static str,
    routes: BTreeMap<String, SkillRoute>,
    usage: UsageReport,
}

impl Matrix {
    fn read(repo: Option<&Path>, scope: &Scope, window: Window) -> Result<Self> {
        let config::Routes {
            routes,
            ignored_private_file,
        } = config::routes(&scope.destination(repo))?;
        let (from, before) = window.days(OffsetDateTime::now_utc().date());
        Ok(Self {
            ignored_private_file,
            scope: scope.label(repo),
            window: window.name(),
            routes,
            usage: scope.read_usage(repo, from, before)?,
        })
    }

    fn summary(&self) -> String {
        let mut summary = format!(
            "Scope: {}   Window: {}\nTotal: {}   Avg/Work: {}   Priced Work: {}/{}",
            safe(&self.scope),
            self.window,
            money(self.usage.total_cost_usd),
            money(self.usage.average_work_cost_usd),
            self.usage.priced_work_count,
            self.usage.work_count,
        );
        if let Some(file) = &self.ignored_private_file {
            summary.push('\n');
            summary.push_str(&super::notice(file));
        }
        summary
    }

    fn rows(&self) -> Vec<Row<'_>> {
        let mut skills: BTreeMap<_, _> = self
            .routes
            .keys()
            .map(|skill| (skill.as_str(), None))
            .collect();
        skills.extend(
            self.usage
                .skills
                .iter()
                .map(|usage| (usage.skill.as_str(), Some(usage))),
        );
        skills
            .into_iter()
            .map(|(skill, usage)| Row {
                skill,
                route: self.routes.get(skill),
                usage,
            })
            .collect()
    }

    fn top_works(&self) -> Vec<String> {
        if self.usage.top_works.is_empty() {
            return vec!["No priced Work in this window.".into()];
        }
        self.usage
            .top_works
            .iter()
            .enumerate()
            .map(|(index, work)| {
                format!(
                    "{:>2}. {}  {}",
                    index + 1,
                    work.work_id,
                    money(work.usage.cost_usd)
                )
            })
            .collect()
    }

    fn table(&self) -> String {
        let mut labels = HashMap::new();
        let rows: Vec<_> = self
            .rows()
            .iter()
            .map(|row| row.cells(None, &mut labels))
            .collect();
        let widths = std::array::from_fn(|index| {
            rows.iter()
                .map(|row| row[index].chars().count())
                .fold(HEADERS[index].len(), usize::max)
        });
        let mut lines = vec![self.summary(), String::new(), columns(HEADERS, &widths)];
        lines.extend(
            rows.iter()
                .map(|row| columns(row.each_ref().map(String::as_str), &widths)),
        );
        lines.extend([String::new(), "Top Work by spend".into()]);
        lines.extend(self.top_works());
        lines.push(String::new());
        lines.join("\n")
    }
}

fn missing() -> String {
    "—".into()
}

fn money(amount: Option<f64>) -> String {
    amount.map_or_else(missing, format_cost)
}

fn count(n: u64, compact: bool) -> String {
    if compact {
        for (unit, suffix) in [
            (1_000_000_000_000, "T"),
            (1_000_000_000, "B"),
            (1_000_000, "M"),
            (1_000, "k"),
        ] {
            if n >= unit {
                return format!("{:.1}{suffix}", n as f64 / unit as f64);
            }
        }
    }
    n.to_string()
}

pub(super) fn safe(value: &str) -> String {
    let mut clean = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_control() {
            clean.extend(ch.escape_default());
        } else {
            clean.push(ch);
        }
    }
    clean
}

struct Row<'a> {
    skill: &'a str,
    route: Option<&'a SkillRoute>,
    usage: Option<&'a SkillUsage>,
}

impl Row<'_> {
    fn cells(
        &self,
        agent_width: Option<usize>,
        labels: &mut HashMap<WorkId, String>,
    ) -> [String; 8] {
        let (agent, source) = match self.route {
            None => ("Not in catalog".into(), missing()),
            Some(SkillRoute::Invalid { .. }) => ("Invalid skill".into(), missing()),
            Some(SkillRoute::Resolved {
                agent_order,
                source,
            }) => {
                let mut first = safe(&agent_order.order[0]);
                if agent_order.pinned {
                    let suffix = " (pinned)";
                    if let Some(width) = agent_width {
                        first = truncate(&first, width - suffix.len());
                    }
                    first.push_str(suffix);
                }
                (
                    first,
                    source
                        .as_ref()
                        .map_or_else(missing, |source| super::layer_label(source, false, labels)),
                )
            }
            Some(_) => ("Not selected".into(), missing()),
        };
        let count = |n: Option<u64>| n.map_or_else(missing, |n| count(n, agent_width.is_some()));
        [
            safe(self.skill),
            agent,
            safe(&source),
            count(self.usage.map(|u| u.turns)),
            count(self.usage.and_then(|u| {
                [u.usage.input_tokens, u.usage.output_tokens]
                    .into_iter()
                    .flatten()
                    .reduce(u64::saturating_add)
            })),
            money(self.usage.and_then(|u| u.usage.cost_usd)),
            self.usage
                .and_then(|u| u.cost_share)
                .map_or_else(missing, |share| format!("{:.1}%", share * 100.0)),
            count(self.usage.and_then(|u| u.fallbacks)),
        ]
    }
}

const HEADERS: [&str; 8] = [
    "Skill",
    "Agent",
    "Source",
    "Turns",
    "Tokens",
    "Spend",
    "Share",
    "Fallbacks",
];
fn screen_widths(width: usize) -> [usize; 8] {
    let extra = width.saturating_sub(80);
    [
        13,
        16 + extra.min(8),
        8 + extra.saturating_sub(8).min(18),
        5,
        6,
        8,
        6,
        9,
    ]
}

fn columns(cells: [&str; 8], widths: &[usize; 8]) -> String {
    cells
        .into_iter()
        .zip(widths)
        .enumerate()
        .map(|(i, (cell, &width))| {
            let cell = truncate(cell, width);
            if i < 3 {
                format!("{cell:<width$}")
            } else {
                format!("{cell:>width$}")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn matrix(
    directory: &Path,
    work: Option<&str>,
    options: &MatrixOptions,
    json: bool,
) -> Result<()> {
    let interactive = !json && terminal::available();
    if !interactive {
        journal::mark_effect_free_read();
    }
    anyhow::ensure!(
        !options.global || work.is_none(),
        "select --global or --work, not both"
    );
    anyhow::ensure!(
        work.is_none_or(|work| !work.trim().is_empty()),
        "Work selector cannot be empty"
    );
    let repo = discover_repo_root(directory)?;
    let repo = repo.as_deref();
    let scope = Scope::select(
        repo,
        if options.global {
            "*"
        } else {
            work.unwrap_or_default()
        },
    )?;
    let report = Matrix::read(repo, &scope, options.window)?;
    if interactive {
        interactive_matrix(repo, scope, options.window, report)
    } else {
        let mut out = io::stdout().lock();
        if json {
            serde_json::to_writer_pretty(&mut out, &report)?;
            writeln!(out)?;
        } else {
            write!(out, "{}", report.table())?;
        }
        Ok(())
    }
}

fn interactive_matrix(
    repo: Option<&Path>,
    mut scope: Scope,
    mut window: Window,
    mut report: Matrix,
) -> Result<()> {
    use terminal::{Key, Terminal};
    let mut tty = Terminal::enter()?;
    let mut selected = 0usize;
    let mut first = 0usize;
    let mut message = String::new();
    let mut edited = false;
    let mut labels = HashMap::new();
    let result =
        (|| {
            loop {
                let rows = report.rows();
                let widths = screen_widths(tty.width());
                let mut lines = report
                    .summary()
                    .lines()
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                let visible = tty.height().saturating_sub(lines.len() + 5).max(1);
                selected = selected.min(rows.len().saturating_sub(1));
                first = first
                    .min(selected)
                    .max((selected + 1).saturating_sub(visible));
                lines.push(String::new());
                lines.push(format!("  {}", columns(HEADERS, &widths)));
                lines.extend(rows.iter().enumerate().skip(first).take(visible).map(
                    |(index, row)| {
                        let marker = if index == selected { "> " } else { "  " };
                        format!(
                            "{marker}{}",
                            columns(
                                row.cells(Some(widths[1]), &mut labels)
                                    .each_ref()
                                    .map(String::as_str),
                                &widths
                            )
                        )
                    },
                ));
                lines.push(format!(
                    "{} of {} Skills",
                    selected + usize::from(!rows.is_empty()),
                    rows.len()
                ));
                lines.push(
                "↑↓ move  Enter prefer  p pin  u clear  x explain  s scope  w window  t top  q quit"
                    .into(),
            );
                lines.push(safe(&message));
                tty.screen(&lines)?;
                message.clear();
                match tty.key()? {
                    Key::Exit | Key::Escape | Key::Byte(b'q') => break,
                    Key::Up | Key::Byte(b'k') => selected = selected.saturating_sub(1),
                    Key::Down | Key::Byte(b'j') => {
                        selected = (selected + 1).min(rows.len().saturating_sub(1))
                    }
                    Key::Byte(b't') => tty.detail("Top Work by spend", report.top_works())?,
                    Key::Byte(b'w') => {
                        let next = window.next();
                        let (from, before) = next.days(OffsetDateTime::now_utc().date());
                        match scope.read_usage(repo, from, before) {
                            Ok(usage) => {
                                window = next;
                                report.window = window.name();
                                report.usage = usage;
                            }
                            Err(error) => message = format!("{error:#}"),
                        }
                    }
                    Key::Byte(b's') => {
                        if let Some(address) = tty.prompt(
                            "Scope",
                            "Work selector · blank for repository · * for My Work",
                        )? {
                            match Scope::select(repo, address.trim()).and_then(|scope| {
                                let report = Matrix::read(repo, &scope, window)?;
                                Ok((scope, report))
                            }) {
                                Ok((next, updated)) => {
                                    scope = next;
                                    report = updated;
                                    selected = 0;
                                    first = 0;
                                }
                                Err(error) => message = format!("{error:#}"),
                            }
                        }
                    }
                    key @ (Key::Enter | Key::Byte(b'p' | b'u' | b'x')) => {
                        let Some(row) = rows.get(selected) else {
                            continue;
                        };
                        let Some(route) = row.route else {
                            message = "This Skill has usage but no current definition".into();
                            continue;
                        };
                        let setting = format!("skill.{}.agent", row.skill);
                        if key == Key::Byte(b'x') {
                            let details = if let SkillRoute::Invalid { error } = route {
                                error.clone()
                            } else {
                                let order = match route {
                                    SkillRoute::Resolved { agent_order, .. } => {
                                        super::format_agent_order(agent_order)
                                    }
                                    _ => "Not selected".into(),
                                };
                                let trace =
                                    match config::explain(&scope.destination(repo), &setting) {
                                        Ok(explained) => super::render_explanation(&explained),
                                        Err(error) => format!("{error:#}"),
                                    };
                                format!("{order}\n{trace}")
                            };
                            tty.detail(
                                &format!("Route for {}", safe(row.skill)),
                                details.lines().map(safe).collect(),
                            )?;
                            continue;
                        }
                        let pin = key == Key::Byte(b'p');
                        let action = if pin { "Pin" } else { "Prefer" };
                        let value = if key != Key::Byte(b'u') {
                            let Some(value) = tty.prompt(
                                &format!(
                                    "{action} agent for {} on {}",
                                    safe(row.skill),
                                    safe(&report.scope)
                                ),
                                "Agent or agent:model · Enter saves · Esc cancels",
                            )?
                            else {
                                continue;
                            };
                            if value.trim().is_empty() {
                                continue;
                            }
                            Some(serde_json::to_string(value.trim())?)
                        } else {
                            None
                        };
                        let (setting, edit) = match (pin, value.as_deref()) {
                            (true, Some(value)) => (setting, SettingEdit::Set(value)),
                            (_, preference) => (
                                format!("skill.{}.default_agent", row.skill),
                                SettingEdit::SkillPreference(preference),
                            ),
                        };
                        match scope.edit(repo, &setting, edit) {
                            Ok(()) => {
                                edited = true;
                                message = if pin {
                                    "Pinned agent".into()
                                } else if value.is_some() {
                                    "Saved agent preference".into()
                                } else {
                                    "Cleared agent override".into()
                                };
                                report = Matrix::read(repo, &scope, window)
                                    .context("reload saved routing")?;
                            }
                            Err(error) => message = format!("{error:#}"),
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        })();
    if !edited {
        journal::mark_effect_free_read();
    }
    result
}
