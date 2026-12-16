exec(open('.lf/scratch/qa-reader.py').read().split('def main():')[0])
def exchange(client,frame):
    client.sendall(json.dumps(frame).encode()+b'\n')
    with client.makefile('rb') as f: return json.loads(f.readline())
def hello(kind,rev):
    return dict(type='hello',revision=rev,min_revision=rev,client=dict(kind=kind,platform='macos',name='QA',version='1'))
def ask(s,kind,frame):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(10)
        client.connect(s['socket'])
        welcome=exchange(client,hello(kind,s['revision']))
        assert welcome['type']=='welcome' and welcome['instance']==s['instance'],welcome['type']
        reply=exchange(client,frame)
        assert reply.get('code')=='unavailable' and 'lf server resume' in reply.get('message',''),str(reply)[:400]
        print(frame['operation']['kind'],reply['code'],'machine identity available' if welcome['machine'] else 'identity pending')
def go():
    cmd('work create --title Orchard --json')
    stop()
    cmd('server hold')
    marker.write_bytes(b'{')
    assert 'verification-hold' in cmd('machine doctor --json',False)
    before=hashes()
    rev=json.loads(cmd('server describe --json'))['x-revision']
    peer=dict(type='peer_read',id='peer',repository='repo_11111111111111111111111111111111',operation={'kind':'machine.state','status':None})
    pipe=sp.Popen([lf,'server','connect'],cwd=repo,env=env,stdin=sp.PIPE,stdout=sp.PIPE,stderr=sp.PIPE)
    try:
        pipe.stdin.write(json.dumps(hello('machine',rev)).encode()+b'\n')
        pipe.stdin.flush()
        import select
        assert select.select([pipe.stdout],[],[],40)[0]
        welcome=json.loads(pipe.stdout.readline())
        assert welcome['type']=='welcome'
        pipe.stdin.write(json.dumps(peer).encode()+b'\n')
        pipe.stdin.flush()
        assert select.select([pipe.stdout],[],[],10)[0]
        reply=json.loads(pipe.stdout.readline())
        assert reply['code']=='unavailable' and 'lf server resume' in reply['message'],reply
        print('truncated marker, cold server connect, peer_read',reply['code'])
        pipe.stdin.close()
        pipe.wait(timeout=10)
    finally:
        if pipe.poll() is None:
            pipe.terminate()
            pipe.wait(timeout=10)
    s=status()
    assert s['instance']==welcome['instance']
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(10)
        client.connect(s['socket'])
        reply=exchange(client,hello('desktop',1))
        print('old client',reply['code'])
        assert reply['code']=='incompatible'
    with socket.socket(socket.AF_UNIX) as client:
        client.connect(s['socket'])
        client.sendall(b'{not json}\n')
    for op in [dict(kind='plan.sync',directory=None),dict(kind='harness.catalog',work_id=None,machine=None,refresh=True),
               dict(kind='session.rename',session_id='session_00000000000040008000000000000000',work_id=None,machine=None,name='Test')]:
        ask(s,'cli',dict(type='request',id='req',operation=op,idempotency_key=None))
    ask(s,'machine',peer)
    assert status()['instance']==s['instance']
    assert 'Orchard' in cmd('work ls --json')
    print('diagnostics',cmd('server status --diagnostics --json')[:150])
    assert hashes()==before
    stop()
    assert hashes()==before
    print('unchanged after malformed input, stopped')
try:go()
finally:
    stop()
    tmp.cleanup()
