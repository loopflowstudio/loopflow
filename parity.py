import gzip, sys, subprocess as sp, tempfile, shutil, os, json, sqlite3, secrets, pathlib
from pathlib import Path
def run(*args,**kw):
 return sp.check_output(args,stdin=sp.DEVNULL,timeout=420,**kw)
def copy(home,machine):
 db=home/'loopflow.db'
 if machine=='laptop':
  run('sqlite3',f'file:{Path.home()}/.lf/loopflow.db?mode=ro','.timeout 5000',f'.backup {db}')
 else:
  ssh=['ssh','-o','BatchMode=yes','mini-heart']
  remote=run(*ssh,'mktemp -d /tmp/lf-6a74fe.XXXXXX').decode().strip()
  assert remote.startswith('/tmp/lf-6a74fe.') and remote.split('.')[-1].isalnum()
  try:
   run(*ssh,f'sqlite3 "file:$HOME/.lf/loopflow.db?mode=ro" ".timeout 5000" ".backup {remote}/loopflow.db"')
   compressed=run(*ssh,f'gzip -1c {remote}/loopflow.db')
   db.write_bytes(gzip.decompress(compressed))
  finally:run(*ssh,f'rm -f {remote}/loopflow.db && rmdir {remote}')
 return db
def find_states(o):
 if isinstance(o,dict):
  if 'works' in o and 'read_at' in o: yield o
  else:
   for item in o.values():yield from find_states(item)
 if isinstance(o,list):
  for item in o:yield from find_states(item)
def check(machine):
 with tempfile.TemporaryDirectory(prefix='lf6a74fe-',dir='/tmp') as tmp:
  db=copy(Path(tmp),machine)
  conn=sqlite3.connect(db)
  cwd=Path.cwd()
  if machine=='mini':
   cwd=Path(tmp).resolve()/'repo'
   run('git','init','-q',str(cwd))
   repo='repo_30115cfb3a8ecb51494082029703a1fa'
   machine_id=conn.execute('select id from machines where is_local').fetchone()[0]
   assert machine_id.startswith('home_') and '/' not in machine_id
   locator=cwd/'.git'/'loopflow'/machine_id/'loopflow-repository'
   locator.parent.mkdir(parents=True)
   locator.write_text(repo+'\n')
   conn.execute('update repository_plans set repo=? where id=?',(str(cwd),repo))
  marker=secrets.token_hex(10)
  rev=100000000+secrets.randbelow(10000000)
  conn.execute("update tasks set issue_title=? || coalesce(issue_title,'') where repository_id=? and id<>repository_id",(marker,'repo_30115cfb3a8ecb51494082029703a1fa'))
  conn.execute("update store_revisions set revision=? where domain='planning'",(rev,))
  conn.commit()
  print(machine,'tasks',conn.execute('select count(*) from tasks').fetchone()[0],flush=True)
  conn.close()
  env={k:v for k,v in os.environ.items() if not k.startswith('LF_')}
  env['LF_HOME']=tmp
  results=[]
  for binary in (shutil.which('lf'),str(Path('target/debug/lf').absolute())):
   state=json.loads(run(binary,'machine','state','--json',env=env))
   states=list(find_states(state))
   print(binary,'state',[(s['read_at'],len(s['works'])) for s in states],flush=True)
   if not states: print('state structure',state.keys(),[str(m['reading'])[:450] for m in state['machines']])
   local=[s for s in states if s['read_at']['planning']==rev]
   assert len(local)==1
   works=run(binary,'work','ls','--json',env=env,cwd=cwd)
   rows=json.loads(works)
   print(binary,'work ls',len(rows),'marker present',marker.encode() in works,flush=True)
   assert marker.encode() in works
   results.append((sorted(w['work_id'] for w in local[0]['works']),sorted(w['task']['id'] for w in rows)))
  assert results[0]==results[1]
  print(machine,'IDs match',flush=True)
for machine in sys.argv[1:] or ['laptop','mini']:check(machine)
