from pathlib import Path
import re,subprocess
files=subprocess.check_output(['git','grep','-lw','TaskId','HEAD','--','rust']).decode().splitlines()
def fix(m):
    chunk=m[0]
    if not re.search(r'\bTaskId\b',chunk):return chunk
    indent=m[1]
    def clean(u):
        s=u[0]
        if not re.search(r'\bTaskId\b',s):return s
        if s.startswith("use super::"):return s.replace("TaskId","WorkId")
        if '{' not in s:return ''
        s=re.sub(r'(?:durable::)?TaskId,\s*','',s)
        s=re.sub(r',\s*TaskId\b','',s)
        return s
    b=re.sub(r'(?:pub )?use [^;]+;',clean,chunk)
    b=re.sub(r'(?m)^ +\n','',b)
    b=b.strip('\n')
    if re.search(r'\bWorkId\b',b):return b
    def add(u):
        names=u[1].strip('{} \n,')
        return 'use loopflow_model::id::{'+names+', WorkId};'
    b,k=re.subn(r'use loopflow_model::id::(\{[^;]+\}|\w+);',add,b,count=1)
    if not k:b+=('\n' if b else '')+indent+'use loopflow_model::id::WorkId;'
    return b
for entry in files:
    p=Path(entry[5:])
    t=subprocess.check_output(['git','show',entry]).decode()
    if str(p)=='rust/loopflow-model/src/durable.rs':
        t=t.replace('pub type TaskId = crate::id::WorkId;\n\n','').replace('use crate::id::WaveId;\n\nuse crate::id::prefixed_uuid_id;', 'use crate::id::{prefixed_uuid_id, WaveId, WorkId};')
    if str(p)=='rust/loopflow-execution/src/durable.rs':
        t='use loopflow_model::id::WorkId;\n'+t
    t=re.sub(r'(?m)^( *)((?:pub )?use [^;]+;)(?:\n\1(?:pub )?use [^;]+;)*',fix,t)
    t=re.sub(r'\b(?:loopflow_execution|loopflow_storage|loopflow_model|crate)::(?:durable|work::task)::TaskId\b','loopflow_model::id::WorkId',t)
    t=re.sub(r'\bTaskId\b','WorkId',t)
    p.write_text(t)
