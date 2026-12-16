from qa_wire import *
if sys.argv[1]=='start':
    before=counts('worker',remote)
    key=str(uuid.uuid4())
    cmd=op(remote,'Follow the original receipt')
    (qa/'drop').touch()
    lost=send(cmd,key)
    print(lost)
    assert lost['code']=='outcome_unknown'
    delta('worker',remote,before)
    answer=onwire()[-1]
    print('Original',answer)
    (qa/'move.json').write_text(json.dumps([cmd,key,answer]))
else:
    frames=len(onwire())
    baseline={s:counts(s,remote) for s in ('caller','worker')}
    for name in ('move','pinned','pending'):
        cmd,key,*_,answer=json.loads((qa/(name+'.json')).read_text())
        r=send(cmd,key)
        print(name,r)
        if name=='move' and sys.argv[1]=='down':
            assert r['code']=='outcome_unknown'
            continue
        assert r['result']['steer_id']==answer['result']['steer_id'] and r['revisions']==answer['revisions']
        assert send(dict(kind='performance.write',change=cmd),key)['result']['result']==r['result']
    for s in ('caller','worker'):
        delta(s,remote,baseline[s],0)
    print('New owner responses over SSH',len(onwire())-frames)
