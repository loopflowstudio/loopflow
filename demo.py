import json, os, socket, subprocess, tempfile, time, hashlib, contextlib
from pathlib import Path
lf=str(Path('target/debug/lf').absolute())
hello=json.loads(Path('rust/loopflow-execution/tests/fixtures/dto/server/hello.json').read_text())
with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
    home=str(Path(tmp).resolve())
    env=dict(HOME=home, LF_HOME=home, LF_BIN=lf, PATH='/usr/bin:/bin', HTTPS_PROXY='http://127.0.0.1:1', HTTP_PROXY='http://127.0.0.1:1')
    endpoint=Path(f'/tmp/lf-{os.geteuid()}-{hashlib.sha256(home.encode()).hexdigest()[:16]}')/'machine.sock'
    server=subprocess.Popen([lf,'server','run'],env=env,cwd=home,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL)
    try:
        deadline=time.monotonic()+25
        while not endpoint.exists():
            assert server.poll() is None and time.monotonic()<deadline
            time.sleep(.05)
        for rev in [63,64]:
            with socket.socket(socket.AF_UNIX) as connection:
                connection.settimeout(15)
                connection.connect(str(endpoint))
                with connection.makefile('rwb') as stream:
                    def ask(frame):
                        stream.write(json.dumps(frame).encode()+b'\n')
                        stream.flush()
                        return json.loads(stream.readline())
                    reply=ask(dict(hello,revision=rev,min_revision=rev))
                    if rev==63:
                        print(reply)
                        assert reply['code']=='incompatible' and 'update the client' in reply['sentence'] and reply['machine'] is None
                        continue
                    assert reply['type']=='welcome'
                    repo='repo_30115cfb3a8ecb51494082029703a1fa'
                    for i,value in enumerate([repo,42]):
                        reply=ask(dict(type='request',id=str(i),operation=dict(kind='repo.path',id=value),idempotency_key=None))
                        print(reply)
                        assert 'message' not in reply
                        if i==0:
                            assert 'lf repo --bind' in reply['sentence'] and reply['machine'] is None
                            expected=reply['sentence']
                        else:
                            assert reply['sentence'] is None and reply['machine'].startswith('repo.path:')
        cli=subprocess.run([lf,'repo','path',repo],cwd=home,env=env,capture_output=True,text=True,stdin=subprocess.DEVNULL,timeout=15)
        print('CLI',cli.stderr.strip())
        assert cli.returncode!=0 and expected in cli.stderr
    finally:
        server.terminate()
        try: server.wait(10)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
        with contextlib.suppress(OSError): endpoint.parent.rmdir()
