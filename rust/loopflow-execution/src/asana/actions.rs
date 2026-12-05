//! Asana's half of the tracker queue. A Task is an Asana task addressed by its
//! Loopflow uuid (`external:<uuid>`); a Wave Project is mirrored once, when it
//! is created. Project edits and order have no Asana form
//! and retire with a reason.

use std::path::Path;

use reqwest::Method;
use serde_json::{json, Value};

use super::{completed, rich_text, AsanaClient, Task, IDENTITY_LABEL};
use crate::ops::tracker::{
    creation_id, ingest_project, ingest_task, issue_project, message, now, observed_task,
    opening_state, remote_parent, remote_project, remote_task, repository_scope, target_state,
    value, values, visible_text, MutationReply, Sent, TrackerError,
};
use crate::ops::OpsResult;
use crate::store::Store;
use loopflow_model::durable::{ProjectId, TaskId};
use loopflow_model::plan::WorkValue;
use loopflow_storage::planning::rules::Observed;
use loopflow_storage::planning::TrackerProject;
use loopflow_storage::planning_sync::TrackerKind;
use loopflow_storage::sqlite::tracker_actions::{ActionKind, ActionOwner, TaskLink, TrackerAction};
use loopflow_storage::work::project::Project;

const PROJECT_EDITS: &str =
    "Asana mirrors a Project when it is created; later Project edits stay local";

impl AsanaClient {
    pub(crate) async fn send_action(
        &self,
        store: &Store,
        repo: &Path,
        action: &TrackerAction,
    ) -> Sent {
        let sent = match (&action.owner, action.kind) {
            (ActionOwner::Task(task), ActionKind::Create) => {
                self.create_task(store, repo, task, action).await
            }
            (ActionOwner::Task(task), ActionKind::Field) => {
                self.task_field(store, task, action).await
            }
            (ActionOwner::Task(task), ActionKind::State) => self.state(store, task, action).await,
            (ActionOwner::Task(task), ActionKind::Comment) => {
                self.task_comment(store, task, action).await
            }
            (ActionOwner::Task(task), ActionKind::Delete) => self.delete(store, task).await,
            (ActionOwner::Task(task), ActionKind::Link) => match action.task_link() {
                Some(TaskLink::Pr { url }) => self.pr_link(store, task, &url, action).await,
                _ => Ok(Sent::Unsupported(
                    "Asana has no follow-up relations; the follow-up stays a comment".into(),
                )),
            },
            (ActionOwner::Project(_), _) => Ok(Sent::Unsupported(PROJECT_EDITS.into())),
            (owner, kind) => Ok(Sent::Unsupported(format!(
                "Asana carries no {} action for {owner:?}",
                kind.as_str()
            ))),
        };
        sent.unwrap_or_else(|error| Sent::Rejected(error.to_string()))
    }

    pub(crate) async fn look_action(
        &self,
        store: &Store,
        repo: &Path,
        action: &TrackerAction,
    ) -> Result<Option<Observed>, String> {
        let observed = match (&action.owner, action.kind) {
            (ActionOwner::Task(task), ActionKind::Create) => {
                self.look_task(
                    store,
                    repo,
                    &creation_id(task.as_str()).map_err(|e| e.to_string())?,
                )
                .await
            }
            (ActionOwner::Task(task), ActionKind::Comment) => {
                self.look_comments(store, task, action).await
            }
            (ActionOwner::Task(task), _) => match remote_task(store, task).await {
                Ok(external) => self.look_task(store, repo, &external).await,
                Err(error) => Err(error),
            },
            _ => Err(message(PROJECT_EDITS)),
        };
        observed.map_err(|error| error.to_string())
    }

    // ---- Sends ----

    async fn create_task(
        &self,
        store: &Store,
        repo: &Path,
        task: &TaskId,
        action: &TrackerAction,
    ) -> OpsResult<Sent> {
        let id = creation_id(task.as_str())?;
        let mut data = json!({"external": {"gid": id}});
        let mut projects = vec![self.project().await.map_err(message)?.to_string()];
        if let Some(project) = issue_project(store, task, TrackerKind::Asana).await? {
            projects.push(self.mirrored_gid(&project).await?);
        }
        for value in values(action)? {
            match value {
                WorkValue::TaskParent(parent) => {
                    if let Some(parent) = remote_parent(store, parent.as_deref()).await? {
                        // Asana takes a parent by its own id, not Loopflow's.
                        let held: Task = match self
                            .send(Method::GET, &format!("/tasks/external:{parent}"), None)
                            .await
                        {
                            Ok(held) => held,
                            Err(error) => return Ok(Sent::failed(TrackerError::from(error))),
                        };
                        data["parent"] = json!(held.gid);
                    }
                }
                value => fields(&mut data, &value),
            }
        }
        let state = opening_state(store, task).await?;
        data["completed"] = json!(completed(&state).map_err(message)?);
        data["projects"] = json!(projects);
        let created: Task = match self.send(Method::POST, "/tasks", Some(data)).await {
            Ok(created) => created,
            Err(error) => return Ok(Sent::failed(TrackerError::from(error))),
        };
        let item = self.issue_unchecked(&id, created).await.map_err(message)?;
        ingest_task(store, repo, &item, None, now()).await?;
        Ok(Sent::acknowledged(item.revision, Some(item.id)))
    }

    /// Mirror `project` as a team project and bind it. Asana takes no caller
    /// id, so a create whose reply was lost shows only as a team project whose
    /// footer names the Project: one found is bound instead of made again.
    pub(crate) async fn create_project(
        &self,
        store: &Store,
        repo: &Path,
        project: &Project,
    ) -> OpsResult<()> {
        let id = creation_id(project.id.as_str())?;
        let revision = match self.project_revision(&id).await.map_err(message)? {
            Some(revision) => revision,
            None => {
                let footer = format!("{IDENTITY_LABEL} {id}");
                let summary = project.summary.trim();
                let notes = if summary.is_empty() {
                    footer
                } else {
                    format!("{summary}\n\n{footer}")
                };
                let created: super::Project = self
                    .send(
                        Method::POST,
                        &format!("/teams/{}/projects", self.team),
                        Some(
                            json!({"name": project.name, "html_notes": rich_text::to_html(&notes)}),
                        ),
                    )
                    .await
                    .map_err(|error| message(TrackerError::from(error)))?;
                created.modified_at
            }
        };
        let mirrored = TrackerProject {
            id,
            revision,
            slug: loopflow_storage::planning::project_slug(&project.name),
            name: project.name.clone(),
            summary: project.summary.clone(),
            description: Some(project.description.clone()),
            status: project.status,
            url: None,
            team_ids: vec![repository_scope(repo)?],
        };
        ingest_project(
            store,
            project.wave_id.clone(),
            mirrored,
            now(),
            loopflow_storage::planning_sync::TrackerKind::Asana,
        )
        .await
    }

    async fn task_field(
        &self,
        store: &Store,
        task: &TaskId,
        action: &TrackerAction,
    ) -> OpsResult<Sent> {
        let external = remote_task(store, task).await?;
        let path = format!("/tasks/external:{external}");
        let updated: Result<Task, super::AsanaFailure> = match value(action)? {
            WorkValue::TaskParent(_) => {
                return Ok(Sent::Unsupported(
                    "Asana keeps the parent a task was created under".into(),
                ))
            }
            WorkValue::TaskProject(project) => {
                let target = match project {
                    Some(project) => Some(self.mirrored(store, &project).await?),
                    None => None,
                };
                let current: Task = match self.send(Method::GET, &path, None).await {
                    Ok(current) => current,
                    Err(error) => return Ok(Sent::Rejected(TrackerError::from(error).to_string())),
                };
                match self.set_project(&current, target).await {
                    Ok(()) => self.send(Method::GET, &path, None).await,
                    Err(error) => return Ok(Sent::failed(error)),
                }
            }
            value => {
                let mut data = json!({});
                fields(&mut data, &value);
                self.send(Method::PUT, &path, Some(data)).await
            }
        };
        match updated {
            Ok(updated) => {
                let revision = Some(updated.modified_at.clone());
                let reply = self
                    .issue_unchecked(&external, updated)
                    .await
                    .inspect_err(
                        |error| tracing::debug!(%error, "Asana field reply could not be projected"),
                    )
                    .ok()
                    .map(|item| MutationReply::Task(Box::new(item), None));
                Ok(Sent::Acknowledged {
                    revision,
                    remote_id: Some(external),
                    reply,
                })
            }
            Err(error) => Ok(Sent::failed(TrackerError::from(error))),
        }
    }

    /// Asana has open and completed tasks; a canceled Task is closed there too.
    async fn state(&self, store: &Store, task: &TaskId, action: &TrackerAction) -> OpsResult<Sent> {
        let external = remote_task(store, task).await?;
        let target = target_state(action)?;
        match self.set_state(&external, &target).await {
            Ok(item) => Ok(Sent::acknowledged(item.revision, Some(item.id))),
            Err(error) => Ok(Sent::failed(error)),
        }
    }

    /// Asana stories carry no caller identity: a comment showing ours is ours.
    async fn task_comment(
        &self,
        store: &Store,
        task: &TaskId,
        action: &TrackerAction,
    ) -> OpsResult<Sent> {
        let external = remote_task(store, task).await?;
        let body = action
            .comment_body()
            .ok_or_else(|| message("comment action holds no body"))?;
        match self
            .sync_comment(&external, &super::comment_markdown(&visible_text(body)))
            .await
        {
            Ok(()) => Ok(Sent::acknowledged(None, action.subject.clone())),
            Err(error) => Ok(Sent::failed(error)),
        }
    }

    /// One comment per PR state: Asana keeps no id of ours, so a comment
    /// with the same text already there is this one.
    async fn pr_link(
        &self,
        store: &Store,
        task: &TaskId,
        url: &str,
        action: &TrackerAction,
    ) -> OpsResult<Sent> {
        let external = remote_task(store, task).await?;
        let number = &action.value["number"];
        let state = action.value["state"].as_str().unwrap_or("Open");
        let body = format!("[GitHub PR #{number}]({url}) — {state}");
        match self
            .sync_comment(&external, &super::comment_markdown(&body))
            .await
        {
            Ok(()) => Ok(Sent::acknowledged(None, None)),
            Err(error) => Ok(Sent::failed(error)),
        }
    }

    async fn delete(&self, store: &Store, task: &TaskId) -> OpsResult<Sent> {
        let external = remote_task(store, task).await?;
        match self.delete_task(&external).await {
            Ok(()) => Ok(Sent::acknowledged(None, Some(external))),
            Err(error) => Ok(Sent::failed(error)),
        }
    }

    /// The Asana project gid mirroring Loopflow Project `project`.
    async fn mirrored(&self, store: &Store, project: &str) -> OpsResult<String> {
        let project = ProjectId::parse(project).map_err(message)?;
        let id = remote_project(
            store,
            &project,
            loopflow_storage::planning_sync::TrackerKind::Asana,
        )
        .await?;
        self.mirrored_gid(&id).await
    }

    async fn mirrored_gid(&self, id: &str) -> OpsResult<String> {
        self.wave_project(id)
            .await
            .map_err(message)?
            .map(|project| project.gid)
            .ok_or_else(|| {
                message(format!(
                    "Asana team {} has no project for Loopflow Project {id}",
                    self.team
                ))
            })
    }

    // ---- Looks ----

    async fn look_task(
        &self,
        store: &Store,
        repo: &Path,
        external: &str,
    ) -> OpsResult<Option<Observed>> {
        let Some(item) = self.task(external).await.map_err(message)? else {
            return Ok(None);
        };
        ingest_task(store, repo, &item, None, now()).await?;
        Ok(Some(
            observed_task(store, repo, TrackerKind::Asana, &item).await?,
        ))
    }

    async fn look_comments(
        &self,
        store: &Store,
        task: &TaskId,
        action: &TrackerAction,
    ) -> OpsResult<Option<Observed>> {
        let external = remote_task(store, task).await?;
        let claimed = action
            .comment_body()
            .map(|body| super::comment_markdown(&visible_text(body)));
        let event = self.fetch_issue(&external).await.map_err(message)?;
        let mut comments = Vec::new();
        for comment in event.comments {
            if Some(&comment.body) == claimed.as_ref() {
                comments.extend(action.subject.clone());
            }
            comments.push(comment.body);
        }
        Ok(Some(Observed {
            revision: Some(event.revision),
            comments,
            ..Observed::default()
        }))
    }
}

/// The Asana task field a Task value sets; Project membership is separate.
fn fields(data: &mut Value, value: &WorkValue) {
    match value {
        WorkValue::TaskTitle(title) => data["name"] = json!(title),
        WorkValue::TaskDescription(description) => {
            data["html_notes"] = json!(rich_text::to_html(
                description.as_deref().unwrap_or_default()
            ))
        }
        WorkValue::TaskAssignee(assignee) => data["assignee"] = json!(assignee),
        WorkValue::TaskDueDate(due) => data["due_on"] = json!(due),
        _ => {}
    }
}
