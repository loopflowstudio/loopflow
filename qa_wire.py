import json,socket,sqlite3,uuid,time,concurrent.futures,sys
from pathlib import Path
base=Path(__file__).resolve().parent
qa=Path((base/'qa-root').read_text().strip())
hello=json.loads(Path('rust/loopflow-execution/tests/fixtures/dto/server/hello.json').read_text())
local,remote=[json.loads((qa/f'{n}.json').read_text())['task']['id'] for n in ('c','b')]
def op(work,body):
    return dict(kind='steer.send',target=dict(kind='work',work_id=work),body=body,delivery='after_turn',machine=None,work_id=None)
def send(cmd,key=None,lose=False):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(12)
        s.connect((qa/'socket').read_text().strip())
        with s.makefile('rb') as f:
            s.sendall(json.dumps(hello).encode()+b'\n')
            assert json.loads(f.readline())['type']=='welcome'
            frame=dict(type='request',id=str(uuid.uuid4()),operation=cmd,idempotency_key=key)
            s.sendall(json.dumps(frame).encode()+b'\n')
            if lose:
                assert s.recv(1,socket.MSG_PEEK)
                return
            r=json.loads(f.readline())
            r.pop('id',None)
            return r
def db(name):
    return sqlite3.connect('file:'+str(qa/name/'lf/loopflow.db')+'?mode=ro',uri=True)
def counts(name,work):
    with db(name) as c:
        return tuple(c.execute(f"select count(*) from {table} where task_id=?",(work,)).fetchone()[0] for table in ('steers','task_comments','task_events'))
def delta(name,work,before,n=1):
    now=counts(name,work)
    diff=tuple(x-y for x,y in zip(now,before))
    print(name,'Δ steers/comments/events',diff)
    assert diff==(n,n,n)
def onwire():
    return [json.loads(s) for s in (qa/'observed').read_text().splitlines()] if (qa/'observed').exists() else []
if __name__=='__main__':
    if sys.argv[1]=='before':
        before=counts('caller',local)
        cmd=op(local,'Local reply interrupted')
        send(cmd,'direct1',lose=True)
        delta('caller',local,before)
        print('Local disconnected before reading any response')
        saved=send(cmd,'direct1')
        print('Reconnect',saved)
        (qa/'local.json').write_text(json.dumps(saved))
        delta('caller',local,before)
        for key in [None,'across1']:
            before=counts('worker',remote)
            frames=len(onwire())
            (qa/'drop').touch()
            cmd=op(remote,'Unkeyed reply interrupted' if key is None else 'Keep the retry cap at 60s.')
            start=time.monotonic()
            reply=send(cmd,key)
            print('SSH lost reply',key,round(time.monotonic()-start,2),'s',reply)
            print('Owner replies',onwire()[frames:])
            delta('worker',remote,before)
            assert len(onwire())==frames+1 and reply['code']=='outcome_unknown'
            if key: (qa/'pending.json').write_text(json.dumps([cmd,key,before,onwire()[-1]]))
    if sys.argv[1] in ('offline','online','done'):
        cmd,key,before,answer=json.loads((qa/'pending.json').read_text())
        original=json.loads((qa/'local.json').read_text())
        for req in [dict(cmd,body='Changed body'),dict(cmd,delivery='immediate'),dict(cmd,target=op(local,'')['target'])]:
            err=send(req,key)
            print('Changed request',err.get('code'))
            assert err['code']=='invalid'
        direct=send(dict(kind='performance.write',change=op(local,'Local reply interrupted')),'direct1')
        assert direct['result']['result']==original['result'] and direct['revisions']==original['revisions']
        print('Local measured replay matches after restart',direct['revisions'])
        response=send(cmd,key)
        print('Peer retry',response)
        if sys.argv[1]=='offline':
            assert response['code']=='outcome_unknown'
        else:
            assert response['result']['steer_id']==answer['result']['steer_id'] and response['revisions']==answer['revisions']
            other=send(dict(kind='performance.write',change=cmd),key)
            assert other['result']['result']==response['result'] and other['revisions']==response['revisions']
        delta('worker',remote,before)
    if sys.argv[1]=='more':
        before=counts('caller',local)
        for body in ('','    ','\n'):
            err=send(op(local,body),str(uuid.uuid4()))
            print('empty',err)
            assert err['type']=='error'
        delta('caller',local,before,0)
        long=op(local,'界🎉\n'*8192)
        key=str(uuid.uuid4())
        r=send(long,key)
        print('64KiB Unicode',r)
        assert r['type']=='response' and send(long,key)['result']==r['result']
        delta('caller',local,before)
        before=counts('caller',local)
        cmd=op(local,'Keep the next draft — 🪁')
        key=str(uuid.uuid4())
        with concurrent.futures.ThreadPoolExecutor(max_workers=10) as pool:
            rows=list(pool.map(lambda _:send(cmd,key),range(10)))
        print('Concurrent sends',[(row.get('code','ok'),row.get('revisions')) for row in rows])
        first=rows[0]
        assert all(row['result']==first['result'] and row['revisions']==first['revisions'] for row in rows)
        delta('caller',local,before)
        second=send(cmd,str(uuid.uuid4()))
        print('Fresh key',first['result']['steer_id'],'->',second['result']['steer_id'])
        assert second['result']['steer_id']!=first['result']['steer_id']
        delta('caller',local,before,2)
        retract=dict(kind='steer.retract',steer_id=first['result']['steer_id'],work_id=local,machine=None)
        print('Take it back',send(retract,str(uuid.uuid4())))
        status=send(dict(retract,kind='steer.get'))
        assert status['result']['retracted_at'] is not None
        assert send(cmd,key)['result']==first['result']
        print('Replayed original after retraction. Current retracted_at',status['result']['retracted_at'])
