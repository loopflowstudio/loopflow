from pathlib import Path
s=Path('rust/loopflow-storage/src')
p=s/'work/task/mod.rs'
t=p.read_text().replace('pub struct TaskPr {\n    pub id: TaskPrId,\n    pub task_id: TaskId,','pub struct TaskPr<Owner = TaskId> {\n    pub id: TaskPrId,\n    pub task_id: Owner,').replace('impl TaskPr {','impl<Owner> TaskPr<Owner> {')
p.write_text(t)
p=s/'sqlite/machine_state.rs'
t=p.read_text().replace('/// A live Workspace with the PR','/// A Workspace can publish a PR before it belongs to any Work.\npub type WorkspacePr = TaskPr<Option<TaskId>>;\n\n/// A live Workspace with the PR').replace('pub pr: Option<TaskPr>,','pub pr: Option<WorkspacePr>,').replace('        assert!(loose.primary_run_id.is_none());','        assert_eq!(loose.pr.as_ref().unwrap().task_id, None);\n        assert!(loose.primary_run_id.is_none());')
p.write_text(t)
p=s/'sqlite/workspaces.rs'
t=p.read_text().replace('HashMap<WorkspaceId, TaskPr>>','HashMap<WorkspaceId, super::machine_state::WorkspacePr>>').replace('    let columns = TASK_PR_COLUMNS.replacen("task_id", "COALESCE(task_id,workspace_id)", 1);\n','').replace('"{columns} WHERE workspace_id IN','"{TASK_PR_COLUMNS} WHERE workspace_id IN').replace("fn map_task_pr_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskPr>","fn map_task_pr_row<Owner: rusqlite::types::FromSql>(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskPr<Owner>>").replace('task_id: row.get::<_, TaskId>(1)?,','task_id: row.get(1)?,')
p.write_text(t)
p=s/'sqlite/task_details.rs'
p.write_text(p.read_text().replace('let pr = map_task_pr_row(row)?;', 'let pr: TaskPr = map_task_pr_row(row)?;'))
p=Path('rust/loopflow-execution/src/ops/pr_resync.rs')
t=p.read_text().replace('machine_state::WorkspaceFacts','machine_state::{WorkspaceFacts, WorkspacePr}').replace('PrPhase, TaskPr, TaskPrId','PrPhase, TaskPrId').replace('let Some(github) = pr.github() else { continue };','let (Some(work), Some(github)) = (&pr.task_id, pr.github()) else { continue };').replace('attempt(db, &row, pr, github.number)','attempt(db, &row, pr, work, github.number)').replace('%pr.task_id','%work').replace('work: pr.task_id.clone(),','work: work.clone(),').replace('pr: &TaskPr)', 'pr: &WorkspacePr)').replace('row.workspace.work_id.as_ref() == Some(&pr.task_id)','pr.task_id.is_some() && row.workspace.work_id == pr.task_id')
a=t.index('fn idle(')
b=t.index('fn observe(',a)
t=t[:a]+t[a:b].replace('pr: &TaskPr,','work: &TaskId, pr: &TaskPrId,').replace('pr.task_id.clone()', 'work.clone()').replace('&pr.task_id','work').replace('current.id == pr.id','&current.id == pr')+t[b:]
t=t.replace('idle(db, &pr, repo)?','idle(db, &pr.task_id, &pr.id, repo)?')
a=t.index('fn attempt(')
t=t[:a]+t[a:].replace('pr: &TaskPr,','pr: &WorkspacePr, work: &TaskId,').replace('idle(db, pr, repo)?','idle(db, work, &pr.id, repo)?').replace('task.id != pr.task_id','&task.id != work').replace('Some(pr.task_id.clone())','Some(work.clone())').replace('&pr.task_id, &source','work, &source')
p.write_text(t)
p=Path('rust/loopflow/src/server/pr_resync.rs')
t=p.read_text().replace('use loopflow_storage::work::task::{TaskPr, TaskPrId};','use loopflow_storage::work::task::TaskPrId;').replace('        let ws = &row.workspace;', '        let Some(work) = &pr.task_id else { continue };\n        let ws = &row.workspace;').replace('task_claimed_here(&pr.task_id)','task_claimed_here(work)').replace('recorded_parent(&db, pr,','recorded_parent(&db, pr.parent_pr_id.as_ref(),').replace('(ws, pr, number, parent)','(ws, &pr.id, work, number, parent)').replace('for (ws, &pr.id, work, number, parent)','for (ws, id, work, number, parent)').replace('previous.get(&pr.id)','previous.get(id)').replace('run_command(command, &ws.path, &pr.task_id','run_command(command, &ws.path, work').replace('settled.insert(pr.id.clone(),','settled.insert(id.clone(),').replace('%pr.task_id','%work').replace('pr: &TaskPr, branch:', 'parent: Option<&TaskPrId>, branch:').replace('let Some(id) = &pr.parent_pr_id','let Some(id) = parent')
p.write_text(t)
