"""The merge gate: a migration on origin/main can never change, and a new one is
additive or a dated contract."""

import datetime as dt
import os
import sqlite3
import subprocess
import sys
from contextlib import closing
from pathlib import Path

import pytest

from scripts import check_architecture, check_migrations

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_migrations.py"
MIGRATIONS = Path("rust/loopflow-storage/src/migrations")


def _git(repo: Path, *args: str, when: dt.datetime | None = None) -> None:
    """Run git in `repo`; `when` dates a commit."""
    env = dict(os.environ)
    if when:
        env |= {"GIT_AUTHOR_DATE": when.isoformat(), "GIT_COMMITTER_DATE": when.isoformat()}
    subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
        cwd=repo,
        check=True,
        capture_output=True,
        env=env,
    )


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    """origin/main carries one released batch and one merged slug."""
    (tmp_path / "scripts").mkdir()
    (tmp_path / "scripts/check_migrations.py").write_bytes(SCRIPT.read_bytes())
    (tmp_path / MIGRATIONS).mkdir(parents=True)
    (tmp_path / MIGRATIONS / "0.10.1.001_release.sql").write_text(
        "-- draft: initial\nCREATE TABLE waves (id TEXT);\n"
    )
    (tmp_path / MIGRATIONS / "task_graphs.sql").write_text("CREATE TABLE graphs (id TEXT);\n")
    (tmp_path / "rust/loopflow-storage/migration-order.txt").write_text("task_graphs\n")
    _git(tmp_path, "init", "-q", "-b", "main")
    _git(tmp_path, "add", ".")
    _git(tmp_path, "commit", "-qm", "main")
    _git(tmp_path, "update-ref", "refs/remotes/origin/main", "HEAD")
    return tmp_path


def check(repo: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "scripts/check_migrations.py"],
        cwd=repo,
        capture_output=True,
        text=True,
    )


def merge(repo: Path, name: str, sql: str, days_ago: int) -> None:
    """Land a migration on origin/main `days_ago` days back."""
    (repo / MIGRATIONS / name).write_text(sql)
    _git(repo, "add", ".")
    when = dt.datetime.now(dt.timezone.utc) - dt.timedelta(days=days_ago)
    _git(repo, "commit", "-qm", name, when=when)
    _git(repo, "update-ref", "refs/remotes/origin/main", "HEAD")


CONTRACT = "-- expand: add_title\n-- exports: ~/.lf/exports/waves-name.json\n"


@pytest.fixture
def replay(monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setattr(sqlite3, "sqlite_version_info", (3, 51, 0))
    with closing(check_migrations.migration_connection()) as conn:
        yield conn


def test_drop_not_null_preserves_data_and_dependents(replay):
    check_migrations.apply_migration(
        replay,
        "nullable_label.sql",
        """
PRAGMA foreign_keys = ON;
CREATE TABLE items (
    id INTEGER PRIMARY KEY,
    label TEXT NOT NULL,
    owner TEXT NOT NULL,
    size INTEGER AS (length(label)) STORED,
    CHECK (owner IS NOT NULL)
);
CREATE UNIQUE INDEX item_label ON items(label);
CREATE TABLE log (item INTEGER REFERENCES items(id));
CREATE TRIGGER record_item AFTER INSERT ON items BEGIN INSERT INTO log VALUES (new.id); END;
INSERT INTO items VALUES (1, 'abc', 'me');
ALTER TABLE items ALTER COLUMN label DROP NOT NULL;
INSERT INTO items VALUES (2, NULL, 'you');
""",
    )
    assert replay.execute("SELECT * FROM items ORDER BY id").fetchall() == [
        (1, "abc", "me", 3),
        (2, None, "you", None),
    ]
    assert replay.execute("SELECT * FROM log ORDER BY item").fetchall() == [(1,), (2,)]
    with pytest.raises(sqlite3.IntegrityError, match="UNIQUE"):
        replay.execute("INSERT INTO items VALUES (3, 'abc', 'you')")
    with pytest.raises(sqlite3.IntegrityError, match="NOT NULL"):
        replay.execute("INSERT INTO items VALUES (3, NULL, NULL)")
    with pytest.raises(sqlite3.IntegrityError, match="FOREIGN KEY"):
        replay.execute("INSERT INTO log VALUES (99)")


def test_drop_not_null_keeps_an_independent_check(replay):
    replay.execute("CREATE TABLE items (label TEXT CHECK (label IS NOT NULL) NOT NULL)")
    check_migrations.apply_migration(
        replay, "nullable_label.sql", "ALTER TABLE items ALTER COLUMN label DROP NOT NULL;"
    )
    with pytest.raises(sqlite3.IntegrityError, match="CHECK"):
        replay.execute("INSERT INTO items VALUES (NULL)")


def test_drop_not_null_restores_legacy_alter_table(replay):
    replay.execute("PRAGMA legacy_alter_table = ON")
    replay.execute("CREATE TABLE items (label TEXT NOT NULL)")
    check_migrations.apply_migration(
        replay, "nullable_label.sql", "ALTER TABLE items ALTER COLUMN label DROP NOT NULL;"
    )
    assert replay.execute("PRAGMA legacy_alter_table").fetchone() == (1,)


def test_broken_unmerged_migration_reports_file_and_sqlite_version(repo: Path):
    (repo / MIGRATIONS / "broken.sql").write_text("ALTER TABLE waves INVALID;\n")
    result = check(repo)
    assert result.returncode == 1
    assert "Traceback" not in result.stderr
    assert "broken.sql" in result.stderr
    assert f"SQLite {sqlite3.sqlite_version}" in result.stderr
    assert "syntax error" in result.stderr


@pytest.mark.parametrize(
    "table, column, error",
    [("missing", "label", "no such table"), ("items", "missing", "no such column")],
)
def test_drop_not_null_rejects_unknown_target(replay, table, column, error):
    replay.execute("CREATE TABLE items (label TEXT)")
    sql = f"ALTER TABLE {table} ALTER COLUMN {column} DROP NOT NULL;"
    with pytest.raises(ValueError, match=error):
        check_migrations.apply_migration(replay, "broken.sql", sql)


@pytest.mark.skipif(sqlite3.sqlite_version_info >= (3, 53, 0), reason="native SET NOT NULL")
def test_old_sqlite_still_rejects_other_alter_statements(replay):
    replay.execute("CREATE TABLE items (label TEXT)")
    with pytest.raises(ValueError, match="syntax error"):
        check_migrations.apply_migration(
            replay, "required.sql", "ALTER TABLE items ALTER COLUMN label SET NOT NULL;"
        )


@pytest.mark.skipif(sqlite3.sqlite_version_info < (3, 53, 0), reason="needs native DROP NOT NULL")
def test_rebuilt_schema_matches_native_migration_history(monkeypatch: pytest.MonkeyPatch):
    migrations = [(p.name, p.read_text()) for p in check_architecture._ordered_migrations(ROOT)]

    def snapshot():
        with closing(check_migrations.migration_connection()) as conn:
            for name, sql in migrations:
                check_migrations.apply_migration(conn, name, sql)
            assert conn.execute("PRAGMA quick_check").fetchall() == [("ok",)]
            assert not conn.execute("PRAGMA foreign_key_check").fetchall()
            objects = conn.execute(
                "SELECT type, name, tbl_name, sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'"
            )
            return {
                (kind, name, table): " ".join(sql.split()) for kind, name, table, sql in objects
            }, check_migrations._schema(conn)

    native = snapshot()
    monkeypatch.setattr(sqlite3, "sqlite_version_info", (3, 51, 0))
    assert snapshot() == native


def test_merged_history_left_alone_passes(repo: Path):
    result = check(repo)
    assert result.returncode == 0, result.stderr
    assert "no unmerged migration" in result.stdout


@pytest.mark.parametrize(
    "contents", [None, "task_graphs\ntask_graphs\n", "task_graphs\n\n", "a_later\ntask_graphs\n"]
)
def test_package_order_requires_a_prefix(repo: Path, contents: str | None):
    merge(repo, "a_later.sql", "SELECT 1;", days_ago=0)
    snapshot = repo / "rust/loopflow-storage/migration-order.txt"
    if contents is None:
        snapshot.unlink()
    else:
        snapshot.write_text(contents)
    result = check(repo)
    assert result.returncode != 0
    assert "prefix" in result.stderr and "--write-package-order" in result.stderr


def test_package_order_records_merge_order_without_unmerged_slugs(repo: Path):
    merge(repo, "a_later_migration.sql", "CREATE TABLE later (id TEXT);", days_ago=0)
    assert check(repo).returncode == 0
    command = [sys.executable, "scripts/check_migrations.py", "--write-package-order"]
    result = subprocess.run(command, cwd=repo, capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    snapshot = repo / "rust/loopflow-storage/migration-order.txt"
    assert snapshot.read_text() == "task_graphs\na_later_migration\n"

    (repo / MIGRATIONS / "unfinished.sql").write_text("CREATE TABLE unfinished (id TEXT);")
    result = subprocess.run(command, cwd=repo, capture_output=True, text=True)
    assert result.returncode != 0
    assert snapshot.read_text() == "task_graphs\na_later_migration\n"


def test_shallow_boundary_cannot_rewrite_package_order(repo: Path):
    merge(repo, "a_later.sql", "SELECT 1;", days_ago=0)
    shallow = repo / "shallow"
    _git(repo, "clone", "--depth=1", repo.as_uri(), str(shallow))
    result = subprocess.run(
        [sys.executable, "scripts/check_migrations.py", "--write-package-order"],
        cwd=shallow,
        capture_output=True,
        text=True,
    )
    assert result.returncode != 0
    assert "git fetch --unshallow" in result.stderr
    assert (shallow / "rust/loopflow-storage/migration-order.txt").read_text() == "task_graphs\n"


def test_new_slugs_pass_and_are_named(repo: Path):
    (repo / MIGRATIONS / "add_note.sql").write_text("ALTER TABLE waves ADD note TEXT;\n")
    (repo / MIGRATIONS / "add_colour.sql").write_text("ALTER TABLE waves ADD colour TEXT;\n")
    result = check(repo)
    assert result.returncode == 0, result.stderr
    assert "unmerged: add_colour.sql, add_note.sql" in result.stdout


@pytest.mark.parametrize("name", ["task_graphs.sql", "0.10.1.001_release.sql"])
def test_an_edited_merged_migration_fails(repo: Path, name: str):
    (repo / MIGRATIONS / name).write_text("SELECT 1;\n")
    result = check(repo)
    assert result.returncode == 1
    assert "differs from origin/main" in result.stderr


def test_a_deleted_merged_migration_fails(repo: Path):
    (repo / MIGRATIONS / "task_graphs.sql").unlink()
    result = check(repo)
    assert result.returncode == 1
    assert "never deleted" in result.stderr


def test_a_new_released_batch_fails(repo: Path):
    (repo / MIGRATIONS / "0.10.2.001_release.sql").write_text("SELECT 1;\n")
    result = check(repo)
    assert result.returncode == 1
    assert "adds a released batch" in result.stderr


@pytest.mark.parametrize("name", ["Add-Note.sql", "drafts"])
def test_misplaced_files_fail(repo: Path, name: str):
    path = repo / MIGRATIONS / name
    if name == "drafts":
        path.mkdir()
    else:
        path.write_text("SELECT 1;\n")
    assert check(repo).returncode == 1


def test_a_slug_reusing_a_released_name_fails(repo: Path):
    (repo / MIGRATIONS / "initial.sql").write_text("SELECT 1;\n")
    result = check(repo)
    assert result.returncode == 1
    assert "reuses the released migration name" in result.stderr


@pytest.mark.parametrize("crate", ["loopflow", "loopflow-storage"])
def test_runtime_sql_names_its_columns(repo: Path, crate: str):
    source = repo / "rust" / crate / "src/writer.rs"
    source.parent.mkdir(parents=True, exist_ok=True)
    source.write_text('const SQL: &str = "INSERT INTO waves VALUES (?1)";\n')
    result = check(repo)
    assert result.returncode == 1
    assert "positional INSERT" in result.stderr


def test_a_rebuild_that_keeps_every_column_is_additive(repo: Path):
    merge(repo, "add_name.sql", "ALTER TABLE waves ADD COLUMN name TEXT;\n", 40)
    (repo / MIGRATIONS / "rebuild_waves.sql").write_text(
        "CREATE TABLE waves_rebuilt (name TEXT, id TEXT CHECK (id <> ''));\n"
        "INSERT INTO waves_rebuilt(id, name) SELECT id, name FROM waves;\n"
        "DROP TABLE waves;\nALTER TABLE waves_rebuilt RENAME TO waves;\n"
        "CREATE INDEX waves_name ON waves(name);\n"
    )
    result = check(repo)
    assert result.returncode == 0, result.stderr


def test_a_redefined_view_that_keeps_its_columns_is_additive(repo: Path):
    merge(repo, "wave_names.sql", "CREATE VIEW wave_names AS SELECT id FROM waves;\n", 40)
    (repo / MIGRATIONS / "widen_view.sql").write_text(
        "ALTER TABLE waves ADD COLUMN name TEXT;\n"
        "DROP VIEW wave_names;\n"
        "CREATE VIEW wave_names AS SELECT w.id, w.name FROM waves w;\n"
    )
    result = check(repo)
    assert result.returncode == 0, result.stderr


def test_a_view_losing_a_column_needs_a_contract(repo: Path):
    merge(repo, "add_name.sql", "ALTER TABLE waves ADD COLUMN name TEXT;\n", 40)
    merge(repo, "wave_names.sql", "CREATE VIEW wave_names AS SELECT id, name FROM waves;\n", 40)
    merge(repo, "add_title.sql", "ALTER TABLE waves ADD COLUMN title TEXT;\n", 31)
    narrow = repo / MIGRATIONS / "narrow_view.sql"
    sql = "DROP VIEW wave_names;\nCREATE VIEW wave_names AS SELECT id FROM waves;\n"

    narrow.write_text(sql)
    result = check(repo)
    assert result.returncode == 1
    assert "drops column wave_names.name without naming its expand step" in result.stderr

    narrow.write_text(CONTRACT + sql)
    result = check(repo)
    assert result.returncode == 0, result.stderr


def test_a_dropped_column_needs_a_dated_contract_that_exports(repo: Path):
    merge(repo, "add_name.sql", "ALTER TABLE waves ADD COLUMN name TEXT;\n", 40)
    merge(repo, "add_title.sql", "ALTER TABLE waves ADD COLUMN title TEXT;\n", 31)
    contract = repo / MIGRATIONS / "drop_name.sql"

    contract.write_text("ALTER TABLE waves DROP COLUMN name;\n")
    result = check(repo)
    assert result.returncode == 1
    assert "drops column waves.name without naming its expand step" in result.stderr

    contract.write_text("-- expand: add_title\nALTER TABLE waves DROP COLUMN name;\n")
    result = check(repo)
    assert result.returncode == 1
    assert "-- exports:" in result.stderr

    contract.write_text(CONTRACT + "ALTER TABLE waves DROP COLUMN name;\n")
    result = check(repo)
    assert result.returncode == 0, result.stderr
    assert "drop_name.sql: contract of add_title (31 days)" in result.stdout


def test_a_contract_waits_for_its_expand_step_to_age(repo: Path):
    merge(repo, "add_name.sql", "ALTER TABLE waves ADD COLUMN name TEXT;\n", 40)
    merge(repo, "add_title.sql", "ALTER TABLE waves ADD COLUMN title TEXT;\n", 3)
    (repo / MIGRATIONS / "drop_name.sql").write_text(
        CONTRACT + "ALTER TABLE waves DROP COLUMN name;\n"
    )
    result = check(repo)
    assert result.returncode == 1
    assert "merged 3 days ago; its contract clears on" in result.stderr


def test_a_contract_drops_only_what_its_expand_step_left_behind(repo: Path):
    merge(repo, "add_title.sql", "ALTER TABLE waves ADD COLUMN title TEXT;\n", 31)
    (repo / MIGRATIONS / "drop_title.sql").write_text(
        CONTRACT + "ALTER TABLE waves DROP COLUMN title;\n"
    )
    result = check(repo)
    assert result.returncode == 1
    assert "did not leave behind" in result.stderr

    (repo / MIGRATIONS / "drop_title.sql").write_text(
        "-- expand: never_merged\n-- exports: x\nALTER TABLE waves DROP COLUMN title;\n"
    )
    result = check(repo)
    assert result.returncode == 1
    assert "not on origin/main" in result.stderr


@pytest.mark.parametrize(
    ("sql", "reason"),
    [
        ("ALTER TABLE waves ADD COLUMN rank INTEGER NOT NULL;", "required without a default"),
        (
            "CREATE TABLE waves_rebuilt (id INTEGER);\n"
            "INSERT INTO waves_rebuilt SELECT id FROM waves;\n"
            "DROP TABLE waves;\nALTER TABLE waves_rebuilt RENAME TO waves;\n",
            "changed its type",
        ),
        ("CREATE UNIQUE INDEX waves_id ON waves(id);", "unique index"),
        (
            "ALTER TABLE waves ADD COLUMN short_name TEXT;\n"
            "CREATE UNIQUE INDEX waves_name ON waves(id,lower(short_name)) "
            "WHERE short_name IS NOT NULL OR (id=1);",
            "unique index",
        ),
        (
            "ALTER TABLE waves ADD COLUMN is_local INTEGER NOT NULL DEFAULT 0;\n"
            "CREATE UNIQUE INDEX waves_local ON waves(is_local);",
            "unique index",
        ),
    ],
)
def test_changes_that_break_older_sql_are_not_additive(repo: Path, sql: str, reason: str):
    (repo / MIGRATIONS / "reshape.sql").write_text(sql + "\n")
    result = check(repo)
    assert result.returncode == 1
    assert "is not additive" in result.stderr and reason in result.stderr


def test_unique_index_waits_for_old_writers_without_requiring_an_export(repo: Path):
    merge(repo, "stop_duplicates.sql", "CREATE TABLE later (id TEXT);", 31)
    merge(repo, "recent.sql", "SELECT 1;", 3)
    contract = repo / MIGRATIONS / "unique_wave.sql"
    index = "CREATE UNIQUE INDEX waves_id ON waves(id);\n"
    contract.write_text("-- expand: recent\n" + index)
    assert "merged 3 days ago" in check(repo).stderr

    expand = "-- expand: stop_duplicates\n"
    contract.write_text(expand + index.replace("ON waves", "ON later"))
    assert "did not exist before stop_duplicates" in check(repo).stderr
    contract.write_text(expand + index + "ALTER TABLE waves ADD rank INTEGER NOT NULL;\n")
    assert "required without a default" in check(repo).stderr
    contract.write_text(expand + index)
    result = check(repo)
    assert result.returncode == 0, result.stderr
    assert "contract of stop_duplicates" in result.stdout


def test_a_unique_index_older_rows_never_enter_is_additive(repo: Path):
    (repo / MIGRATIONS / "local_machine.sql").write_text(
        "ALTER TABLE waves ADD COLUMN is_local INTEGER NOT NULL DEFAULT 0;\n"
        "CREATE UNIQUE INDEX waves_local ON waves(is_local) WHERE is_local=1;\n"
        "ALTER TABLE waves ADD COLUMN short_name TEXT;\n"
        "CREATE UNIQUE INDEX waves_name ON waves(id,lower(short_name)) "
        "WHERE short_name IS NOT NULL AND (id IS NOT NULL);\n"
    )
    result = check(repo)
    assert result.returncode == 0, result.stderr


def test_source_moves_keep_original_order_age_and_immutable_bytes(repo: Path):
    """A relocation is neither a new expand date nor a new migration identity."""
    merge(repo, "z_expand.sql", "ALTER TABLE waves ADD title TEXT;", days_ago=31)
    relocated = Path("rust/loopflow/src/store/migrations")
    (repo / relocated.parent).mkdir(parents=True)
    _git(repo, "mv", str(MIGRATIONS), str(relocated))
    _git(repo, "commit", "-qm", "move storage")
    _git(repo, "update-ref", "refs/remotes/origin/main", "HEAD")
    # The checkout can still be on either side of the move while main advances.
    _git(repo, "mv", str(relocated), str(MIGRATIONS))
    (repo / MIGRATIONS / "a_contract.sql").write_text(
        "-- expand: z_expand\n-- exports: /exports/waves.json\nALTER TABLE waves DROP COLUMN id;\n"
    )
    result = check(repo)
    assert result.returncode == 0, result.stderr
    assert "contract of z_expand (31 days)" in result.stdout
    # Read main's bytes from the path that exists there, not the checkout's path.
    (repo / MIGRATIONS / "z_expand.sql").write_text("SELECT 1;\n")
    result = check(repo)
    assert result.returncode != 0
    assert "z_expand.sql differs from origin/main" in result.stderr


def test_a_leaving_mark_names_a_current_member_and_a_task(repo: Path):
    marking = repo / MIGRATIONS / "stop_names.sql"
    marking.write_text("-- leaving: waves.id LOO-1\n-- leaving: graphs LOO-2\n")
    result = check(repo)
    assert result.returncode == 0, result.stderr

    marking.write_text("-- leaving: waves.colour LOO-1\n")
    result = check(repo)
    assert result.returncode == 1
    assert "marks waves.colour leaving, but no such table or column" in result.stderr

    marking.write_text("-- leaving: waves.id\n")
    result = check(repo)
    assert result.returncode == 1
    assert "is not `-- leaving: <table>[.<column>] <Task ID>`" in result.stderr


def test_a_contract_of_a_marking_migration_drops_only_marked_members(repo: Path):
    merge(repo, "add_name.sql", "ALTER TABLE waves ADD COLUMN name TEXT;\n", 40)
    merge(repo, "add_title.sql", "-- leaving: waves.name LOO-1\n-- leaving: graphs LOO-1\n", 31)
    contract = repo / MIGRATIONS / "drop_marked.sql"

    contract.write_text(CONTRACT + "ALTER TABLE waves DROP COLUMN id;\n")
    result = check(repo)
    assert result.returncode == 1
    assert "drops column waves.id, which add_title does not mark leaving" in result.stderr

    contract.write_text(CONTRACT + "ALTER TABLE waves DROP COLUMN name;\nDROP TABLE graphs;\n")
    result = check(repo)
    assert result.returncode == 0, result.stderr


def test_a_keeping_mark_names_a_member_marked_leaving(repo: Path):
    merge(repo, "stop_waves.sql", "-- leaving: waves LOO-1\n", 31)
    keeping = repo / MIGRATIONS / "keep.sql"

    keeping.write_text("-- keeping: waves LOO-2\n")
    result = check(repo)
    assert result.returncode == 0, result.stderr

    keeping.write_text("-- keeping: graphs LOO-2\n")
    result = check(repo)
    assert result.returncode == 1
    assert "keeps graphs, which no earlier migration marks leaving" in result.stderr

    keeping.write_text("-- keeping: pools LOO-2\n")
    result = check(repo)
    assert result.returncode == 1
    assert "keeps pools, but no such table or column exists" in result.stderr


@pytest.mark.parametrize("kept", ["-- keeping: graphs LOO-2\n", "-- keeping: waves.name LOO-2\n"])
def test_a_contract_cannot_drop_a_kept_member(repo: Path, kept: str):
    merge(repo, "add_name.sql", "ALTER TABLE waves ADD COLUMN name TEXT;\n", 40)
    merge(repo, "add_title.sql", "-- leaving: waves.name LOO-1\n-- leaving: graphs LOO-1\n", 31)
    merge(repo, "keep.sql", kept, 20)
    (repo / MIGRATIONS / "drop_marked.sql").write_text(
        CONTRACT + "ALTER TABLE waves DROP COLUMN name;\nDROP TABLE graphs;\n"
    )
    result = check(repo)
    assert result.returncode == 1
    assert "which add_title does not mark leaving or a later migration keeps" in result.stderr


def test_marking_a_kept_member_again_restarts_its_clock(repo: Path):
    merge(repo, "add_title.sql", "-- leaving: graphs LOO-1\n", 60)
    merge(repo, "keep_graphs.sql", "-- keeping: graphs LOO-2\n", 50)
    merge(repo, "stop_graphs.sql", "-- leaving: graphs LOO-3\n", 10)
    contract = repo / MIGRATIONS / "drop_graphs.sql"

    contract.write_text(CONTRACT + "DROP TABLE graphs;\n")
    result = check(repo)
    assert result.returncode == 1
    assert "which add_title does not mark leaving or a later migration keeps" in result.stderr

    contract.write_text(
        "-- expand: stop_graphs\n-- exports: ~/.lf/exports/graphs.json\nDROP TABLE graphs;\n"
    )
    result = check(repo)
    assert result.returncode == 1
    assert "contracts stop_graphs, which merged 10 days ago" in result.stderr
