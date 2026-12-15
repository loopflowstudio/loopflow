import hashlib, os, re, shutil, sqlite3, subprocess, tempfile
from pathlib import Path
root=Path.cwd()
book=Path('docs/dev/cutover-verification.md').read_text()
blocks=re.findall(r'```bash\n(.*?)\n```',book,re.S)
def block(prefix):
    return next(b for b in blocks if prefix in b)
fixture=max(Path('target/debug/build').glob('loopflow-storage-*/out/test-store.db'),key=lambda p:p.stat().st_mtime)
cat=sqlite3.connect(fixture.absolute().as_uri()+'?mode=ro',uri=True)
catalog=cat.execute('select version,applied_at,checksum from schema_migrations order by applied_at,rowid').fetchall()
assert len(catalog)==166 and catalog[157][0]=='pre_5c_run_session_history_hygiene'
assert set(subprocess.check_output(['git','ls-tree','-r','--name-only','a9c2ac935','rust/loopflow-storage/src/migrations'],text=True).splitlines())=={f'rust/loopflow-storage/src/migrations/{n}.sql' for n,i,h in catalog[:158]}
with tempfile.TemporaryDirectory() as tmp:
    home=Path(tmp)
    store=home/'.lf'
    store.mkdir()
    bundle=home/'mock bundle'
    snapshot=bundle/'members/lf_home/loopflow.db'
    snapshot.parent.mkdir(parents=True)
    env={'HOME':tmp,'PATH':'/usr/bin:/bin','bundle':str(bundle)}
    def shell(script,expected=0):
        proc=subprocess.run(['/bin/bash','-euo','pipefail','-c',script],cwd=tmp,env=env,text=True,capture_output=True)
        assert proc.returncode==expected,(proc.returncode,proc.stdout,proc.stderr)
        return proc.stdout+proc.stderr
    hist=sqlite3.connect(store/'history.db')
    hist.execute('pragma user_version=6')
    hist.close()
    db=sqlite3.connect(store/'loopflow.db')
    db.execute('create table schema_migrations(version text primary key,applied_at integer not null)')
    for name,i,checksum in catalog:
        path=Path(f'rust/loopflow-storage/src/migrations/{name}.sql')
        assert hashlib.sha256(path.read_bytes()).hexdigest()==checksum
        db.executescript(path.read_text())
        db.execute('insert into schema_migrations(version,applied_at) values (?,?)',(name,i))
        if i==157:
            db.executescript("""
            INSERT INTO creation_receipts(request_id,kind,fingerprint,run,milestone,created_at,updated_at)
              VALUES ('receipt','task.create','proof',1,'done',1,1);
            INSERT INTO tracker_actions(id,task_id,subject,kind,value_json,phase,tracker)
              SELECT '00000000-0000-4000-8000-000000000004',id,'task_title','field','{"field":"task_title","value":"pending"}','queued','linear' FROM tasks LIMIT 1;
            """)
            db.execute('vacuum into ?', (str(snapshot),))
            print('released 158:',shell(block('public_name FROM machines')),shell(block('unfinished_primary_runs')))
    db.commit()
    assert db.execute('select count(*) from schema_migrations').fetchone()==(166,)
    counts=shell(block('unfinished_primary_runs'))
    print('candidate:',counts)
    assert re.search(r'pending_tracker_actions\s+1',counts)
    print(shell(block('broken_parent_paths')))
    assert shell(block('broken_parent_paths')).strip().splitlines()==['ok','166|fresh_reopened_checkpoint_generation','broken_parent_paths|0','broken_successor_paths|0','duplicate_standing_primary_runs|0','unmigrated_task_create_receipts|0','ok','6']
    print(shell(block('task_creation_intents\' AS table_name')))
    print(shell(block('COMPARE')))
    print('query plan',db.execute("explain query plan select count(*) from tracker_actions where phase in ('queued','sent')").fetchall())
    for row in db.execute('explain query plan with recursive '+block('broken_parent_paths').split('WITH RECURSIVE')[1].split(';')[0]):
        if 'SEARCH' in row[-1]: print(row[-1])
    hashes=block('store_hashes()').split('lf server status')[0]
    shell(hashes+'\n'+block('after=$(store_hashes)'))
    db.execute("update tracker_actions set error='mutated'")
    db.commit()
    assert 'Unexpected change in tracker_actions' in shell(block('COMPARE'),1)
    db.execute('update tracker_actions set error=null')
    db.execute("update creation_receipts set fingerprint='mutated'")
    db.commit()
    assert 'Unexpected change in creation_receipts' in shell(block('COMPARE'),1)
    db.execute('update tasks set parent_task_id=id,superseded_by_id=id')
    db.commit()
    bad=shell(block('broken_parent_paths'))
    assert 'broken_parent_paths|1' in bad and 'broken_successor_paths|1' in bad,bad
    db.close()
    print("Detected corrupted pending action, altered receipt and both cycles.")
