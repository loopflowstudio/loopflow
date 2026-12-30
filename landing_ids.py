from pathlib import Path
import sqlite3, re
for db in sorted((Path.home()/'.lf').glob('loopflow.db*')):
    if db.name!='loopflow.db' and not db.name.startswith('loopflow.db.backup-'):continue
    conn=sqlite3.connect(db.as_uri()+'?mode=ro',uri=True)
    tables={r[1] for r in conn.execute("pragma table_info(pr_landings)")}
    if 'task_id' not in tables:continue
    retired='retired_supervisor_json IS NOT NULL' if 'retired_supervisor_json' in tables else "supervisor_placement='home'"
    rows=conn.execute(f"select task_id, {retired} from pr_landings").fetchall()
    def valid(t):
        return t is None or re.fullmatch(r'(?:(?:task|repo|proj)_)?(?:[a-f0-9]{32}|[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})',t)
    print(db.name.split('-')[0],len(rows),'retired',sum(bool(r) for _,r in rows),'taskless',sum(t is None for t,r in rows),'prefixed',sum(bool(t and t.startswith('task_')) for t,r in rows),'invalid',sum(not valid(t) for t,r in rows))
    conn.close()
