exec(open('.lf/scratch/qa-reader.py').read().split('def main():')[0])
import re
fixture=max(Path('target/debug/build').glob('loopflow-storage-*/out/test-store.db'),key=lambda p:p.stat().st_mtime)
with contextlib.closing(sqlite3.connect(fixture.absolute().as_uri()+'?mode=ro',uri=True)) as c:
    ledger=c.execute('select version,applied_at,checksum,reader_floor from schema_migrations order by applied_at,rowid').fetchall()
assert len(ledger)==166
def doctor():
    p=sp.run([lf,'machine','doctor','--json'],capture_output=True,text=True,**kw,timeout=30)
    d=json.loads(p.stdout)
    print('Doctor',p.returncode,d['store']['latest_applied_migration'],d['store']['latest_known_migration'],[(i['name'],i['status']) for i in d['checks'] if i['name'] in ('store','verification-hold')],d['store']['migration_error'])
    return p.returncode,d
def replay(c,n):
    name,i,checksum,floor=ledger[n]
    path=Path('rust/loopflow-storage/src/migrations')/(name+'.sql')
    assert hashlib.sha256(path.read_bytes()).hexdigest()==checksum
    c.executescript(path.read_text())
    c.execute('insert into schema_migrations(version,applied_at) values (?,?)',(name,i))
    if floor:c.execute('update schema_migrations set reader_floor=? where version=?',(floor,name))
    c.commit()
try:
    with contextlib.closing(sqlite3.connect(db)) as c:
        c.execute('create table schema_migrations(version text primary key,applied_at integer not null)')
        for n in range(158):replay(c,n)
        c.executescript("""INSERT INTO creation_receipts(request_id,kind,fingerprint,run,milestone,created_at,updated_at)
        VALUES ('receipt','task.create','proof',1,'done',1,1);
        INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,phase,tracker)
        SELECT '00000000-0000-4000-8000-000000000004',id,'task_title','field','{"field":"task_title","value":"pending"}','queued','linear' FROM tasks LIMIT 1;""")
        for n in range(158,165):replay(c,n)
    cmd('server hold')
    before=hashes()
    rc,d=doctor()
    assert rc==1 and 'fresh_reopened_checkpoint_generation' in d['store']['migration_error']
    print(cmd('session ls --json',False)[:300])
    assert before==hashes() and not hist.exists()
    with contextlib.closing(sqlite3.connect(db)) as c:
        replay(c,165)
        peer='home_00000000000040008000000000000001'
        c.execute("INSERT INTO machines(id,is_local,created_at,observed_at) VALUES(?,0,1,1)",(peer,))
        c.execute("UPDATE machines SET public_name='preserve' WHERE is_local=1")
        c.execute("INSERT INTO held_terminals(id,holder_build,created_at) VALUES('00000000-0000-4000-8000-000000000004','fixture',1)")
        c.commit()
        (home/'config.yaml').write_text(f"machines:\n  Mini:\n    id: {peer}\nconnections:\n  {peer}: offline.invalid\n")
        print('receipts',c.execute('select kind from creation_receipts').fetchall())
        print('queued actions',c.execute("select count(*) from tracker_actions where phase='queued'").fetchone())
    before=hashes()
    rc,d=doctor()
    assert rc==0
    for n in range(2):
        child=sp.Popen(['/usr/bin/sandbox-exec','-p','(version 1)(allow default)(deny process-exec (literal "/usr/bin/ssh"))(deny network-outbound (remote ip "*:*"))',lf,'server','run'],**kw,stdout=sp.DEVNULL,stderr=sp.DEVNULL)
        try:
            for _ in range(300):
                s=status()
                if s['ready']:break
                assert child.poll() is None
                time.sleep(.1)
            assert s['ready']
            print('migrated',s['instance'],s['revision'],hashes())
            for a in commands:
                response=json.loads(cmd(a+' --json'))
                print(a,len(response))
                if a=='machine state':
                    print(response[1]['reading'])
                    assert response[1]['reading']['reason']=='held for store verification'
            assert 'lf server resume' in cmd('ready --subscribe --json',False)
            assert before==hashes()
        finally:
            child.terminate()
            child.wait(timeout=15)
        assert not Path(s['socket']).exists() and before==hashes() and not hist.exists()
    print('158 to 166 held through two starts, same hashes',hashes())
finally:
    stop()
    tmp.cleanup()
