import pathlib, re, subprocess, difflib
def normalize(t):
 t=re.sub(r'(?m)^ *(?:pub(?:\([^)]*\))? )?use [^;]+;','',t)
 t=t.replace('pub type TaskId = crate::id::WorkId;', '')
 t=re.sub(r'\b(?:loopflow_execution|loopflow_storage|loopflow_model|crate)::(?:durable|work::task|id)::(?:TaskId|WorkId)\b','WorkId',t)
 t=re.sub(r'\bTaskId\b','WorkId',t)
 return re.sub(r',(?=[)}\]])','',re.sub(r'\s+','',t))
paths=subprocess.check_output(['git','diff','--name-only','HEAD']).decode().splitlines()
for f in paths:
 a=normalize(subprocess.check_output(['git','show','HEAD:'+f]).decode())
 b=normalize(pathlib.Path(f).read_text())
 if a!=b:
  p=next((i for i,(l,r) in enumerate(zip(a,b)) if l!=r),min(len(a),len(b)))
  print(f,a[p-30:p+70],b[p-30:p+70])
print('Compared',len(paths),'files')
