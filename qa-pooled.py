from qa_wire import *
pin=json.loads((qa/'pending.json').read_text())[0]
pin['machine']='home_abaed301e2ca197ec4963539ba4a4680'
for key in [None,str(uuid.uuid4())]:
    before=counts('worker',remote)
    assert not (qa/'drop').exists()
    n=len(onwire())
    (qa/'drop').touch()
    pin['body']='No automatic resend' if key is None else 'Reconnect to the same Machine'
    result=send(pin,key)
    print('Pinned', 'keyed' if key else 'unkeyed',result)
    delta('worker',remote,before)
    assert result['code']=='outcome_unknown' and len(onwire())==n+1
    if key:
        original=onwire()[-1]
        recovered=send(pin,key)
        print('Pinned recovery',recovered)
        assert recovered['result']==original['result'] and recovered['revisions']==original['revisions']
        assert len(onwire())==n+2
        delta('worker',remote,before)
        (qa/'pinned.json').write_text(json.dumps([pin,key,recovered]))
