"""Rekey Tasks and reset hub cursors on the stopped laptop and mini stores.

Run with uv. Pass the Machine's loopflow.db and a new backup directory:
    uv run python scratch/rekey_linear_tasks.py ~/.lf/loopflow.db --apply --backup-dir /path/to/backup

With no --apply, report the number of Task IDs and hub cursors to change.
Stop the Machine server and its agents before taking the backup or applying.
"""

import argparse
from contextlib import closing
import json
import re
import sqlite3
import uuid
from pathlib import Path

# Structured JSON columns that can retain Task identities. Keep authored text
# and immutable prompt, transcript and tool content in their original form.
DOCUMENTS = {
    "ci_incidents": ("failure_set_json",),
    "command_answers": ("result",),
    "creation_receipts": ("result", "launch"),
    "dashboard_arrangements": ("selection_json", "arrangement_json"),
    "dashboards": ("slots_json",),
    "machine_records": ("row",),
    "plan_outgoing": ("page",),
    "plan_received": ("not_taken",),
    "pm_projects": ("task_order_json",),
    "project_changes": ("value_json", "base_json", "conflict_json", "order_effects_json"),
    "project_events": ("kind_json",),
    "project_transitions": ("local_plan_json", "export_json"),
    "session_events": ("payload",),
    "task_changes": ("value_json", "base_json", "conflict_json"),
    "task_comment_deliveries": ("comment_json", "conflicting_comment_json"),
    "task_creation_intents": ("export_json",),
    "task_events": ("kind_json",),
    "task_moves": ("payload",),
    "task_orders": ("task_ids_json",),
    "task_state_deliveries": ("conflict_json",),
    "task_update_readings": ("observation",),
    "tracker_actions": ("value_json", "base_json", "conflict_json"),
    "tracker_projects": ("task_order_json",),
    "work_pane_layouts": ("layout_json",),
}
POLYMORPHIC_IDS = {
    "plan_changes": ("owner_id", "owner_table", "tasks"),
    "plan_unsent": ("owner_id", "owner_table", "tasks"),
    "plan_stamps": ("owner_id", None, None),
    "tool_responses": ("work_id", "work_kind", "task"),
    "work_memories": ("owner_id", "owner_kind", "task"),
    "work_pane_layouts": ("work_id", "kind", "task"),
}
TASK_TOKEN = re.compile(r"task_[a-f0-9]{32}")


def _ident(name: str) -> str:
    return '"' + name.replace('"', '""') + '"'


def _columns(db: sqlite3.Connection, schema: str) -> dict[str, set[str]]:
    return {
        table: {
            row[1]
            for row in db.execute("SELECT * FROM pragma_table_info(?, ?)", (table, schema))
        }
        for (table,) in db.execute(f"SELECT name FROM {schema}.sqlite_schema WHERE type='table'")
    }


def _mapping(db: sqlite3.Connection) -> dict[str, str]:
    ids = {}
    for task, issue in db.execute(
        "SELECT id,external_issue_id FROM tasks WHERE external_issue_id IS NOT NULL"
    ):
        try:
            # Linear issue IDs are UUIDs. Asana GIDs are decimal strings.
            canonical = f"task_{uuid.UUID(issue).hex}"
        except ValueError:
            continue
        if task != canonical:
            ids[task] = canonical
    if len(set(ids.values())) != len(ids):
        raise ValueError("multiple Tasks resolve to the same Linear issue")
    for new in ids.values():
        if db.execute("SELECT 1 FROM tasks WHERE id=?", (new,)).fetchone():
            raise ValueError(f"canonical Task already exists: {new}")
    return ids


def _rewrite_document(text: str | None, ids: dict[str, str]) -> str | None:
    if text is None or not any(match[0] in ids for match in TASK_TOKEN.finditer(text)):
        return text

    def rewrite(value):
        if isinstance(value, str):
            return ids.get(value, value)
        if isinstance(value, list):
            return [rewrite(item) for item in value]
        if isinstance(value, dict):
            return {key: rewrite(item) for key, item in value.items()}
        return value

    document = json.loads(text)
    updated = rewrite(document)
    return json.dumps(updated, separators=(",", ":"), ensure_ascii=False) if updated != document else text


def _rewrite(db: sqlite3.Connection, ids: dict[str, str], has_history: bool) -> None:
    db.create_function("rekey_task_document", 1, lambda text: _rewrite_document(text, ids))
    db.execute("CREATE TEMP TABLE task_id_map(old TEXT PRIMARY KEY, new TEXT NOT NULL UNIQUE)")
    db.executemany("INSERT INTO task_id_map VALUES (?,?)", ids.items())
    triggers = db.execute(
        "SELECT name,sql FROM main.sqlite_schema WHERE type='trigger' ORDER BY rowid"
    ).fetchall()
    # Ordinary Task and Session writes enforce immutability and emit events.
    # Restore exactly the same triggers before committing the one-off rewrite.
    for name, _ in triggers:
        db.execute(f"DROP TRIGGER main.{_ident(name)}")

    for schema in ("main", "history") if has_history else ("main",):
        for table, columns in _columns(db, schema).items():
            qualified = f"{schema}.{_ident(table)}"
            where = {}
            for column in {"task_id", "parent_task_id"} & columns:
                where[column] = (None, None)
            for _, _, parent, column, target, *_ in db.execute(
                "SELECT * FROM pragma_foreign_key_list(?, ?)", (table, schema)
            ):
                if parent == "tasks" and target in ("id", None):
                    where[column] = (None, None)
            if table == "tasks":
                where["id"] = (None, None)
            if table in POLYMORPHIC_IDS:
                column, kind, value = POLYMORPHIC_IDS[table]
                where[column] = (kind, value)

            for column, (kind, value) in sorted(where.items()):
                name = _ident(column)
                condition = "" if kind is None else f" AND {qualified}.{_ident(kind)}=?"
                parameters = () if kind is None else (value,)
                db.execute(
                    f"UPDATE {qualified} SET {name}=ids.new FROM task_id_map ids "
                    f"WHERE {qualified}.{name}=ids.old{condition}",
                    parameters,
                )

            documents = DOCUMENTS.get(table, ())
            if schema == "history" and table == "session_history":
                documents = ("payload",)
            for column in documents:
                if column not in columns:
                    continue
                name = _ident(column)
                db.execute(
                    f"UPDATE {qualified} SET {name}=rekey_task_document({name}) "
                    f"WHERE rekey_task_document({name}) IS NOT {name}"
                )

    # Local-only identifiers derived from the Task UUID follow their Task.
    db.execute(
        "UPDATE tasks SET issue_identifier='lf-'||substr(ids.new,6) FROM task_id_map ids "
        "WHERE tasks.id=ids.new AND tasks.issue_identifier='lf-'||substr(ids.old,6)"
    )
    for _, sql in triggers:
        db.execute(sql)
    if db.execute("PRAGMA main.foreign_key_check").fetchone():
        raise ValueError("Task rewrite leaves a broken store foreign key")
    if _mapping(db):
        raise ValueError("some Linear Tasks still have old IDs")


def _backup(path: Path, directory: Path) -> None:
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as source:
        with closing(sqlite3.connect(directory / path.name)) as copy:
            source.backup(copy)


def _hub_cursors(db: sqlite3.Connection) -> int:
    if "plan_carriers" not in _columns(db, "main"):
        return 0
    return db.execute("SELECT count(*) FROM plan_carriers WHERE carrier='hub'").fetchone()[0]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("store", type=Path)
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--backup-dir", type=Path)
    args = parser.parse_args()
    if args.apply and args.backup_dir is None:
        parser.error("--apply requires --backup-dir")

    store = args.store.resolve(strict=True)
    history = store.with_name("history.db")
    has_history = history.exists()
    mode = "rw" if args.apply else "ro"
    with sqlite3.connect(store.as_uri() + f"?mode={mode}", uri=True, isolation_level=None) as db:
        ids = _mapping(db)
        print(f"{len(ids)} Linear Task IDs to rewrite", flush=True)
        cursors = _hub_cursors(db)
        print(f"{cursors} hub cursors to reset", flush=True)
        if not args.apply or not (ids or cursors):
            return
        args.backup_dir.mkdir(mode=0o700)
        _backup(store, args.backup_dir)
        if has_history:
            _backup(history, args.backup_dir)
            db.execute("ATTACH ? AS history", (history.as_uri() + "?mode=rw",))
        schemas = ("main", "history") if has_history else ("main",)
        journal_modes = {schema: db.execute(f"PRAGMA {schema}.journal_mode").fetchone()[0] for schema in schemas}
        try:
            # SQLite commits attached files together in rollback journal mode.
            for schema in schemas:
                if db.execute(f"PRAGMA {schema}.journal_mode=DELETE").fetchone()[0] != "delete":
                    raise ValueError(f"could not switch {schema} to a rollback journal")
                db.execute(f"PRAGMA {schema}.synchronous=FULL")
            db.execute("PRAGMA foreign_keys=OFF")
            db.execute("BEGIN EXCLUSIVE")
            try:
                if _mapping(db) != ids or _hub_cursors(db) != cursors:
                    raise ValueError("store changed during backup")
                if ids:
                    _rewrite(db, ids, has_history)
                if cursors:
                    db.execute("DELETE FROM plan_carriers WHERE carrier='hub'")
                db.execute("COMMIT")
            except BaseException:
                db.execute("ROLLBACK")
                raise
        finally:
            for schema, journal_mode in journal_modes.items():
                db.execute(f"PRAGMA {schema}.journal_mode={journal_mode}")
    print("Stopped-store cutover applied")


if __name__ == "__main__":
    main()
