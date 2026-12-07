import sqlite3
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import check_migrations as gate

migration = "single_writer_run_session_steer_move.sql"
lookup = gate.SUPPORTED_CAPTURE_LOOKUP
old_query = lookup.query.replace("session_inputs", "session_events") + " AND c.kind = 'captured'"
old_seed = lookup.seed_sql.replace(
    "session_inputs(seq, session_id", "session_events(seq, kind, session_id"
).replace(f"VALUES ({gate.PROBE_SEQ},", f"VALUES ({gate.PROBE_SEQ}, 'captured',")

files = gate._migrations_at("origin/main")
assert files is not None
catalog = gate.Catalog.of_origin_main(files)
conn = catalog.replay(before=migration)
conn.executescript(old_seed)
before = gate._schema(conn)
expected = (gate.PROBE_SESSION_ID, gate.PROBE_SEQ) * 2
params = (gate.PROBE_RECEIPT_KEY,)
assert conn.execute(old_query, params).fetchall() == [expected]
gate._apply(conn, migration, files[migration].decode())
drops, breaks = gate._compare(before, gate._schema(conn))
old_rows = conn.execute(old_query, params).fetchall()
new_rows = conn.execute(lookup.query, params).fetchall()
print(f"{migration} (SQLite {sqlite3.sqlite_version})")
print(f"old lookup: {old_rows}")
print(f"new lookup: {new_rows}")
print(f"drops={drops}, breaks={breaks}")
print("Supported lookup query plan:")
for _, _, _, detail in conn.execute("EXPLAIN QUERY PLAN " + lookup.query, params):
    print(detail)
assert old_rows == [] and new_rows == [expected] and drops == breaks == []
