//! Asana requests, actions and events.
//!
//! Every task Loopflow exports carries its Loopflow UUID as the OAuth app's
//! `external.gid`, and every request addresses it as `external:<uuid>`. The
//! Task's planning identity stays the one Loopflow assigned, exactly as Linear
//! accepts a caller-supplied issue ID, so a lost creation reply is resolved by
//! lookup rather than a second create. Asana returns the shared planning
//! events, so both trackers share the same action queue and steering code.
//! Descriptions and comments travel as Asana rich text (see [`rich_text`]).
//!
//! The repository's planning scope is an Asana team, like a Linear Team. Every
//! Task lives in the team project named after the repository; Loopflow finds
//! that project on first use, or creates it. A Wave Project is its own Asana
//! project in the team, and a Task in it belongs to both projects. Asana
//! projects accept no caller ID, so their notes end with a `Loopflow ID:` line.

mod actions;
mod rich_text;

use std::sync::Arc;

use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::OnceCell;

use crate::linear::local_identifier;
use crate::ops::tracker::{TrackerError, TrackerResult};
use loopflow_storage::planning::{TrackerComment, TrackerEvent, TrackerItem, TrackerProject};

pub(crate) const ASANA_BASE_URL: &str = "https://app.asana.com/api/1.0";
const TASK_FIELDS: &str = "gid,external,name,html_notes,completed,completed_at,modified_at,permalink_url,due_on,assignee.gid,memberships.project.gid";
const STORY_FIELDS: &str =
    "gid,created_at,html_text,resource_subtype,created_by.gid,created_by.name";
const PROJECT_FIELDS: &str = "gid,name,html_notes,modified_at,permalink_url";
/// The last line of a mirrored Project's notes, naming its Loopflow identity.
const IDENTITY_LABEL: &str = "Loopflow ID:";
/// Asana's largest page; a long-lived Task can outgrow one.
const PAGE_LIMIT: &str = "100";

#[derive(Debug, Clone)]
pub struct AsanaClient {
    token: String,
    /// The repository's Asana team: its planning scope, like a Linear Team.
    team: String,
    /// The repository's name, which names its team project.
    repository: String,
    /// The team project's gid, resolved once per client.
    project: Arc<OnceCell<String>>,
    project_links: std::collections::HashSet<String>,
    base_url: String,
}

#[derive(Debug, Deserialize)]
struct Envelope<T> {
    data: T,
    next_page: Option<NextPage>,
}

#[derive(Debug, Deserialize)]
struct NextPage {
    offset: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Task {
    gid: String,
    external: Option<External>,
    name: String,
    #[serde(default)]
    html_notes: String,
    completed: bool,
    completed_at: Option<String>,
    modified_at: String,
    permalink_url: Option<String>,
    due_on: Option<String>,
    assignee: Option<Reference>,
    #[serde(default)]
    memberships: Vec<Membership>,
}

#[derive(Debug, Deserialize)]
struct Project {
    gid: String,
    name: String,
    html_notes: Option<String>,
    modified_at: Option<String>,
    permalink_url: Option<String>,
}

impl Project {
    /// The Loopflow Project this Asana project mirrors, from its notes' last line.
    fn identity(&self) -> Option<String> {
        let notes = rich_text::to_markdown(self.html_notes.as_deref()?);
        let line = notes.lines().rev().find(|line| !line.trim().is_empty())?;
        let id = line.trim().strip_prefix(IDENTITY_LABEL)?.trim();
        uuid::Uuid::parse_str(id).ok().map(|id| id.to_string())
    }
}

#[derive(Debug, Clone, Deserialize)]
struct External {
    gid: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Reference {
    gid: String,
    name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Membership {
    project: Option<Reference>,
}

#[derive(Debug, Deserialize)]
struct Story {
    gid: String,
    created_at: Option<String>,
    #[serde(default)]
    html_text: String,
    resource_subtype: Option<String>,
    created_by: Option<Reference>,
}

static HTTP_CLIENT: std::sync::LazyLock<reqwest::Client> =
    std::sync::LazyLock::new(crate::ops::tracker::http_client);

#[derive(Debug, Deserialize)]
pub(crate) struct AsanaTeam {
    pub gid: String,
    pub name: String,
}

impl AsanaClient {
    pub fn new(token: String, team: &str, repository: String) -> Self {
        #[cfg(feature = "test-support")]
        if let Ok(url) = std::env::var("LF_TEST_MACHINE_ASANA_URL") {
            return Self::with_base_url(token, team, repository, url);
        }
        Self::with_base_url(token, team, repository, ASANA_BASE_URL.to_string())
    }

    pub(crate) fn with_base_url(
        token: String,
        team: &str,
        repository: String,
        base_url: String,
    ) -> Self {
        Self {
            token,
            team: team_gid(team),
            repository,
            project: Arc::default(),
            project_links: Default::default(),
            base_url,
        }
    }

    pub(crate) async fn read_team(&self) -> TrackerResult<AsanaTeam> {
        match self
            .send(Method::GET, &format!("/teams/{}", self.team), None)
            .await
        {
            Ok(team) => Ok(team),
            Err(AsanaFailure::NotFound) => {
                Err(message(format!("no Asana team with GID {}", self.team)))
            }
            Err(AsanaFailure::Tracker(error)) => Err(error),
        }
    }

    /// The team project named after the repository, created when the team has none.
    async fn project(&self) -> TrackerResult<&str> {
        self.project
            .get_or_try_init(|| async {
                let path = format!("/teams/{}/projects?archived=false", self.team);
                let named: Vec<Project> = self
                    .pages(&path)
                    .await?
                    .into_iter()
                    .filter(|project: &Project| project.name == self.repository)
                    .collect();
                match named.as_slice() {
                    [project] => Ok(project.gid.clone()),
                    [] => {
                        let project: Project = self
                            .send(
                                Method::POST,
                                &format!("/teams/{}/projects", self.team),
                                Some(json!({"name": self.repository})),
                            )
                            .await?;
                        Ok(project.gid)
                    }
                    _ => Err(message(format!(
                        "Asana team {} holds several projects named `{}`; rename all but one",
                        self.team, self.repository
                    ))),
                }
            })
            .await
            .map(String::as_str)
    }

    async fn team_projects(&self) -> TrackerResult<Vec<Project>> {
        self.pages(&format!("/teams/{}/projects?archived=false", self.team))
            .await
    }

    /// The team project mirroring Loopflow Project `id`.
    async fn wave_project(&self, id: &str) -> TrackerResult<Option<Project>> {
        Ok(self
            .team_projects()
            .await?
            .into_iter()
            .find(|project| project.identity().as_deref() == Some(id)))
    }

    pub(crate) fn with_project_links(mut self, links: Vec<String>) -> Self {
        self.project_links = links.into_iter().collect();
        self
    }

    pub(crate) async fn named_project(&self, key: &str) -> TrackerResult<Option<TrackerProject>> {
        let key = key.trim();
        let gid = key
            .strip_prefix("https://app.asana.com/")
            .and_then(|path| {
                path.rsplit_once("/project/")
                    .map(|(_, project)| project)
                    .or_else(|| path.strip_prefix("0/"))
                    .map(|project| project.split(['/', '?', '#']).next().unwrap_or(project))
            })
            .unwrap_or(key);
        let mut matches = self.team_projects().await?.into_iter().filter(|project| {
            project.gid == gid
                || project.name.eq_ignore_ascii_case(key)
                || project.permalink_url.as_deref() == Some(key)
        });
        let Some(project) = matches.next() else {
            return Ok(None);
        };
        if matches.next().is_some() {
            return Err(message(format!(
                "several Asana Projects match {key:?}; use the Project ID"
            )));
        }
        let description = project
            .html_notes
            .as_deref()
            .map(rich_text::to_markdown)
            .map(|notes| {
                notes
                    .lines()
                    .take_while(|line| !line.starts_with(IDENTITY_LABEL))
                    .collect::<Vec<_>>()
                    .join("\n")
                    .trim()
                    .to_owned()
            });
        Ok(Some(TrackerProject {
            id: project.identity().unwrap_or(project.gid),
            revision: project.modified_at,
            slug: loopflow_storage::planning::project_slug(&project.name),
            name: project.name,
            summary: String::new(),
            description,
            status: loopflow_model::plan::ProjectStatus::Planned,
            url: project.permalink_url,
            team_ids: vec![self.team.clone()],
        }))
    }

    /// Move the task into the Wave Project `target`, leaving any other mirrored
    /// Wave Project. The repository project and people's own projects stay.
    async fn set_project(&self, task: &Task, target: Option<String>) -> TrackerResult<()> {
        let mirrored: Vec<String> = self
            .team_projects()
            .await?
            .into_iter()
            .filter(|project| {
                project.identity().is_some() || self.project_links.contains(&project.gid)
            })
            .map(|project| project.gid)
            .collect();
        for member in task.memberships.iter().filter_map(|m| m.project.as_ref()) {
            if mirrored.contains(&member.gid) && target.as_ref() != Some(&member.gid) {
                let _: Value = self
                    .send(
                        Method::POST,
                        &format!("/tasks/{}/removeProject", task.gid),
                        Some(json!({"project": member.gid})),
                    )
                    .await?;
            }
        }
        if let Some(target) = target {
            let _: Value = self
                .send(
                    Method::POST,
                    &format!("/tasks/{}/addProject", task.gid),
                    Some(json!({"project": target})),
                )
                .await?;
        }
        Ok(())
    }

    pub async fn task(&self, id: &str) -> TrackerResult<Option<TrackerItem>> {
        match self
            .send::<Task>(Method::GET, &format!("/tasks/external:{id}"), None)
            .await
        {
            Ok(task) => Ok(Some(self.issue(id, task).await?)),
            Err(AsanaFailure::NotFound) => Ok(None),
            Err(AsanaFailure::Tracker(error)) => Err(error),
        }
    }

    /// Asana has open and completed tasks; a canceled Task is closed there too.
    pub(crate) async fn set_state(&self, id: &str, target: &str) -> TrackerResult<TrackerItem> {
        let task: Task = self
            .send(
                Method::PUT,
                &format!("/tasks/external:{id}"),
                Some(json!({"completed": completed(target)?})),
            )
            .await?;
        self.issue(id, task).await
    }

    #[cfg(test)]
    pub(crate) async fn delete_probe_projects(&self, id: &str) -> TrackerResult<()> {
        let mut result = Ok(());
        for project in self.team_projects().await? {
            if project.name == self.repository || project.identity().as_deref() == Some(id) {
                let path = format!("/projects/{}", project.gid);
                if let Err(error) = self.send::<Value>(Method::DELETE, &path, None).await {
                    result = Err(error.into());
                }
            }
        }
        result
    }

    pub async fn delete_task(&self, id: &str) -> TrackerResult<()> {
        let _: Value = self
            .send(Method::DELETE, &format!("/tasks/external:{id}"), None)
            .await?;
        Ok(())
    }

    /// Managed PR updates have one story per rendered state.
    async fn sync_pr_story(&self, issue: &str, text: &str) -> TrackerResult<()> {
        let task: Task = self
            .send(Method::GET, &format!("/tasks/external:{issue}"), None)
            .await?;
        if self
            .comments(&task.gid)
            .await?
            .iter()
            .any(|comment| comment.body == text)
        {
            return Ok(());
        }
        self.post_story(issue, text).await?;
        Ok(())
    }

    async fn post_story(&self, issue: &str, text: &str) -> TrackerResult<String> {
        let story: Story = self
            .send(
                Method::POST,
                &format!("/tasks/external:{issue}/stories"),
                Some(json!({"html_text": rich_text::to_html(text)})),
            )
            .await?;
        Ok(story.gid)
    }

    pub async fn fetch_issue(&self, id: &str) -> TrackerResult<TrackerEvent> {
        let task: Task = self
            .send(Method::GET, &format!("/tasks/external:{id}"), None)
            .await?;
        self.issue_event(task).await
    }

    async fn issue_event(&self, task: Task) -> TrackerResult<TrackerEvent> {
        let mut comments = self.comments(&task.gid).await?;
        comments.sort_by(|left, right| {
            left.revision
                .cmp(&right.revision)
                .then(left.id.cmp(&right.id))
        });
        Ok(TrackerEvent {
            revision: task.modified_at,
            title: task.name,
            description: rich_text::to_markdown(&task.html_notes),
            comments,
        })
    }

    /// Tasks in the repository project modified in `since..`, with their
    /// events. A task someone created in Asana has no Loopflow identity
    /// yet; it takes one derived from its gid, so every machine claims the same
    /// one. Completed tasks Loopflow never tracked, and `finished` ones, are skipped.
    pub(crate) async fn changes(
        &self,
        since: Option<&str>,
        through: &str,
        live: &[String],
        finished: &[String],
    ) -> TrackerResult<(Vec<(TrackerItem, TrackerEvent)>, String)> {
        let project = self.project().await?;
        let mut path = format!("/projects/{project}/tasks");
        // A replacement project can have the same name and older tasks.
        if let Some((_, since)) = since
            .and_then(|s| s.split_once('/'))
            .filter(|(gid, _)| *gid == project)
        {
            path.push_str(&format!("?modified_since={since}"));
        }
        let tasks: Vec<Task> = self.pages(&path).await?;
        let mut changes = Vec::new();
        for mut task in tasks {
            let known = task.external.as_ref().and_then(|e| e.gid.clone());
            let id = known
                .clone()
                .unwrap_or_else(|| acquired_identity(&task.gid));
            if finished.contains(&id) || (task.completed && !live.contains(&id)) {
                continue;
            }
            if known.is_none() {
                task = self
                    .send(
                        Method::PUT,
                        &format!("/tasks/{}", task.gid),
                        Some(json!({"external": {"gid": id}})),
                    )
                    .await?;
            }
            let event = self.issue_event(task.clone()).await?;
            changes.push((self.issue(&id, task).await?, event));
        }
        Ok((changes, format!("{project}/{through}")))
    }

    /// Story listing accepts only Asana's own task gid, not `external:`.
    async fn comments(&self, gid: &str) -> TrackerResult<Vec<TrackerComment>> {
        let stories: Vec<Story> = self.pages(&format!("/tasks/{gid}/stories")).await?;
        Ok(stories
            .into_iter()
            .filter(|story| story.resource_subtype.as_deref() == Some("comment_added"))
            .map(|story| TrackerComment {
                id: story.gid,
                revision: story.created_at.clone(),
                created_at: story.created_at,
                body: rich_text::to_markdown(&story.html_text),
                author_id: story.created_by.as_ref().map(|author| author.gid.clone()),
                author_name: story.created_by.and_then(|author| author.name),
            })
            .collect())
    }

    async fn issue(&self, id: &str, task: Task) -> TrackerResult<TrackerItem> {
        if task.external.as_ref().and_then(|e| e.gid.as_deref()) != Some(id) {
            return Err(message(
                "Asana returned a task with a different Loopflow identity",
            ));
        }
        self.issue_unchecked(id, task).await
    }

    /// A task in the repository's team project belongs to the team's plan; one
    /// in a mirrored Wave Project too belongs to that Project.
    async fn issue_unchecked(&self, id: &str, task: Task) -> TrackerResult<TrackerItem> {
        let repository = self.project().await?;
        let members: Vec<&str> = task
            .memberships
            .iter()
            .filter_map(|m| m.project.as_ref().map(|p| p.gid.as_str()))
            .collect();
        let in_scope = members.contains(&repository);
        let project_id = if let Some(gid) = members
            .iter()
            .find(|gid| **gid != repository && self.project_links.contains(**gid))
        {
            Some((*gid).to_owned())
        } else if members.iter().any(|gid| *gid != repository) {
            self.team_projects()
                .await?
                .into_iter()
                .filter(|project| members.contains(&project.gid.as_str()))
                .find_map(|project| project.identity())
        } else {
            None
        };
        Ok(TrackerItem {
            revision: Some(task.modified_at),
            id: id.to_string(),
            identifier: local_identifier(id),
            branch_name: None,
            url: task.permalink_url,
            name: task.name,
            description: rich_text::to_markdown(&task.html_notes),
            rank: 0,
            completed: task.completed,
            completed_at: task.completed_at,
            due_date: task.due_on,
            state: Some(
                if task.completed {
                    "completed"
                } else {
                    "unstarted"
                }
                .into(),
            ),
            project_id,
            team_id: in_scope.then(|| self.team.clone()),
            assignee: task.assignee.map(|assignee| assignee.gid),
            parent_id: None,
            parent_observed: false,
        })
    }

    /// Every page of a list read, at Asana's largest page size.
    async fn pages<T: serde::de::DeserializeOwned>(&self, path: &str) -> TrackerResult<Vec<T>> {
        let separator = if path.contains('?') { '&' } else { '?' };
        let mut items = Vec::new();
        let mut offset = None;
        loop {
            let mut page_path = format!("{path}{separator}limit={PAGE_LIMIT}");
            if let Some(offset) = &offset {
                page_path.push_str(&format!("&offset={offset}"));
            }
            let page: Envelope<Vec<T>> = self.request(Method::GET, &page_path, None).await?;
            items.extend(page.data);
            match page.next_page {
                Some(next) => offset = Some(next.offset),
                None => break,
            }
        }
        Ok(items)
    }

    async fn send<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        data: Option<Value>,
    ) -> Result<T, AsanaFailure> {
        Ok(self.request(method, path, data).await?.data)
    }

    async fn request<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        data: Option<Value>,
    ) -> Result<Envelope<T>, AsanaFailure> {
        let (route, query) = path.split_once('?').unwrap_or((path, ""));
        let fields = if route.ends_with("/stories") {
            STORY_FIELDS
        } else if route.ends_with("/projects") {
            PROJECT_FIELDS
        } else if route.starts_with("/teams/") {
            "gid,name"
        } else {
            TASK_FIELDS
        };
        let query = if query.is_empty() {
            String::new()
        } else {
            format!("{query}&")
        };
        let mut request = HTTP_CLIENT
            .request(
                method,
                format!("{}{route}?{query}opt_fields={fields}", self.base_url),
            )
            .bearer_auth(&self.token);
        if let Some(data) = data {
            request = request.json(&json!({"data": data}));
        }
        let response = request.send().await.map_err(|error| {
            message(crate::ops::tracker::http_error(
                "Asana request failed",
                error,
            ))
        })?;
        let status = response.status();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok());
        let body = response.bytes().await.map_err(|error| {
            message(crate::ops::tracker::http_error(
                "failed to read Asana response",
                error,
            ))
        })?;
        if status == StatusCode::NOT_FOUND {
            return Err(AsanaFailure::NotFound);
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            let now = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
            return Err(TrackerError::RateLimited {
                tracker: "Asana",
                reset_at_ms: now + retry_after.unwrap_or(60) * 1000,
            }
            .into());
        }
        if !status.is_success() {
            let detail = serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|value| value["errors"][0]["message"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("HTTP {status}"));
            return Err(message(format!("Asana rejected the request: {detail}")).into());
        }
        serde_json::from_slice(&body)
            .map_err(|error| message(format!("invalid Asana response: {error}")).into())
    }
}

#[derive(Debug)]
enum AsanaFailure {
    NotFound,
    Tracker(TrackerError),
}

impl From<TrackerError> for AsanaFailure {
    fn from(error: TrackerError) -> Self {
        Self::Tracker(error)
    }
}

impl From<AsanaFailure> for TrackerError {
    fn from(failure: AsanaFailure) -> Self {
        match failure {
            AsanaFailure::NotFound => message("Asana task is unavailable"),
            AsanaFailure::Tracker(error) => error,
        }
    }
}

/// An Asana team gid, bare or read from a team URL
/// (`https://app.asana.com/0/team/<gid>/…` or `…/team/<gid>`).
pub(crate) fn team_gid(raw: &str) -> String {
    numeric_team_gid(raw)
        .unwrap_or_else(|| raw.trim())
        .to_owned()
}

pub(crate) fn numeric_team_gid(raw: &str) -> Option<&str> {
    let raw = raw.trim();
    // A workspace ID or URL version before /team/ is never the team.
    let gid = if raw.contains('/') {
        let mut path = raw.split(['?', '#']).next()?.split('/');
        path.find(|part| *part == "team")?;
        path.next()?
    } else {
        raw
    };
    (!gid.is_empty() && gid.bytes().all(|b| b.is_ascii_digit())).then_some(gid)
}

/// The Loopflow identity of a task first created in Asana.
fn acquired_identity(gid: &str) -> String {
    uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        format!("https://app.asana.com/task/{gid}").as_bytes(),
    )
    .to_string()
}

fn message(text: impl Into<String>) -> TrackerError {
    TrackerError::Message(text.into())
}

/// A comment without Loopflow's hidden `<!-- loopflow-… -->` markers, which
/// Asana would otherwise show.
fn visible_text(body: &str) -> String {
    let mut text = String::new();
    let mut rest = body;
    while let Some(start) = rest.find("<!-- loopflow-") {
        text.push_str(&rest[..start]);
        rest = match rest[start..].find("-->") {
            Some(end) => &rest[start + end + 3..],
            None => "",
        };
    }
    text.push_str(rest);
    text.trim().to_string()
}

/// Use the same rendering to post a comment and recognize a possible echo.
pub(crate) fn comment_markdown(body: &str) -> String {
    story_markdown(&visible_text(body))
}

fn story_markdown(text: &str) -> String {
    rich_text::to_markdown(&rich_text::to_html(text))
}

fn completed(target: &str) -> TrackerResult<bool> {
    match target {
        "completed" | "canceled" => Ok(true),
        // Asana tasks are open or complete; work in progress is open.
        "unstarted" | "started" => Ok(false),
        other => Err(message(format!("Asana has no Task state `{other}`"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_text_hides_loopflow_markers() {
        assert_eq!(
            visible_text(
                "Ship it\n\n<!-- loopflow-requester:\"Jack\" -->\n\n<!-- loopflow-steer:1 -->"
            ),
            "Ship it"
        );
        assert_eq!(visible_text("<!-- other --> kept"), "<!-- other --> kept");
    }

    #[test]
    fn team_gids_read_from_urls_and_bare_ids() {
        assert_eq!(team_gid("1209876543210"), "1209876543210");
        assert_eq!(
            team_gid("https://app.asana.com/0/team/1209876543210/overview"),
            "1209876543210"
        );
        assert_eq!(
            team_gid("https://app.asana.com/1/1100000000000001/team/1209876543210/all"),
            "1209876543210"
        );
    }
}
