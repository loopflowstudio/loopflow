from pathlib import Path
import hashlib,json,subprocess as sp,time,tempfile,shutil,re,sqlite3
lf=Path('target/debug/lf').absolute()
fixture=max(Path('target/debug/build').glob('loopflow-storage-*/out/test-store.db'),key=lambda p:p.stat().st_mtime)
blocks=re.findall(r'```bash\n(.*?)\n```',Path('docs/dev/cutover-verification.md').read_text(),re.S)
def block(prefix):
    return next(b for b in blocks if prefix in b)
with tempfile.TemporaryDirectory() as d:
    home=Path(d)/'.lf'
    home.mkdir()
    shutil.copyfile(fixture,home/'loopflow.db')
    hist=sqlite3.connect(home/'history.db')
    hist.execute('PRAGMA user_version=6')
    hist.close()
    env={'HOME':d,'LF_HOME':str(home),'PATH':str(lf.parent)+':/usr/bin:/bin'}
    kw=dict(cwd=d,env=env)
    def run(*args):
        return sp.check_output([lf,*args],**kw)
    def shell(script):
        return sp.check_output(['/bin/bash','-euo','pipefail','-c',script],text=True,**kw)
    env['revision']=str(json.loads(run('server','describe','--json'))['x-revision'])
    env['digest']=hashlib.sha256(lf.read_bytes()).hexdigest()
    run('server','hold')
    hashes=block('store_hashes()').split('baseline=')[0]
    env['baseline']=shell(hashes+'store_hashes').strip()
    last=None
    for _ in range(2):
        proc=sp.Popen([lf,'server','run'],**kw)
        try:
            deadline=time.monotonic()+60
            while proc.poll() is None and time.monotonic()<deadline:
                status=json.loads(run('server','status'))
                if status['ready']:break
                time.sleep(0.1)
            else:raise RuntimeError("held server did not answer")
            store=json.loads(shell(block('instance=$(lf server status')+'\ntest "$instance" = "'+status['instance']+'"'))
            assert store['latest_applied_migration']=='fresh_reopened_checkpoint_generation'
            assert last!=status['instance']
            last=status['instance']
            shell(block("<<'PYTHON'"))
            print('held Doctor, instance, digest, ledger, subscription passed')
        finally:
            proc.terminate()
            proc.wait(timeout=15)
        assert not Path(status['socket']).exists()
    shell(hashes+block('after=$(store_hashes)'))
    print('Unchanged hashes after two held starts and stops')
