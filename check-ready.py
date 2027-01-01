import hashlib,json,os,shutil,sqlite3,subprocess,tempfile,time
from pathlib import Path
lf=Path("target/debug/lf").resolve()
with tempfile.TemporaryDirectory() as temp:
    home=Path(temp).resolve()
    db=home/"loopflow.db"
    shutil.copy(max(Path("target/debug/build").glob('loopflow-storage-*/out/test-store.db'),key=lambda p:p.stat().st_mtime),db)
    with sqlite3.connect(db) as con:
        con.executescript("""
INSERT INTO repository_plans(id,repo,selected) VALUES ('repo_00000000000040008000000000000001','/repo',1);
INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES ('00000000-0000-4000-8000-000000000084','repo_00000000000040008000000000000001','LOO-12',1);
INSERT INTO work_local(work_id,completion_request,completion_error) VALUES ('00000000-0000-4000-8000-000000000084',1,'tracker offline');
""")
    con.close()
    env=dict(HOME=str(home),LF_HOME=str(home),PATH="/usr/bin:/bin",LF_BIN=str(lf))
    def ready(*args):
        return subprocess.check_output([lf,"ready",*args],env=env,cwd=home,stdin=subprocess.DEVNULL,timeout=30,text=True)
    print(ready())
    sock=Path('/tmp') / f'lf-{os.geteuid()}-{hashlib.sha256(os.fsencode(home)).hexdigest()[:16]}' / 'machine.sock'
    server=subprocess.Popen([lf,'server','run'],env=env,cwd=home,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    try:
        deadline=time.monotonic()+30
        while not sock.exists():
            assert server.poll() is None and time.monotonic()<deadline
            time.sleep(0.05)
        frame=json.loads(ready('-s','--json'))
        row=frame['body']['machines'][0]['reading']['value']['works'][0]
        print(row['status_word'],row['sentence'])
        assert row['status']=='waiting' and not row['failed'] and 'tracker offline' in row['sentence']
    finally:
        server.terminate()
        try: server.wait(timeout=8)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
