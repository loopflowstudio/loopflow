from pathlib import Path
base=Path('rust/loopflow-storage/src/sqlite')
def change(name, changes):
 p=base/(name+'.rs')
 lines=p.read_text().splitlines(True)
 for i,op in changes.items():
  if isinstance(i,tuple):
   a,b=i
   lines[a-1:b]=[op+'\n']+['']*(b-a)
  elif type(op)==tuple:
   assert op[0] in lines[i-1],(name,i,lines[i-1])
   lines[i-1]=lines[i-1].replace(*op)
  else:lines[i-1]=op+'\n' if op else ''
 p.write_text(''.join(lines))
typed=('String','TaskId')
change('runs',{(340,342):'        let work_id: WorkId = row.get(2)?;',346:('TaskId::from_raw(work)','work_id'),841:typed,852:('Some(work.as_str()) != task.as_deref()', 'Some(work) != task.as_ref()'),872:'        task,'})
change('task_ownership',{65:typed,89:'',301:typed,304:''})
change('workspaces',{323:typed,365:'',419:typed,433:'                &owner,'})
change('tracker_actions',{250:('from_raw(target)','parse(target).ok()?'),338:typed,345:('TaskId::from_raw(id)','id'),470:('from_raw(id)','parse(id)?'),479:typed,484:('TaskId::from_raw(task)','task'),883:typed,887:('TaskId::from_raw(id)','id'),1166:('from_raw(task)','parse(task)?')})
change('children',{178:'''    let parent_task_id = match &input.parent_task_id {
        Some(id) if id.as_str() == input.repository_id.as_str() => None,
        Some(id) => Some(id.clone()),
        None => wave_id.as_ref().map(|id| TaskId::parse(id.as_str())).transpose()?,
    };''',860:typed,(864,867):'            [id] => task_on(&snapshot, id),',2276:typed,2280:'        current = ancestor;',2398:'''    #[test]
    fn task_list_rejects_a_malformed_saved_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repository = crate::test_fixture::repository(&store, "/invalid-id");
        store.conn.lock().unwrap().execute(
            "INSERT INTO tasks(id,repository_id,issue_title,created_at,updated_at)
             VALUES ('LOO-1',?1,'Invalid',1,1)",
            [repository.as_str()],
        ).unwrap();
        assert!(matches!(
            store.list_tasks(None),
            Err(crate::StoreError::Sqlite(rusqlite::Error::FromSqlConversionFailure(..)))
        ));
    }

    #[test]'''})
change('linear_events',{786:typed,(821,824):'        let id = existing.clone().unwrap_or_else(|| TaskId::from_issue(&external));'})
change('durable',{38:typed,41:('TaskId::from_raw(id)','id')})
change('planning_sync',{104:typed,121:('remove(&task)','remove(task.as_str())'),122:('remove(&task)','remove(task.as_str())'),130:('TaskId::from_raw(task)','task')})
change('work_records',{1369:('from_raw(owner)','parse(owner)?')})
change('plan_carriers',{1415:('from_raw(id)','parse(id)?'),2297:('from_raw(work_id)','parse(work_id).unwrap()')})
change('planning_write',{(291,295):'''    let previous_identifier = if table == "tasks" && columns.contains_key("issue_identifier") {
        let task = loopflow_model::id::WorkId::parse(id)?;
        let previous = super::children::short_task_id(conn, &task)?;
        Some((task, previous))
    } else {
        None
    };''',(368,374):'''    if let Some((task, previous)) = previous_identifier {
        super::sessions::repair_task_titles_in(conn, &task, previous.as_deref())?;
    }'''})
change('creation',{264:('.map(WorkId::as_str)',''),289:('ids_in(conn, task)', 'ids_in(conn, task.as_str())'),305:'                        task,'})
change('pr_attributions',{55:('String','loopflow_model::id::WorkId'),58:'                            &id,'})
change('sessions',{(405,409):'            task_id: row.get(9)?,',(749,753):'        let task_id = row.get::<_, Option<TaskId>>(6)?;',1129:typed,1879:typed,1886:'                            id,',(1987,1991):'            task_id: task,',2187:'                TaskId::parse(&task)?, '})
change('graph_inventory',{(96,101):'                task_id: row.get("task_id")?,',229:typed,246:'                task,',405:typed,409:'                tasks.insert(task);',841:typed,847:'',866:typed,867:'',868:'            .collect::<rusqlite::Result<_>>()?;'})
change('task_work',{61:'        Ok((row.get(0)?, row.get(1)?))',(63,69):'    Ok(rows.collect::<rusqlite::Result<_>>()?)',72:typed,80:typed,146:'        Some(session) => session_task_in(conn, session.as_str()),',705:typed,(706,709):'        Ok(rows.collect::<rusqlite::Result<_>>()?)',(714,717):'        session_task_in(&conn, session)',1074:typed,(1075,1078):'        Ok(rows.collect::<rusqlite::Result<_>>()?)'})
change('../sqlite',{525:typed,603:'                let task_id = owner.task;'})
change('../session_record',{(401,407):'',435:('recorded_work_id','loopflow_model::id::WorkId::parse'),491:('recorded_work_id','loopflow_model::id::WorkId::parse')})
change('../work/task/mod',{(775,780):'    fn task_pr_id_round_trips() {'})
