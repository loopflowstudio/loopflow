import subprocess as sp, json, os, time, tempfile, pathlib,hashlib
lf=pathlib.Path('target/debug/lf').absolute()
probe=pathlib.Path('docs/dev/cutover-verification.md').read_text().split("<<'PYTHON'\n")[1].split("\nPYTHON")[0]
with tempfile.TemporaryDirectory() as d:
    env={'HOME':d, 'LF_HOME':d,'PATH':str(lf.parent)+':/usr/bin:/bin'}
    kw=dict(cwd=d,env=env)
    def run(*args):
        return sp.check_output([lf,*args],**kw)
    rev=json.loads(run('server','describe','--json'))['x-revision']
    digest=hashlib.sha256(lf.read_bytes()).hexdigest()
    run('server','hold')
    proc=sp.Popen([lf,'server','run'],**kw)
    try:
        deadline=time.monotonic()+60
        while proc.poll() is None and time.monotonic() < deadline:
            s=json.loads(run('server','status'))
            if s['ready']: break
            time.sleep(0.1)
        else: raise RuntimeError("held server did not answer")
        sp.run(['/usr/bin/python3','-',str(rev),digest],input=probe,text=True,check=True,**kw)
        print('runbook subscription refused, revision and digest match')
    finally:
        proc.terminate()
        proc.wait(timeout=15)
    assert not pathlib.Path(s['socket']).exists()
    assert not list(pathlib.Path(d).glob('*.db'))
    print('socket removed and no databases created')
