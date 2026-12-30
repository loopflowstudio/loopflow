from pathlib import Path
import re
for f in Path('rust').rglob('*.rs'):
 s=old=f.read_text()
 if 'TaskId::from' not in s: continue
 s=s.replace('TaskId::from(', 'TaskId::from_issue_uuid(')
 s=re.sub(r'(?:loopflow_model::durable::)?TaskId::from_raw\(([a-z]+)\.get::<_, String>\(([^)]+)\)\?\)',r'\1.get::<_, TaskId>(\2)?',s)
 s=re.sub(r'([a-z]+)\.get::<_, Option<String>>\(([^)]+)\)\?\.map\(TaskId::from_raw\)',r'\1.get::<_, Option<TaskId>>(\2)?',s)
 s=re.sub(r'([a-z]+)\.get::<_, String>\(([^)]+)\)\.map\(TaskId::from_raw\)',r'\1.get::<_, TaskId>(\2)',s)
 s=re.sub(r'Ok\(((?:row|r)\.get::<_, (?:Option<)?TaskId>+\([^)]+\))\?\)',r'\1',s)
 s=re.sub(r'TaskId::from_raw\(("[^"]+"|TASK|\*t|created\["task"\]\["id"\].as_str\(\).unwrap\(\))\)',r'TaskId::parse(\1).unwrap()',s)
 s=re.sub(r'&(?:loopflow_model::durable::)?TaskId::from_raw\(\s*([\w.]+)\.as_str\(\),?\s*\)',r'&\1',s)
 s=re.sub(r'(?:loopflow_model::durable::)?TaskId::from_raw\(\s*([\w.]+)\.as_str\(\),?\s*\)',r'\1.clone()',s)
 if old!=s:f.write_text(s)
