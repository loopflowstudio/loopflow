from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
import hashlib,json,os,signal,sqlite3,subprocess as sp,sys,tempfile,time,shutil,socket,contextlib
src=Path('target/debug/lf').resolve()
tmp=tempfile.TemporaryDirectory(dir='/tmp',prefix='lfqa-')
root=Path(tmp.name).resolve()
lf=root/'lf'
shutil.copy2(src,lf)
home=root/'private'
repo=root/'repo'
home.mkdir()
repo.mkdir()
env={'HOME':str(root),'LF_HOME':str(home),'LF_BIN':str(lf),'PATH':f'{root}:/usr/bin:/bin','SHELL':'/bin/sh','USER':'qa'}
kw=dict(cwd=repo,env=env,stdin=sp.DEVNULL)
def cmd(args,ok=True):
    p=sp.run([lf,*args.split()],**kw,capture_output=True,text=True,timeout=40)
    if ok is not None and (p.returncode==0)!=ok:raise RuntimeError(args,p.returncode,p.stdout[:350],p.stderr[:500])
    return p.stdout if not p.returncode else p.stderr+p.stdout
def status():
    return json.loads(cmd('server status'))
def pids():
    cmdline=f'{lf} server run'
    ps=sp.check_output(['/bin/ps','-axww','-o','pid=,command='],text=True)
    return [int(pair[0]) for l in ps.splitlines() if len(pair:=l.split(None,1))==2 and pair[1]==cmdline]
def stop():
    for pid in pids():
        os.kill(pid,signal.SIGTERM)
    for i in range(100):
        if not pids():break
        time.sleep(.1)
    assert not pids()
    assert not status()['listening'],status()
def git(*args):
    sp.run(['git',*args],**kw,capture_output=True,check=True)
git('init','-b','main')
git('config','user.name','QA')
git('config','user.email','qa@example.invalid')
git('commit','--allow-empty','-m','first')
git('remote','add','origin',str(root/'qa.git'))
db=home/'loopflow.db'
hist=home/'history.db'
marker=home/'verification-hold'
def hashes():
    return {p.name:hashlib.sha256(p.read_bytes()).hexdigest()[:14] for p in home.glob('*.db*') if p.name.endswith('.db') or (p.name.endswith('-wal') and p.stat().st_size)}
def sql(path,s):
    with contextlib.closing(sqlite3.connect(path)) as c:
        c.executescript(s)
def read(a):
    s=cmd(a+' --json')
    d=json.loads(s)
    if a=='machine state':assert d[0]['reading']['kind']=='live',s[:500]
    if a=='work ls':assert 'Orchard' in s,s[:300]
    if a=='machine doctor':assert [(c['name'],c['status']) for c in d['checks']]==[('store','ok'),('verification-hold','warn')],d
    return len(s)
commands=['machine doctor','work ls','machine state','ready','session ls','worktree ls','config show']
def check():
    before=hashes()
    with ThreadPoolExecutor(6) as t:
        sizes=list(t.map(read,commands*3))
    assert before==hashes(),(before,hashes())
    print('21 concurrent reads HTTP-free, bytes',sizes[:7],hashes())
def main():
    print(cmd('--version').strip())
    for a in ['help hol','help holder','help holde']:
        print(a,cmd(a,None).strip()[:125])
    print('before',status())
    print('create',cmd('work create --title Orchard --json')[:125])
    print('after create',status(),pids(),hashes())
    stop()
    assert hist.stat().st_size>0
    template=root/'template.db'
    hist.rename(template)
    assert not hist.exists()
    assert 'Orchard' in cmd('work ls --json')
    assert not hist.exists()
    sock=Path(status()['socket'])
    with socket.socket(socket.AF_UNIX) as s:s.bind(str(sock))
    cmd('server hold')
    assert marker.exists() and not status()['listening']
    print('stale socket stayed stopped')
    for n in range(2):
        child=sp.Popen([lf,'server','run'],**kw,stdout=sp.DEVNULL,stderr=sp.DEVNULL)
        try:
            for i in range(300):
                s=status()
                if s['ready']:break
                assert child.poll() is None
                time.sleep(.1)
            assert s['ready'] and s['revision']==json.loads(cmd('server describe --json'))['x-revision']
            assert s['executable_sha256']==hashlib.sha256(lf.read_bytes()).hexdigest()
            print('held',s['instance'],s['revision'],pids())
            cmd('server hold')
            assert status()['instance']==s['instance']
            if n==0:
                check()
                assert not hist.exists()
                hist.touch()
                check()
                assert hist.stat().st_size==0
                inode=hist.stat().st_ino
                shutil.copyfile(template,hist)
                assert hist.stat().st_ino==inode
                sql(hist,"""DROP INDEX IF EXISTS turns_usage; PRAGMA user_version=6;
                WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<50000)
                INSERT INTO turns(session_id,provider_thread,provider_turn,input_tokens) SELECT 's','thread',n,123 FROM seq;""")
                baseline=hashes()
                print('initialized in place',hist.stat().st_size,'bytes')
            else: assert previous!=s['instance']
            previous=s['instance']
            check()
            for a in ['ready --subscribe --json','work create --title Blocked --json']:
                err=cmd(a,False)
                print(a,err.strip()[:160])
                assert 'lf server resume' in err
            assert 'Blocked' not in cmd('work ls --json')
            assert not sp.run(['/usr/sbin/lsof','-nP','-a','-p',str(child.pid),'-i'],capture_output=True).stdout
        finally:
            child.terminate()
            child.wait(timeout=15)
        assert not sock.exists() and baseline==hashes()
    cmd('server resume')
    s=status()
    print('resumed',s['instance'],pids())
    assert s['ready'] and s['instance']!=previous and not marker.exists()
    assert 'After' in cmd('work create --title After --json')
    cmd('server resume')
    assert status()['instance']==s['instance']
    stop()
    print('stopped',pids(),hashes())
    assert not sock.exists()
    hist.unlink()
    sql(db,"INSERT INTO schema_migrations(version,applied_at,reader_floor) VALUES ('qa_future',4000000000,'qa_future');")
    cmd('server hold')
    before=hashes()
    for a in ['session ls --json','work ls --json','machine doctor --json']:
        err=cmd(a,False)
        print(a,err[:150])
        assert 'qa_future' in err
    assert before==hashes() and not hist.exists()
try: main()
finally:
    stop()
    tmp.cleanup()
