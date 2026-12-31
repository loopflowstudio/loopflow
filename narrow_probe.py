"""Probe: smallest replay shim that covers the one ALTER COLUMN form in history."""
import hashlib, re, sqlite3, sys
sys.path.insert(0, "scripts")
import check_migrations as cm

DROP_NOT_NULL = re.compile(
    r"^ALTER TABLE (\w+) ALTER COLUMN (\w+) DROP NOT NULL;$", re.MULTILINE
)

def _nullable(create: str, column: str) -> str:
    start, depth, begin = create.index("(") + 1, 0, None
    begin = start
    for at in range(start, len(create)):
        ch = create[at]
        depth += ch == "("
        depth -= ch == ")"
        if (ch == "," and depth == 0) or depth < 0:
            item = create[begin:at]
            if item.split()[:1] == [column]:
                return create[:begin] + re.sub(r"\s+NOT NULL\b", "", item, count=1) + create[at:]
            begin = at + 1
    raise sqlite3.OperationalError(f"no such column: {column}")

def _drop_not_null(conn, table, column):
    row = conn.execute("SELECT sql FROM sqlite_master WHERE type='table' AND name=?", (table,)).fetchone()
    if row is None:
        raise sqlite3.OperationalError(f"no such table: {table}")
    attached = [r[0] for r in conn.execute(
        "SELECT sql FROM sqlite_master WHERE tbl_name=? AND type IN ('index','trigger') AND sql IS NOT NULL", (table,))]
    columns = ",".join(f'"{r[1]}"' for r in conn.execute(f"PRAGMA table_xinfo({table})") if r[6] == 0)
    conn.executescript(
        "PRAGMA foreign_keys=OFF; PRAGMA legacy_alter_table=ON; BEGIN;"
        f"ALTER TABLE {table} RENAME TO __replay_old;"
        f"{_nullable(row[0], column)};"
        f"INSERT INTO {table}({columns}) SELECT {columns} FROM __replay_old;"
        "DROP TABLE __replay_old;" + ";".join(attached) + ";"
        "COMMIT; PRAGMA legacy_alter_table=OFF;"
    )

def execute(conn, sql):
    if sqlite3.sqlite_version_info >= (3, 53, 0) and "--force" not in sys.argv:
        return conn.executescript(sql)
    at = 0
    for match in DROP_NOT_NULL.finditer(sql):
        conn.executescript(sql[at:match.start()])
        _drop_not_null(conn, match[1], match[2])
        at = match.end()
    conn.executescript(sql[at:])

import check_architecture as ca
from pathlib import Path
conn = sqlite3.connect(":memory:")
conn.execute("CREATE TABLE schema_migrations (version TEXT PRIMARY KEY, applied_at INTEGER NOT NULL)")
for i, path in enumerate(ca._ordered_migrations(Path("."))):
    execute(conn, path.read_text())
    conn.execute("INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (?,?)", (path.stem, i))
rows = conn.execute("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name").fetchall()
norm = [(t, n, tb, re.sub(r"\s+", "", s or "")) for t, n, tb, s in rows]
cols = [(n, conn.execute(f'PRAGMA table_xinfo("{n}")').fetchall()) for t, n, _, _ in rows if t == "table"]
print(sqlite3.sqlite_version, len(rows), hashlib.sha256(repr((norm, cols)).encode()).hexdigest()[:16],
      conn.execute("PRAGMA quick_check").fetchone()[0], len(conn.execute("PRAGMA foreign_key_check").fetchall()))
