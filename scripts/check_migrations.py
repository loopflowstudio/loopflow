#!/usr/bin/env python3
"""Verify the migration set before it merges.

A migration on origin/main is immutable: stores have already run it, so changing
it changes their history, not their schema. Repair a merged schema with a new
forward migration.

- Released batches (`<major>.<minor>[.<patch>].<NNN>_<name>.sql`) are frozen
  history: none is added, edited, renamed or deleted.
- Every later migration is `<slug>.sql`. `build.rs` orders slugs by the
  first-parent commit on origin/main that added them; a Task keeps one and
  edits it in place until it merges (`scripts/new_migration.py`).
- Runtime SQL names its columns, so an older lf can write a store a newer one
  extended.
- Destructive change is staged (Jack Heart, 2026-10-27): a new slug is additive
  against origin/main's schema, or it names an expand migration merged at
  least `STAGING_DAYS` ago. A contract may tighten uniqueness on an existing
  table and must export any members it drops. At runtime a contract requires
  readers to know its expand step. Mark incompatible rewrites with
  `-- breaks: <reason>` so readers must know the rewrite itself.
- A member the product stopped using carries `-- leaving: <table>[.<column>]
  <Task ID>` in the migration that stopped using it. The mark names a current
  member, and a contract whose expand step carries marks drops only marked
  members. A later `-- keeping: <table>[.<column>] <Task ID>` retracts the mark,
  since merged migrations never change; marking the member again restarts its
  clock.

    uv run python scripts/check_migrations.py

Stdlib only, so CI can run it without a Python environment.
"""

from __future__ import annotations

import argparse
import datetime as dt
import os
import re
import sqlite3
import subprocess
import sys
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path

REPO_ROOT = Path(__file__).parent.parent
MIGRATIONS_DIR = REPO_ROOT / "rust/loopflow-storage/src/migrations"
MIGRATION_DIRECTORIES = (
    Path("rust/loopflow/src/store/migrations"),
    Path("rust/loopflow-storage/src/migrations"),
)
PACKAGE_ORDER = Path("rust/loopflow-storage/migration-order.txt")
RELEASED = re.compile(r"^\d+\.\d+\.(?:\d+\.)?\d{3}_[a-z0-9_]+\.sql$")
SLUG = re.compile(r"^([a-z][a-z0-9_]*)\.sql$")
DRAFT_MARKER = re.compile(r"^--[ \t]*draft:[ \t]*([a-z][a-z0-9_]*)[ \t]*$", re.MULTILINE)
# A contract names the expand migration it completes and where its preflight
# exported the data it drops before the SQL ran.
EXPAND_MARKER = re.compile(r"^--[ \t]*expand:[ \t]*([a-z][a-z0-9_]*)[ \t]*$", re.MULTILINE)
EXPORTS_MARKER = re.compile(r"^--[ \t]*exports:[ \t]*(\S.*?)[ \t]*$", re.MULTILINE)
# A member the product stopped using, and the Task that drops it; or a member
# the product took back, and the Task that kept it.
MARK_LINE = re.compile(r"^--[ \t]*(leaving|keeping):(.*)$", re.MULTILINE)
MARK = re.compile(
    r"[ \t]*([a-z_][a-z0-9_]*(?:\.[a-z_][a-z0-9_]*)?)[ \t]+([A-Z][A-Z0-9]*-\d+)[ \t]*"
)
# How long an expand migration has been on origin/main before its contract may
# drop what it left behind: the window in which lf processes on older builds
# exit. The one place this number lives.
STAGING_DAYS = 30


@dataclass(frozen=True)
class Mark:
    """A `-- leaving:` or `-- keeping:` mark; `member` is `table` or `table.column`."""

    member: str
    task: str

    def covers(self, drop: str) -> bool:
        """Whether this mark lets a contract drop `drop` (`table t` or `column t.c`)."""
        kind, name = drop.split(" ", 1)
        if kind == "column":
            return self.member in (name, name.split(".", 1)[0])
        return self.member == name


def _marks(name: str, sql: str) -> list[tuple[str, Mark]]:
    marks = []
    for verb, line in MARK_LINE.findall(sql):
        mark = MARK.fullmatch(line)
        if mark is None:
            raise ValueError(
                f"{name}: `-- {verb}:{line}` is not `-- {verb}: <table>[.<column>] <Task ID>`"
            )
        marks.append((verb, Mark(member=mark.group(1), task=mark.group(2))))
    return marks


# Each leaving member with the migration that marked it last, in apply order.
ActiveMarks = dict[str, tuple[str, Mark]]


def _apply_marks(active: ActiveMarks, name: str, marks: list[tuple[str, Mark]]) -> None:
    for verb, mark in marks:
        if verb == "leaving":
            active[mark.member] = (name, mark)
        else:
            active.pop(mark.member, None)


def replay_leaving_marks(migrations: Iterable[tuple[str, str]]) -> ActiveMarks:
    """The leaving marks no later migration kept, in schema apply order."""
    active: ActiveMarks = {}
    for name, sql in migrations:
        _apply_marks(active, name, _marks(name, sql))
    return active


def active_leaving_marks(catalog: Catalog) -> ActiveMarks:
    return replay_leaving_marks((name, catalog.files[name].decode()) for name in catalog.ordered())


def drop_after(merged_at: dt.datetime) -> dt.date:
    """The first day a contract may drop what a migration merged at `merged_at` left behind."""
    return (merged_at + dt.timedelta(days=STAGING_DAYS)).date()


def _fail(message: str) -> None:
    print(f"migration check failed: {message}", file=sys.stderr)
    raise SystemExit(1)


def _migration_paths(root: Path, ref: str) -> list[str]:
    listed = subprocess.run(
        [
            "git",
            "ls-tree",
            "--name-only",
            ref,
            "--",
            *(f"{directory}/" for directory in MIGRATION_DIRECTORIES),
        ],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    )
    return [line for line in listed.stdout.splitlines() if line.endswith(".sql")]


def _has_ref(root: Path, ref: str) -> bool:
    result = subprocess.run(
        ["git", "rev-parse", "--verify", "--quiet", ref], cwd=root, capture_output=True
    )
    return result.returncode == 0


def _migrations_at(ref: str) -> dict[str, bytes] | None:
    """Every migration file on `ref`, by file name; None when `ref` is unknown."""
    if not _has_ref(REPO_ROOT, ref):
        return None
    migrations = {}
    for relative in _migration_paths(REPO_ROOT, ref):
        migrations[Path(relative).name] = subprocess.run(
            ["git", "show", f"{ref}:{relative}"],
            cwd=REPO_ROOT,
            capture_output=True,
            check=True,
        ).stdout
    return migrations


def _local_migrations() -> dict[str, bytes]:
    if not MIGRATIONS_DIR.is_dir():
        _fail(f"{MIGRATIONS_DIR.relative_to(REPO_ROOT)} is missing")
    local = {}
    for path in sorted(MIGRATIONS_DIR.iterdir()):
        if path.is_dir():
            _fail(f"{path.name}/ — migrations live directly in {MIGRATIONS_DIR.name}/")
        if path.suffix != ".sql":
            continue
        if not RELEASED.match(path.name) and not SLUG.match(path.name):
            _fail(f"{path.name} is not a `<snake_case_slug>.sql` — run scripts/new_migration.py")
        local[path.name] = path.read_bytes()
    if not local:
        _fail("no migrations found")
    return local


def _released_names(local: dict[str, bytes]) -> set[str]:
    names = set()
    for name, content in local.items():
        if RELEASED.match(name):
            names.add(name.split("_", 1)[1].removesuffix(".sql"))
            names.update(DRAFT_MARKER.findall(content.decode()))
    return names


def _check_against_main(local: dict[str, bytes], main: dict[str, bytes] | None) -> list[str]:
    """Merged bytes are durable history; returns this branch's unmerged slugs."""
    if main is None:
        if os.environ.get("LOOPFLOW_REQUIRE_ORIGIN_MAIN") == "1":
            _fail("origin/main is unavailable in CI; the integration-history check cannot run")
        print("origin/main unavailable — skipping the integration-history check")
        return []
    for name, content in main.items():
        if name not in local:
            _fail(f"{name} is on origin/main but missing here; a merged migration is never deleted")
        if local[name] != content:
            _fail(f"{name} differs from origin/main — add a forward migration instead")
    for name in local:
        if RELEASED.match(name) and name not in main:
            _fail(f"{name} adds a released batch; new migrations are `<slug>.sql`")
    return sorted(name for name in local if name not in main)


def _check_runtime_sql() -> None:
    """An older lf writes a store a newer one extended additively, so runtime SQL
    names its columns: no positional INSERT, no `SELECT *`."""
    positional = re.compile(r"\bINSERT(?:\s+OR\s+\w+)?\s+INTO\s+\w+\s+VALUES\b", re.IGNORECASE)
    wildcard = re.compile(r"\bSELECT\s+(?:\w+\.)?\*", re.IGNORECASE)
    sources = (
        path
        for crate in ("loopflow", "loopflow-execution", "loopflow-harness", "loopflow-storage")
        for path in (REPO_ROOT / "rust" / crate / "src").rglob("*.rs")
    )
    for path in sorted(sources):
        if "test" in path.stem:
            continue
        # Unit-test modules trail production code; their fixtures seed historical schemas.
        source = path.read_text().split("#[cfg(test)]\nmod ", 1)[0]
        if positional.search(source) or wildcard.search(source):
            _fail(f"{path.relative_to(REPO_ROOT)} uses positional INSERT or SELECT *")


# -- Staging -------------------------------------------------------------------


def _released_key(name: str) -> tuple[int, ...]:
    numbers = name.split("_", 1)[0].split(".")
    # `0.10.001` sorts with the legacy three-part ids before `0.10.1.001`.
    if len(numbers) == 3:
        numbers.insert(2, "-1")
    return tuple(int(number) for number in numbers)


@dataclass(frozen=True)
class Column:
    declared_type: str
    required: bool
    default: str | None
    primary_key: bool

    @property
    def optional(self) -> bool:
        """An INSERT that does not name this column still succeeds."""
        defaulted = self.default is not None and self.default.upper() != "NULL"
        return not self.primary_key and (not self.required or defaulted)


@dataclass(frozen=True)
class UniqueIndex:
    table: str
    predicate: str | None  # the partial index's WHERE

    def admits_older_rows(self, added: dict[str, Column]) -> bool:
        """Whether a row an older writer inserts can enter this index. Such a row
        carries every added column's default. If the WHERE excludes those defaults,
        the indexed expressions are irrelevant."""
        if self.predicate is None or not added:
            return True
        predicate = self.predicate
        # A nullable added column can guard a condition on existing columns.
        # The parenthesized condition is one term of the AND.
        guard = re.fullmatch(r"(\w+\s+IS\s+NOT\s+NULL)\s+AND\s+\([^()]*\)", predicate, re.I)
        if guard:
            predicate = guard[1]
        names = ", ".join(_quote(name) for name in added)
        values = ", ".join(column.default or "NULL" for column in added.values())
        try:
            (entered,) = (
                sqlite3.connect(":memory:")
                .execute(
                    f"WITH defaults({names}) AS (SELECT {values})"
                    f" SELECT COUNT(*) FROM defaults WHERE {predicate}"
                )
                .fetchone()
            )
        except sqlite3.Error:  # the predicate names an old column
            return True
        return entered == 1


@dataclass(frozen=True)
class Schema:
    tables: dict[str, dict[str, Column]]
    views: dict[str, dict[str, Column]]
    unique_indexes: dict[str, UniqueIndex]

    def has(self, member: str) -> bool:
        """Whether `table` or `table.column` exists as a table or view."""
        relation, _, column = member.partition(".")
        columns = self.tables.get(relation, self.views.get(relation))
        return columns is not None and (not column or column in columns)

    def members(self) -> set[str]:
        """`table waves`, `column waves.id`, `view wave_health`: what a drop names."""
        members = set()
        for kind, relations in (("table", self.tables), ("view", self.views)):
            for name, columns in relations.items():
                members.add(f"{kind} {name}")
                members.update(f"column {name}.{column}" for column in columns)
        return members


def _first_additions(root: Path, ref: str) -> dict[str, dt.datetime]:
    if (
        subprocess.check_output(["git", "rev-parse", "--is-shallow-repository"], cwd=root).strip()
        == b"true"
    ):
        raise ValueError("migration order requires full history — run git fetch --unshallow")
    listed = subprocess.run(
        [
            "git",
            "log",
            ref,
            "--first-parent",
            "--diff-merges=first-parent",
            "--no-renames",
            "--diff-filter=A",
            "--reverse",
            "--format=%ct",
            "--name-only",
            "--",
            *(f"{directory}/" for directory in MIGRATION_DIRECTORIES),
        ],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    )
    added: dict[str, dt.datetime] = {}
    when = dt.datetime.fromtimestamp(0, dt.timezone.utc)
    for line in listed.stdout.splitlines():
        if line.isdigit():
            when = dt.datetime.fromtimestamp(int(line), dt.timezone.utc)
        elif Path(line).parent in MIGRATION_DIRECTORIES:  # `drafts/` once held same-named files
            added.setdefault(Path(line).name, when)
    return added


def _ordered_slugs(
    names: Iterable[str], added: dict[str, dt.datetime], *, allow_unmerged: bool = False
) -> list[str]:
    slugs = {name for name in names if SLUG.match(name)}
    missing = slugs - added.keys()
    if missing and not allow_unmerged:
        raise ValueError(f"missing first-parent migration history for {sorted(missing)}")
    merged = [name for name in added if name in slugs]
    return [Path(name).stem for name in merged + sorted(missing)]


@dataclass(frozen=True)
class Catalog:
    """Migration bytes and first-parent additions in merge order."""

    files: dict[str, bytes]
    added: dict[str, dt.datetime]

    @classmethod
    def of_origin_main(cls, files: dict[str, bytes]) -> Catalog:
        return cls(files, _first_additions(REPO_ROOT, "origin/main"))

    def ordered(self) -> list[str]:
        """Every file in the order `build.rs` applies it."""
        released = sorted((name for name in self.files if RELEASED.match(name)), key=_released_key)
        slugs = _ordered_slugs(self.files, self.added, allow_unmerged=True)
        return released + [f"{slug}.sql" for slug in slugs]

    def file_of(self, migration: str) -> str | None:
        """The file holding `migration`: its slug, or the released batch holding its draft."""
        if f"{migration}.sql" in self.files:
            return f"{migration}.sql"
        for name, content in self.files.items():
            if RELEASED.match(name) and (
                name.split("_", 1)[1].removesuffix(".sql") == migration
                or migration in DRAFT_MARKER.findall(content.decode())
            ):
                return name
        return None

    def replay(self, before: str | None = None) -> sqlite3.Connection:
        """A store with every migration applied, or only those before `before`."""
        ordered = self.ordered()
        if before is not None:
            ordered = ordered[: ordered.index(before)]
        conn = migration_connection()
        try:
            for name in ordered:
                apply_migration(conn, name, self.files[name].decode())
        except ValueError as error:
            _fail(str(error))
        return conn


def migration_connection() -> sqlite3.Connection:
    conn = sqlite3.connect(":memory:")
    # Apple's SQLite defaults to legacy renames, leaving references to renamed tables stale.
    conn.execute("PRAGMA legacy_alter_table = OFF")
    conn.execute(
        "CREATE TABLE schema_migrations (version TEXT PRIMARY KEY, applied_at INTEGER NOT NULL)"
    )
    return conn


_DROP_NOT_NULL = re.compile(r"^ALTER TABLE (\w+) ALTER COLUMN (\w+) DROP NOT NULL;$", re.MULTILINE)


def apply_migration(conn: sqlite3.Connection, name: str, sql: str) -> None:
    """Only pre-3.53 SQLite needs a rebuild for the DROP NOT NULL statements in history."""
    try:
        start = 0
        if sqlite3.sqlite_version_info < (3, 53, 0):
            for match in _DROP_NOT_NULL.finditer(sql):
                conn.executescript(sql[start : match.start()])
                _drop_not_null(conn, match[1], match[2])
                start = match.end()
        conn.executescript(sql[start:])
    except sqlite3.Error as error:
        raise ValueError(
            f"{name} does not apply over the schema before it"
            f" (SQLite {sqlite3.sqlite_version}): {error}"
        ) from error


def _nullable(create: str, column: str) -> str:
    # Only a column-level constraint can be removed. Leave CHECK (c IS NOT NULL) alone.
    name = re.compile(rf"\s*{re.escape(column)}\b", re.IGNORECASE)
    depth = 0
    target = False
    for token in re.finditer(r"'(?:''|[^'])*'|[(),]|(\s+NOT\s+NULL\b)", create, re.IGNORECASE):
        if depth == 1 and target:
            if token[1]:
                return create[: token.start()] + create[token.end() :]
            if token[0] in (",", ")"):
                return create  # Already nullable.
        if token[0] == "(":
            depth += 1
        elif token[0] == ")":
            depth -= 1
        if depth == 1 and token[0] in ("(", ","):
            target = name.match(create, token.end()) is not None
    raise sqlite3.OperationalError(f"no such column: {column}")


def _drop_not_null(conn: sqlite3.Connection, table: str, column: str) -> None:
    row = conn.execute(
        "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?", (table,)
    ).fetchone()
    if row is None:
        raise sqlite3.OperationalError(f"no such table: {table}")
    create = _nullable(row[0], column)
    if create == row[0]:
        return
    attached = conn.execute(
        "SELECT sql FROM sqlite_schema WHERE tbl_name = ?"
        " AND type IN ('index', 'trigger') AND sql IS NOT NULL",
        (table,),
    ).fetchall()
    # table_info omits generated columns, which SQLite computes on insert.
    columns = ", ".join(
        _quote(name) for (name,) in conn.execute("SELECT name FROM pragma_table_info(?)", (table,))
    )
    table = _quote(table)
    # Keep other tables' foreign keys, views and triggers pointing at the original name.
    foreign_keys = conn.execute("PRAGMA foreign_keys").fetchone()[0]
    legacy_alter = conn.execute("PRAGMA legacy_alter_table").fetchone()[0]
    conn.execute("PRAGMA foreign_keys = OFF")
    conn.execute("PRAGMA legacy_alter_table = ON")
    try:
        with conn:
            conn.execute("BEGIN")
            conn.execute(f"ALTER TABLE {table} RENAME TO __replay_old")
            conn.execute(create)
            conn.execute(f"INSERT INTO {table} ({columns}) SELECT {columns} FROM __replay_old")
            conn.execute("DROP TABLE __replay_old")
            for (sql,) in attached:
                conn.execute(sql)
    finally:
        conn.execute(f"PRAGMA legacy_alter_table = {legacy_alter}")
        conn.execute(f"PRAGMA foreign_keys = {foreign_keys}")


def _schema(conn: sqlite3.Connection) -> Schema:
    rows = conn.execute(
        "SELECT type, name, tbl_name, sql FROM sqlite_master"
        " WHERE name NOT LIKE 'sqlite_%' AND name != 'schema_migrations'"
    ).fetchall()
    tables: dict[str, dict[str, Column]] = {}
    views: dict[str, dict[str, Column]] = {}
    unique_indexes: dict[str, UniqueIndex] = {}
    for kind, name, table, sql in rows:
        if kind == "table":
            tables[name] = _columns(conn, name)
        elif kind == "view":
            views[name] = _columns(conn, name)
        elif kind == "index" and sql and sql.upper().startswith("CREATE UNIQUE"):
            predicate = re.search(r"\bWHERE\b(.*)", sql, re.IGNORECASE | re.DOTALL)
            unique_indexes[name] = UniqueIndex(
                table=table,
                predicate=predicate.group(1).strip() if predicate else None,
            )
    return Schema(tables, views, unique_indexes)


def _quote(identifier: str) -> str:
    return '"' + identifier.replace('"', '""') + '"'


def _columns(conn: sqlite3.Connection, relation: str) -> dict[str, Column]:
    """A table's or view's columns; a view is read like the table it presents."""
    return {
        column: Column(
            declared_type=declared_type.upper(),
            required=bool(required),
            default=default,
            primary_key=bool(primary_key),
        )
        for _, column, declared_type, required, default, primary_key, _ in conn.execute(
            f"PRAGMA table_xinfo({_quote(relation)})"
        )
    }


def _compare(before: Schema, after: Schema) -> tuple[list[str], list[str], dict[str, str]]:
    """Drops, incompatible changes, and unique indexes older writers could violate."""
    drops: list[str] = []
    breaks: list[str] = []
    for table, old_columns in before.tables.items():
        new_columns = after.tables.get(table)
        if new_columns is None:
            drops.append(f"table {table}")
            continue
        for column, old in old_columns.items():
            new = new_columns.get(column)
            if new is None:
                drops.append(f"column {table}.{column}")
            elif new.declared_type != old.declared_type or new.primary_key != old.primary_key:
                breaks.append(f"column {table}.{column} changed its type or key role")
            elif new.required and not old.required:
                breaks.append(
                    f"column {table}.{column} became NOT NULL; an older writer may still write NULL"
                )
        for column, new in new_columns.items():
            if column not in old_columns and not new.optional:
                breaks.append(
                    f"new column {table}.{column} is required without a default;"
                    " an older INSERT omits it"
                )
    # A view is only read, so its definition may change as long as it keeps its columns.
    for view, old_columns in before.views.items():
        new_columns = after.views.get(view)
        if new_columns is None:
            drops.append(f"view {view}")
            continue
        drops.extend(
            f"column {view}.{column}" for column in old_columns.keys() - new_columns.keys()
        )
    tightened = {}
    for name, index in after.unique_indexes.items():
        if name in before.unique_indexes or index.table not in before.tables:
            continue
        old_columns = before.tables[index.table]
        added = {
            column: new
            for column, new in after.tables[index.table].items()
            if column not in old_columns
        }
        if index.admits_older_rows(added):
            tightened[name] = index.table
    return drops, breaks, tightened


def _check_staging(local: dict[str, bytes], catalog: Catalog, unmerged: list[str]) -> None:
    """A new slug is additive, or a dated contract that exports what it drops."""
    conn = catalog.replay()
    active = active_leaving_marks(catalog)
    for name in unmerged:
        sql = local[name].decode()
        before = _schema(conn)
        apply_migration(conn, name, sql)
        after = _schema(conn)
        marks = _marks(name, sql)
        for verb, mark in marks:
            if not after.has(mark.member):
                action = (
                    f"marks {mark.member} leaving" if verb == "leaving" else f"keeps {mark.member}"
                )
                _fail(f"{name} {action}, but no such table or column exists")
            if verb == "keeping" and mark.member not in active:
                _fail(f"{name} keeps {mark.member}, which no earlier migration marks leaving")
        _apply_marks(active, name, marks)
        drops, breaks, tightened = _compare(before, after)
        if breaks:
            _fail(
                f"{name} is not additive: {'; '.join(breaks)}. Stage it: add the new shape now"
                f" and drop the old one in a contract {STAGING_DAYS} days after that merges"
            )
        if drops or tightened:
            _check_contract(name, sql, drops, tightened, catalog, active)


def _check_contract(
    name: str,
    sql: str,
    drops: list[str],
    tightened: dict[str, str],
    catalog: Catalog,
    active: ActiveMarks,
) -> None:
    dropped = ", ".join(drops)
    expand = EXPAND_MARKER.search(sql)
    if not expand:
        if tightened:
            indexes = ", ".join(
                f"unique index {index} on {table}" for index, table in tightened.items()
            )
            _fail(
                f"{name} is not additive: {indexes}; an older writer may violate it."
                " Name the migration that stopped duplicate writes with `-- expand: <migration>`"
            )
        _fail(
            f"{name} drops {dropped} without naming its expand step. Destructive change is"
            f" staged: expand (merge the new shape), wait {STAGING_DAYS} days for older lf to"
            " exit, export and drop. Add `-- expand: <migration>` and `-- exports: <where>`"
        )
    exports = EXPORTS_MARKER.search(sql)
    if drops and not exports:
        _fail(
            f"{name} drops {dropped} without `-- exports: <where>` naming where its preflight"
            " writes that data before the SQL runs (settings-cutover.json is the template)"
        )
    step = expand.group(1)
    expand_file = catalog.file_of(step)
    if expand_file is None:
        _fail(f"{name} names expand step {step!r}, which is not on origin/main")
    if expand_file not in catalog.added:
        _fail(f"{expand_file} has no first-parent commit on origin/main")
    merged_at = catalog.added[expand_file]
    age = dt.datetime.now(dt.timezone.utc) - merged_at
    if age < dt.timedelta(days=STAGING_DAYS):
        _fail(
            f"{name} contracts {step}, which merged {age.days} days ago; its contract clears on"
            f" {drop_after(merged_at):%Y-%m-%d} ({STAGING_DAYS} days)"
        )
    expand_marks = _marks(expand_file, catalog.files[expand_file].decode())
    if any(verb == "leaving" for verb, _ in expand_marks):
        # A member a later migration kept is no longer this step's to drop.
        marks = [mark for marked, mark in active.values() if marked == expand_file]
        for item in drops:
            if not any(mark.covers(item) for mark in marks):
                _fail(
                    f"{name} drops {item}, which {step} does not mark leaving or a later"
                    " migration keeps; a contract of a marking migration drops only marked members"
                )
    left_behind = _schema(catalog.replay(before=expand_file)).members()
    for index, table in tightened.items():
        if f"table {table}" not in left_behind:
            _fail(f"{name} adds unique index {index} on {table}, which did not exist before {step}")
    for item in drops:
        if item not in left_behind:
            _fail(
                f"{name} drops {item}, which {step} did not leave behind;"
                " a contract drops only what its expand step superseded"
            )
    export_note = f", exports {exports.group(1)}" if exports else ""
    print(f"{name}: contract of {step} ({age.days} days){export_note}")


REFRESH = "uv run python scripts/check_migrations.py --write-package-order"


def _format_order(slugs: list[str]) -> str:
    return "".join(f"{slug}\n" for slug in slugs)


def checkout_package_order(root: Path) -> str:
    """For installation proofs, count branch migrations as merged by name."""
    names = (p.name for p in (root / MIGRATION_DIRECTORIES[-1]).glob("*.sql"))
    added = _first_additions(root, "origin/main") if _has_ref(root, "origin/main") else {}
    return _format_order(_ordered_slugs(names, added, allow_unmerged=True))


def check_package_order_at(commit: str, root: Path) -> None:
    """Validate the selected release tree independently of the dispatch checkout."""
    names = [Path(path).name for path in _migration_paths(root, commit)]
    if not any(SLUG.match(name) for name in names):
        return
    expected = _ordered_slugs(names, _first_additions(root, commit))
    snapshot = subprocess.run(
        ["git", "show", f"{commit}:{PACKAGE_ORDER}"], cwd=root, capture_output=True, text=True
    )
    if snapshot.returncode or snapshot.stdout.splitlines() != expected:
        raise ValueError(
            f"{PACKAGE_ORDER} at {commit} must match the complete migration order — run {REFRESH}"
        )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--write-package-order",
        action="store_true",
        help="record origin/main's migration order in the source package",
    )
    args = parser.parse_args()
    local = _local_migrations()
    released = _released_names(local)
    for name in local:
        slug = SLUG.match(name)
        if slug and slug.group(1) in released:
            _fail(f"{name} reuses the released migration name {slug.group(1)!r}")
    main_migrations = _migrations_at("origin/main")
    unmerged = _check_against_main(local, main_migrations)
    if args.write_package_order and (main_migrations is None or unmerged):
        _fail("package order requires every migration on origin/main")
    _check_runtime_sql()
    if main_migrations is not None:
        catalog = Catalog.of_origin_main(main_migrations)
        expected = _ordered_slugs(main_migrations, catalog.added)
        if unmerged:
            _check_staging(local, catalog, unmerged)
        snapshot = REPO_ROOT / PACKAGE_ORDER
        if args.write_package_order:
            snapshot.write_text(_format_order(expected))
        else:
            lines = snapshot.read_text().splitlines() if snapshot.is_file() else None
            if lines is None or lines != expected[: len(lines)]:
                _fail(
                    f"{PACKAGE_ORDER} must exist and be a prefix of origin/main's migration order"
                    f" — run {REFRESH}"
                )
    # A merge-queue group may carry several Tasks' migrations at once.
    print(f"unmerged: {', '.join(unmerged)}" if unmerged else "no unmerged migration")


if __name__ == "__main__":
    try:
        main()
    except ValueError as error:
        _fail(str(error))
