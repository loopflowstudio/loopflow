from pathlib import Path
base=Path('rust/loopflow-execution/src')
def edit(name,*changes):
 p=base/(name+'.rs')
 s=p.read_text()
 for a,b in changes:
  assert a in s,a
  s=s.replace(a,b)
 p.write_text(s)
edit('engine/steer',('TaskId::from_raw(id)','TaskId::parse(id).unwrap()'))
edit('ops/tracker',('loopflow_model::durable::TaskId::from_raw(parent)','loopflow_model::id::WorkId::parse(parent).map_err(message)?'))
edit('ops/tracker/drain',('''Some(ActionOwner::Task(
                loopflow_model::durable::TaskId::from_raw(parent),
            ))''','loopflow_model::id::WorkId::parse(&parent).ok().map(ActionOwner::Task)'))
edit('ops/machine_state',('BTreeMap, ',''),('BTreeMap<Option<String>', 'HashMap<Option<WorkId>'),('BTreeMap::new()', 'HashMap::new()'),('Some(work.to_string())','Some(work.clone())'),('Some(work.work.to_string())','Some(work.work.clone())'),('.map(|work| TaskId::from_raw(work.clone()))','.cloned()'),('let work = session.work.map(String::from);\n        sessions.entry(work)','sessions.entry(session.work)'),('let task = work.clone();\n    let facts = store.work_execution_facts(task)?;', 'let facts = store.work_execution_facts(work.clone())?;'))
edit('ops/task',('''&loopflow_model::durable::TaskId::from_raw(
                            work.id.to_string(),
                        )''','&work.id'))
edit('ops/linear/planning_action_tests',('''TaskId::from_raw(
                    conn.query_row(
                        "SELECT id FROM tasks WHERE issue_title=?1",
                        [title],
                        |row| row.get::<_, String>(0),
                    )
                    .unwrap(),
                )''','''conn.query_row(
                        "SELECT id FROM tasks WHERE issue_title=?1",
                        [title],
                        |row| row.get::<_, TaskId>(0),
                    )
                    .unwrap()'''))
p=base/'store/mod.rs'
s=p.read_text().replace('(owner.task, owner.completed','(owner.task.to_string(), owner.completed')
for i,key in enumerate(('abandoned','done','running','unplaced'),1):
 new=f'task_{i:032x}'
 s=s.replace(f"('{key}',",f"('{new}',").replace(f'"{key}".into(),',f'"{new}".into(),').replace("WHERE id='done';",f"WHERE id='{new}';" if key=='done' else "WHERE id='done';").replace('owner.task == "done"',f'owner.task.as_str() == "{new}"' if key=='done' else 'owner.task == "done"')
p.write_text(s)
base=Path('rust/loopflow/src/lf/commands')
edit('work_route',('&TaskId::from_raw(&id)','&work.id'))
for f,field in [('tracker','id'),('waves','parent'),('run','work')]:
 edit(f,(f'loopflow_model::durable::TaskId::from_raw({field})',f'loopflow_model::id::WorkId::parse({field})?'))
edit('page/build',('loopflow_storage::work::task::TaskId::from_raw(raw)','loopflow_model::id::WorkId::parse(raw).ok()?'))
edit('../../../tests/task_list_cli',('TaskId::from_raw(format!("task_{}", key.simple()))','TaskId::from_issue_uuid(key)'),('TaskId::from_raw(id)','TaskId::parse(id).unwrap()'))
