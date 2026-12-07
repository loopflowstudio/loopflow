"""The merge gate protects migration history, older SQL, and live capture lookups."""

import datetime as dt
import os
import sqlite3
import subprocess
import sys
from dataclasses import replace
from pathlib import Path

import check_migrations as gate
import pytest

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


def test_merged_history_left_alone_passes(repo: Path):
    result = check(repo)
    assert result.returncode == 0, result.stderr
    assert "no unmerged migration" in result.stdout


def test_package_order_records_merge_order_without_unmerged_slugs(repo: Path):
    merge(repo, "a_later_migration.sql", "CREATE TABLE later (id TEXT);", days_ago=0)
    command = [sys.executable, "scripts/check_migrations.py", "--write-package-order"]
    result = subprocess.run(command, cwd=repo, capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    snapshot = repo / "rust/loopflow-storage/migration-order.txt"
    assert snapshot.read_text() == "task_graphs\na_later_migration\n"

    (repo / MIGRATIONS / "unfinished.sql").write_text("CREATE TABLE unfinished (id TEXT);")
    result = subprocess.run(command, cwd=repo, capture_output=True, text=True)
    assert result.returncode != 0
    assert snapshot.read_text() == "task_graphs\na_later_migration\n"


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


SESSIONS = """
    CREATE TABLE agent_sessions (
        id TEXT PRIMARY KEY, title TEXT, title_source TEXT, input_published INTEGER,
        cwd TEXT, created_at INTEGER, current_capture INTEGER
    );
"""
INPUTS = """
    CREATE TABLE session_inputs (
        seq INTEGER, session_id TEXT, receipt_key TEXT, observed_at INTEGER, payload TEXT
    );
"""
EXPAND_CAPTURES = """
    CREATE TABLE session_captures AS
        SELECT seq, session_id, receipt_key, observed_at, payload FROM session_inputs;
"""
LEAVING_INPUTS = "-- leaving: session_inputs LOO-1\n"
CAPTURE_CONTRACT = "-- expand: expand_captures\n-- exports: /exports/session-inputs.json\n"


@pytest.fixture
def capture_repo(repo: Path) -> Path:
    merge(repo, "session_capture.sql", SESSIONS + INPUTS, days_ago=40)
    return repo


def test_an_additive_migration_keeps_the_live_capture(capture_repo: Path):
    (capture_repo / MIGRATIONS / "add_note.sql").write_text("ALTER TABLE waves ADD note TEXT;")
    result = check(capture_repo)
    assert result.returncode == 0, result.stderr
    assert "capture lookup ok: session_inputs by receipt_key" in result.stdout


def test_an_expand_keeps_the_live_capture_in_both_relations(capture_repo: Path):
    (capture_repo / MIGRATIONS / "expand_captures.sql").write_text(EXPAND_CAPTURES + LEAVING_INPUTS)
    result = check(capture_repo)
    assert result.returncode == 0, result.stderr
    assert "capture lookup ok: session_inputs by receipt_key" in result.stdout


def test_a_readable_projection_preserves_the_lookup():
    conn = sqlite3.connect(":memory:")
    lookup = gate.SUPPORTED_CAPTURE_LOOKUP
    conn.executescript(SESSIONS + INPUTS + lookup.seed_sql)
    conn.executescript(
        "ALTER TABLE session_inputs RENAME TO session_captures;"
        "CREATE VIEW session_inputs AS "
        "SELECT seq, session_id, receipt_key FROM session_captures;"
    )
    gate._verify_capture(conn, lookup, "project_captures.sql")


def test_the_december_shape_move_passes_schema_comparison_but_strands_old_readers(capsys):
    conn = sqlite3.connect(":memory:")
    lookup = gate.SUPPORTED_CAPTURE_LOOKUP
    old_lookup = gate.CaptureLookup(
        name="session_events captured by receipt_key",
        seed_sql=lookup.seed_sql.replace(
            "session_inputs(seq,", "session_events(seq, kind,"
        ).replace(f"VALUES ({gate.PROBE_SEQ},", f"VALUES ({gate.PROBE_SEQ}, 'captured',"),
        query=lookup.query.replace("session_inputs", "session_events") + " AND c.kind='captured'",
    )
    conn.executescript(
        SESSIONS
        + INPUTS.replace("session_inputs (", "session_events (kind TEXT,")
        + old_lookup.seed_sql
    )
    gate._verify_capture(conn, old_lookup, "origin/main")
    before = gate._schema(conn)

    name = "move_captures.sql"
    gate._apply(
        conn,
        name,
        INPUTS
        + """
        INSERT INTO session_inputs(seq, session_id, receipt_key, observed_at, payload)
        SELECT seq, session_id, receipt_key, observed_at, payload FROM session_events
        WHERE kind = 'captured';
        DELETE FROM session_events WHERE kind = 'captured';
        """,
    )
    assert gate._compare(before, gate._schema(conn)) == ([], [])
    gate._verify_capture(conn, lookup, name)
    with pytest.raises(SystemExit) as failure:
        gate._verify_capture(conn, old_lookup, name)
    assert failure.value.code == 1
    assert (
        f"{name} broke capture lookup {old_lookup.name!r}: returned no owner row"
        in capsys.readouterr().err
    )


@pytest.mark.parametrize(
    ("sql", "reason"),
    [
        ("DELETE FROM session_inputs;", "returned no owner row"),
        (
            "INSERT INTO session_inputs(seq, session_id, receipt_key) "
            "SELECT seq, session_id, receipt_key FROM session_inputs;",
            "returned duplicate owner rows",
        ),
        (
            "INSERT INTO agent_sessions(id, current_capture) "
            "SELECT 'session_other', seq FROM session_inputs;"
            "UPDATE session_inputs SET session_id = 'session_other';",
            "got ('session_other', 42)",
        ),
        ("UPDATE session_inputs SET seq = 43;", "43)"),
        ("UPDATE agent_sessions SET current_capture = NULL;", "broken current_capture"),
        ("DELETE FROM agent_sessions;", "broken current_capture"),
    ],
)
def test_a_broken_capture_lookup_names_the_first_bad_migration(
    capture_repo: Path, sql: str, reason: str
):
    name = "a_break_capture.sql"
    (capture_repo / MIGRATIONS / name).write_text(sql)
    (capture_repo / MIGRATIONS / "b_unrelated.sql").write_text("ALTER TABLE waves ADD note TEXT;")
    result = check(capture_repo)
    assert result.returncode == 1
    assert f"{name} broke capture lookup 'session_inputs by receipt_key':" in result.stderr
    assert reason in result.stderr


@pytest.mark.parametrize(
    ("age", "mark", "header", "reason"),
    [
        (3, LEAVING_INPUTS, CAPTURE_CONTRACT, "merged 3 days ago"),
        (31, "-- leaving: waves LOO-1\n", CAPTURE_CONTRACT, "does not mark leaving"),
        (31, LEAVING_INPUTS, "-- expand: expand_captures\n", "-- exports:"),
        (31, LEAVING_INPUTS, CAPTURE_CONTRACT, "the lookup no longer runs"),
    ],
)
def test_a_capture_contract_needs_staging_and_a_repin(
    capture_repo: Path, age: int, mark: str, header: str, reason: str
):
    merge(capture_repo, "expand_captures.sql", EXPAND_CAPTURES + mark, days_ago=age)
    name = "drop_inputs.sql"
    (capture_repo / MIGRATIONS / name).write_text(header + "DROP TABLE session_inputs;")
    result = check(capture_repo)
    assert result.returncode == 1
    assert name in result.stderr and reason in result.stderr
    if reason == "the lookup no longer runs":
        assert "broke capture lookup 'session_inputs by receipt_key'" in result.stderr


def test_an_aged_contract_with_a_repinned_lookup_passes(capture_repo: Path, monkeypatch, capsys):
    merge(capture_repo, "expand_captures.sql", EXPAND_CAPTURES + LEAVING_INPUTS, days_ago=31)
    (capture_repo / MIGRATIONS / "drop_inputs.sql").write_text(
        CAPTURE_CONTRACT + "DROP TABLE session_inputs;"
    )
    lookup = gate.SUPPORTED_CAPTURE_LOOKUP
    monkeypatch.setattr(
        gate,
        "SUPPORTED_CAPTURE_LOOKUP",
        replace(
            lookup,
            name="session_captures by receipt_key",
            seed_sql=lookup.seed_sql.replace("session_inputs", "session_captures"),
            query=lookup.query.replace("session_inputs", "session_captures"),
        ),
    )
    monkeypatch.setattr(gate, "REPO_ROOT", capture_repo)
    monkeypatch.setattr(gate, "MIGRATIONS_DIR", capture_repo / MIGRATIONS)
    monkeypatch.setattr(sys, "argv", [str(SCRIPT)])
    gate.main()
    output = capsys.readouterr().out
    assert "capture lookup ok: session_captures by receipt_key" in output
    assert "drop_inputs.sql: contract of expand_captures" in output


def test_an_aged_unrelated_contract_can_still_break_the_lookup(capture_repo: Path):
    merge(capture_repo, "add_title.sql", "-- leaving: waves LOO-1\n", days_ago=31)
    (capture_repo / MIGRATIONS / "drop_waves.sql").write_text(
        CONTRACT + "DROP TABLE waves; DELETE FROM session_inputs;"
    )
    result = check(capture_repo)
    assert result.returncode == 1
    assert (
        "drop_waves.sql broke capture lookup 'session_inputs by receipt_key': returned no owner row"
        in result.stderr
    )


@pytest.mark.parametrize(
    "inputs", ["", "CREATE VIEW session_inputs AS SELECT seq FROM missing_captures;"]
)
def test_the_base_schema_must_admit_the_probe_even_without_a_candidate(repo: Path, inputs: str):
    merge(repo, "sessions.sql", SESSIONS + inputs, days_ago=31)
    result = check(repo)
    assert result.returncode == 1
    assert (
        "origin/main could not seed capture lookup 'session_inputs by receipt_key'" in result.stderr
    )


def test_replay_allows_a_rebuild_but_rejects_dangling_foreign_keys(capsys):
    conn = sqlite3.connect(":memory:")
    conn.executescript(
        """
        PRAGMA foreign_keys = ON;
        CREATE TABLE parent (id INTEGER PRIMARY KEY);
        CREATE TABLE child (parent_id INTEGER REFERENCES parent(id));
        INSERT INTO parent(id) VALUES (1);
        """
    )
    conn.execute("INSERT INTO child(parent_id) VALUES (1)")
    gate._apply(
        conn,
        "rebuild.sql",
        """
        CREATE TABLE replacement(id INTEGER PRIMARY KEY);
        INSERT INTO replacement(id) SELECT id FROM parent;
        DROP TABLE parent;
        ALTER TABLE replacement RENAME TO parent;
        """,
    )
    assert conn.execute("PRAGMA foreign_keys").fetchone() == (1,)
    with pytest.raises(SystemExit) as failure:
        gate._apply(conn, "delete_parent.sql", "DELETE FROM parent;")
    assert failure.value.code == 1
    assert "delete_parent.sql produced an invalid foreign key in child" in capsys.readouterr().err
