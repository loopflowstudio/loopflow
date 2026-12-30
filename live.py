import sqlite3, uuid
from pathlib import Path
out=Path('.lf/scratch/live').resolve()
out.mkdir(exist_ok=True)
exec_src=Path('.lf/scratch/demo.py').read_text()
def save(name, reply):
    print(name,reply,flush=True)
    (out/(name+'.json')).write_text(json.dumps(reply))
def run(*args, cwd=None):
    cli=subprocess.run(args,cwd=cwd or home,env=env,capture_output=True,text=True,stdin=subprocess.DEVNULL,timeout=30)
    print(args[1:3],cli.returncode,cli.stdout[:260],cli.stderr.strip(),flush=True)
    return cli
def demo(ask):
    d=Path(home)/'src'/'payments'
    d.mkdir(parents=True)
    run('git','init','-b','main',cwd=d)
    run('git','-c','user.name=demo','-c','user.email=demo@example.com','commit','--allow-empty','-m','initial',cwd=d)
    res=run(lf,'work','create','Demo','--json',cwd=d)
    task=json.loads(res.stdout)['task']['id']
    db=sqlite3.connect(Path(home)/'loopflow.db')
    repo=db.execute('SELECT repository_id FROM tasks WHERE id=?',(task,)).fetchone()[0]
    def request(**op):
        return ask(dict(type='request',id=str(uuid.uuid4()),operation=op,idempotency_key=str(uuid.uuid4()) if op['kind']!='repo.path' else None))
    moved=d.with_name('moved')
    d.rename(moved)
    machine=json.loads(res.stdout)['task'].get('machine_id') or request(kind='repo.path',id=repo)['data']['machine_id']
    def checkout(name):
        reply=request(kind='run.continue',work_id=task,machine=machine,flow=None,agent=None,**{'from':None})
        save(name,reply)
        run(lf,'run',task)
        run(lf,'repo','path',repo)
    checkout('moved')
    moved.rename(d)
    d.chmod(0)
    try: checkout('unreadable')
    finally: d.chmod(0o755)
    db.execute("BEGIN IMMEDIATE")
    run(lf,'work','update',task,'--title','New name',cwd=d)
    save('edit',request(kind='work.update',work_id=task,notes='New notes',rank=None))
    db.close()
exec(exec_src.replace('settimeout(15)','settimeout(60)')[:exec_src.index("                    repo=")].replace("print(reply)","save('upgrade',reply)")+"                    demo(ask)\n"+exec_src[exec_src.index('    finally:'):])
