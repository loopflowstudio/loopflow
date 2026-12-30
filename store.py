from pathlib import Path
import re
def edit(p,*pairs):
 p=Path(p)
 s=p.read_text()
 for a,b in pairs:
  assert a in s,a
  s=s.replace(a,b,1)
 p.write_text(s)
edit('rust/loopflow-model/src/plan.rs',('&repository_id)','repository_id)'))
edit('rust/loopflow-model/src/durable.rs',('/// One selected plan','''impl std::borrow::Borrow<str> for RepositoryId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

/// One selected plan'''))
D=Path('rust/loopflow-storage/src')
def sql(name,*pairs):edit(D/'sqlite'/(name+'.rs'),*pairs)
edit(D/'test_fixture.rs',('[path],\n            |row| row.get::<_, String>(0),','[path],\n            |row| row.get(0),'),('return RepositoryId::from_raw(id);','return id;'))
edit(D/'sqlite.rs',('selector.id()', 'selector.input'))
p=D/'work/ancestry.rs'
s=p.read_text()
s=re.sub(r'if let Some\(id\) = select_exact\(conn, (.*?), selector.id\(\)\)\? \{\n        return Ok\(Some\(id\)\);',r'''if let Some(exact) = &selector.exact_id {
        if let Some(id) = select_exact(conn, \1, exact)? {
            return Ok(Some(id));
        }''',s)
s=s.replace('selector.id()', 'selector.input').replace('select_below(conn, None, root,','select_below(conn, None, WorkId::personal_root(),').replace('let repository = repository.as_str();\n    let scope','let root = repository;\n    let repository = root.as_str();\n    let scope').replace('select_path(conn, repository,','select_path(conn, root,').replace('fn select_path(\n    conn: &Connection,\n    repository: &str','fn select_path(\n    conn: &Connection,\n    root: &RepositoryId').replace('    // Printed paths','    let repository = root.as_str();\n    // Printed paths').replace('Some(repository), repository, address','Some(repository), root.into(), address').replace('parent?.as_str(), address','parent?, address').replace('    id: &str,\n) -> StoreResult<Option<WorkId>> {\n    Ok(conn','    id: &WorkId,\n) -> StoreResult<Option<WorkId>> {\n    Ok(conn')
s=re.sub(r'    parent: &str,(\n    address: &str,.*?\{)\n    let mut parent =\n.*?;','    mut parent: WorkId,\\1',s,flags=re.S)
p.write_text(s)
sql('work_memories',('let owner = owner.map_or(self.id.as_str(), WorkId::as_str);','let root;\n        let owner = owner.unwrap_or_else(|| { root = WorkId::from(self.id); &root });'.replace('owner.unwrap_or_else(|| { root = WorkId::from(self.id); &root });','match owner { Some(id) => id, None => { root = WorkId::from(self.id); &root } };')))
sql('work_tree',('''None => WorkId::parse(root.as_str())
            .map(Some)
            .map_err(|error| StoreError::InvalidData(error.to_string())),''','None => Ok(Some(root.into())),'))
sql('children',('selector.id()', 'selector.exact_id.as_ref()'),('''.map(|id| WorkId::parse(id.as_str()))
            .transpose()?''','.map(WorkId::from)'))
sql('scope_defaults',('wave: Option<String>,','wave: Option<WaveId>,'),('repository: Option<String>,','repository: Option<RepositoryId>,'),('wave.as_deref()).or(repository.as_deref()', 'wave.as_ref().map(WaveId::as_str)).or(repository.as_ref().map(RepositoryId::as_str)'),('let id = WaveId::parse(&id).map_err(|error| StoreError::InvalidData(error.to_string()))?;',''),('RepositoryId::from_raw(repository)','repository'),('[project.as_str()],\n                |row| row.get::<_, String>(0)','[project],\n                |row| row.get(0)'),('wave: Option<String>,','wave: Option<WaveId>,'),('Some(repository.to_string())','Some(repository.clone())'),('Some(wave.to_string())','Some(wave.clone())'),('(repository, project): (String, Option<String>)','(repository, project): (RepositoryId, Option<ProjectId>)'),('&RepositoryId::from_raw(repository)','&repository'),('project.as_deref().map(ProjectId::from_raw).as_ref()','project.as_ref()'),('Some(repository.to_string())','Some(repository.clone())'),('wave.map(ToString::to_string)','wave.cloned()'),('wave, Some(repository), Some(work.as_str())','wave, repository, Some(work.as_str())'),('''DefaultScope::Wave(
                        WaveId::parse(&id)
                            .map_err(|error| StoreError::InvalidData(error.to_string()))?,
                    )''','DefaultScope::Wave(row.get(0)?)'),('RepositoryId::from_raw(&id)','row.get(0)?'))
sql('usage_rollups',('selected.query_map([], |row| row.get::<_, String>(0))','selected.query_map([], |row| row.get::<_, RepositoryId>(0))'),('repositories.get_mut(&id)','repositories.get_mut(id.as_str())'),('RepositoryId::from_raw(id)','id'))
sql('plan_carriers',('let repositories = repos\n            .query_map([], |row| {\n                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))','let repositories = repos\n            .query_map([], |row| {\n                Ok((row.get::<_, String>(0)?, row.get(1)?))'),('loopflow_model::durable::RepositoryId::from_raw(id)','id'),('RepositoryId::from_raw("repo_11111111111111111111111111111111")','RepositoryId::parse("repo_11111111111111111111111111111111").unwrap()'),('RepositoryId::from_raw(&repo)','RepositoryId::parse(&repo).unwrap()'),('assert_eq!(held(&wave.parse().unwrap()).1, external);','''let legacy: String = conn.query_row("SELECT external_project_id FROM projects WHERE wave_id=?1", [wave], |row| row.get(0)).unwrap();
            assert_eq!(legacy, external);'''))
for p in D.rglob('*.rs'):
 s=p.read_text()
 t=re.sub(r'row\s*\.get::<_, Option<String>>\((\d+)\)\?\s*\.map\((?:Repository|Project)Id::from_raw\)',r'row.get(\1)?',s)
 t=re.sub(r'\b(?:Repository|Project)Id::from_raw\((r(?:ow)?).get::<_, String>\((\d+)\)\?\)',r'\1.get(\2)?',t)
 t=re.sub(r'loopflow_model::durable::RepositoryId::parse\(&row.get::<_, String>\((\d+)\)\?\)\s*.map_err\(\|error\| invalid_column\(\d+, error\)\)\?',r'row.get(\1)?',t)
 if t!=s:p.write_text(t)
