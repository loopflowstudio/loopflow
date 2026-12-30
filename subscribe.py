import json, subprocess, tempfile, time, sqlite3
from pathlib import Path
lf = str(Path('target/debug/lf').resolve())
with tempfile.TemporaryDirectory(dir='/tmp') as d:
    home = Path(d).resolve()
    options = dict(env=dict(HOME=str(home),LF_HOME=str(home),LF_BIN=lf,PATH='/usr/bin:/bin',HTTPS_PROXY='http://127.0.0.1:1',HTTP_PROXY='http://127.0.0.1:1'), cwd=home,stdin=subprocess.DEVNULL)
    server = subprocess.Popen([lf,'server','run'],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,**options)
    try:
        deadline=time.monotonic()+45
        while time.monotonic()<deadline:
            status = subprocess.run([lf,'server','status'],capture_output=True,**options)
            if json.loads(status.stdout or '{}').get('ready'): break
            assert server.poll() is None
            time.sleep(.1)
        else: raise RuntimeError('server not ready')
        subprocess.check_output([lf,'machine','state','--json'],timeout=30,**options)
        db=home/'loopflow.db'
        assert db.exists(), [str(x.relative_to(home)) for x in home.rglob('*.db')]
        ws='ws_00000000000000000000000000000001'
        repo='repo_00000000000000000000000000000001'
        with sqlite3.connect(db) as conn:
            conn.execute("INSERT INTO repository_plans(id,repo,selected) VALUES(?,?,1)",(repo,str(home)))
            conn.execute("INSERT INTO workspaces(id,repo_id,path,branch) VALUES(?,?,?,'demo')",(ws,repo,str(home/'checkout')))
            for name,tail in [('inside','checkout/src'),('outside','checkout-2')]:
                conn.execute("INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,interactive,input_published) VALUES(?,?,'human',1,?,1,0)", (name,name,str(home/tail)))
        import select
        args=dict(options)
        args['stdin']=subprocess.PIPE
        watch=subprocess.Popen([lf,'machine','state','--subscribe','--json'],stdout=subprocess.PIPE,**args)
        try:
            def receive(expected):
                end=time.monotonic()+12
                while time.monotonic()<end:
                    if not select.select([watch.stdout],[],[],max(0,end-time.monotonic()))[0]: break
                    frame=json.loads(watch.stdout.readline())
                    state=frame.get('body') or frame
                    sessions=state['machines'][0]['reading']['value']['unbound_sessions']
                    rows={s['id']:s['workspace_id'] for s in sessions}
                    print(rows)
                    if rows==expected: return
                raise AssertionError(expected)
            receive({'inside':ws,'outside':None})
            with conn:
                conn.execute("UPDATE agent_sessions SET cwd=? WHERE id='outside'",(str(home/'checkout'/'nested'),))
            receive({'inside':ws,'outside':ws})
            with conn:
                conn.execute("UPDATE workspaces SET ended_at=unixepoch() WHERE id=?",(ws,))
            receive({'inside':None,'outside':None})
        finally:
            watch.stdin.close()
            try: watch.wait(timeout=3)
            except subprocess.TimeoutExpired:
                watch.kill()
                watch.wait()
        conn.close()
    finally:
        server.terminate()
        try: server.wait(timeout=10)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
