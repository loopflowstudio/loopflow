exec(open('.lf/scratch/qa-replay.py').read().split('try:\n    with contextlib.closing')[0])
try:
    with contextlib.closing(sqlite3.connect(db)) as c:
        c.execute('create table schema_migrations(version text primary key,applied_at integer not null)')
        for n in range(165):replay(c,n)
    before=hashes()
    rc,d=doctor()
    assert d['checks'][0]['status']=='ok' and all(k['name']!='verification-hold' for k in d['checks'])
    assert before==hashes()
    print('session ls',cmd('session ls --json')[:90])
    with contextlib.closing(sqlite3.connect(db.as_uri()+'?mode=ro',uri=True)) as c:
        count=c.execute('select count(*) from schema_migrations').fetchone()[0]
        assert count==166,count
        print('ordinary first read advanced ledger from 165 to',count)
finally:
    stop()
    tmp.cleanup()
