"""The architecture map rejects unexplained durable and public boundaries."""

import sqlite3
import sys
from pathlib import Path

import pytest

from scripts import check_architecture as architecture


def _write(root: Path, path: str, text: str) -> None:
    target = root / path
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(text)


@pytest.fixture
def repo(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    monkeypatch.setattr(architecture, "LEAVING_REFERENCES", set())
    monkeypatch.setattr(architecture, "UNPRODUCED_CONTRACTS", set())
    _write(
        tmp_path,
        "docs/dev/reference.md",
        (
            """# Architecture

<!-- architecture-map:start -->
"""
            "| Concept | Truth and authority | Data structure | Persistence | "
            "Process owner | Public surface | External edge |\n"
            "| --- | --- | --- | --- | --- | --- | --- |\n"
            "| **Wave** | Goal | [`Wave`](../../rust/loopflow-execution/src/wave/types.rs) | "
            "`schema_migrations`, `waves`, `history.waves` | `lf` | `lf wave` | "
            "`provider:linear`, `process:git` |\n"
            """<!-- architecture-map:end -->

<!-- architecture-projections:start -->
| Projection | Authority copied | Freshness and consumer |
| --- | --- | --- |
<!-- architecture-projections:end -->

<!-- architecture-shims:start -->
| Seam | Current concept | Source and removal boundary |
| --- | --- | --- |
<!-- architecture-shims:end -->

<!-- architecture-vocabulary:start -->
| Retired term | Allowed scopes | Current language |
| --- | --- | --- |
| `Project Session` | — | Project Work |
<!-- architecture-vocabulary:end -->
"""
        ),
    )
    _write(tmp_path, "rust/loopflow-execution/src/wave/types.rs", "pub struct Wave;\n")
    _write(
        tmp_path,
        "rust/loopflow/src/lf/mod.rs",
        """pub enum Commands {
    Wave,
}
""",
    )
    _write(
        tmp_path,
        "rust/loopflow/Cargo.toml",
        """[[bin]]
name = "lf"
path = "src/bin/lf.rs"
""",
    )
    _write(
        tmp_path,
        "rust/loopflow-storage/src/provider.rs",
        """pub enum Provider { Linear }
impl Provider {
    pub fn as_str(self) -> &'static str {
        match self { Self::Linear => "linear" }
    }
}
""",
    )
    _write(
        tmp_path,
        "rust/loopflow-execution/src/edge.rs",
        'fn git() { let _ = std::process::Command::new("git"); }\n',
    )
    _write(
        tmp_path,
        "rust/loopflow-storage/src/migrations/0.1.001_initial.sql",
        "CREATE TABLE waves (id TEXT PRIMARY KEY);\n",
    )
    _write(
        tmp_path,
        "rust/loopflow-storage/src/history.rs",
        'const SCHEMA: &str = "CREATE TABLE {p}waves (id TEXT PRIMARY KEY);";\n',
    )
    _write(tmp_path, "Cargo.toml", "[workspace]\nmembers = []\n")
    for crate in ("loopflow-model", "loopflow-storage"):
        _write(tmp_path, f"rust/{crate}/Cargo.toml", f'[package]\nname = "{crate}"\n')
    for path, guard in (architecture.HUB_GUARD, architecture.CONFIG_GUARD):
        _write(tmp_path, path.as_posix(), f"#[test]\nfn {guard}() {{}}\n")
    return tmp_path


def _errors(repo: Path) -> str:
    return "\n".join(architecture.check_repository(repo).errors)


def test_clean_fixture_has_no_unexplained_architecture(repo: Path) -> None:
    report = architecture.check_repository(repo)

    assert report.ok, "\n".join(report.errors)


def test_migration_can_clear_a_required_value(repo: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    (repo / architecture.MIGRATIONS / "nullable_title.sql").write_text(
        "ALTER TABLE waves ADD COLUMN title TEXT NOT NULL;\n"
        "INSERT INTO waves VALUES ('one', 'title');\n"
        "ALTER TABLE waves ALTER COLUMN title DROP NOT NULL;\n"
        "UPDATE waves SET title = NULL;\n"
    )
    assert not _errors(repo)
    monkeypatch.setattr(sqlite3, "sqlite_version_info", (3, 51, 0))
    assert not _errors(repo)


def test_migration_error_names_file_and_sqlite_version(repo: Path) -> None:
    (repo / architecture.MIGRATIONS / "broken.sql").write_text("ALTER TABLE waves INVALID;")
    errors = _errors(repo)
    assert "broken.sql" in errors
    assert f"SQLite {sqlite3.sqlite_version}" in errors
    assert "syntax error" in errors


def test_renames_update_references_even_with_legacy_sqlite_defaults(
    repo: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    connect = sqlite3.connect

    def legacy_connect(database):
        conn = connect(database)
        conn.execute("PRAGMA legacy_alter_table = ON")
        return conn

    monkeypatch.setattr(sqlite3, "connect", legacy_connect)
    (repo / architecture.MIGRATIONS / "rename.sql").write_text(
        "CREATE TABLE old_items (id TEXT);"
        "CREATE VIEW items AS SELECT id FROM old_items;"
        "ALTER TABLE old_items RENAME TO new_items;"
        "SELECT * FROM items;"
        "DROP VIEW items;"
        "DROP TABLE new_items;"
    )
    assert not _errors(repo)


def test_new_durable_table_must_join_the_map(repo: Path) -> None:
    _write(
        repo,
        "rust/loopflow-storage/src/migrations/add_mirror.sql",
        """CREATE TABLE mirrors (id TEXT);
""",
    )

    assert "SQLite owner/mirror missing from map: mirrors" in _errors(repo)


def test_new_root_command_must_join_a_public_concept(repo: Path) -> None:
    commands = repo / "rust/loopflow/src/lf/mod.rs"
    commands.write_text(commands.read_text().replace("    Wave,", "    Wave,\n    Task,"))

    assert "public API missing from map: lf task" in _errors(repo)


def test_hidden_graph_command_is_internal_not_public(repo: Path) -> None:
    commands = repo / "rust/loopflow/src/lf/mod.rs"
    commands.write_text(
        commands.read_text().replace(
            "    Wave,",
            '    Wave,\n    #[command(name = "__context-block", hide = true)]\n    ContextBlock,',
        )
    )

    errors = _errors(repo)
    assert "public API missing from map: lf __context-block" not in errors
    assert "process boundary missing from map: lf __context-block" in errors

    _write(repo, ".lf/flows/internal.yaml", "- cmd: __context-block\n")

    assert architecture.check_repository(repo).ok


def test_new_binary_must_join_a_process_boundary(repo: Path) -> None:
    manifest = repo / "rust/loopflow/Cargo.toml"
    manifest.write_text(
        manifest.read_text()
        + """
[[bin]]
name = "keeper"
path = "src/bin/keeper.rs"
"""
    )

    assert "process boundary missing from map: keeper" in _errors(repo)


def test_new_provider_must_join_an_external_edge(repo: Path) -> None:
    providers = repo / "rust/loopflow-storage/src/provider.rs"
    providers.write_text(
        providers.read_text()
        .replace("Provider { Linear }", "Provider { Linear, Codex }")
        .replace(
            'Self::Linear => "linear"',
            'Self::Linear => "linear", Self::Codex => "codex"',
        )
    )

    assert "provider edge missing from map: provider:codex" in _errors(repo)


def test_one_owner_cannot_be_mapped_twice(repo: Path) -> None:
    architecture_doc = repo / "docs/dev/reference.md"
    architecture_doc.write_text(
        architecture_doc.read_text().replace(
            "<!-- architecture-map:end -->",
            "| **Other** | Goal | — | `waves` | — | — | — |\n<!-- architecture-map:end -->",
        )
    )

    assert "SQLite owner/mirror mapped more than once: waves" in _errors(repo)


def test_one_concept_name_cannot_describe_two_rows(repo: Path) -> None:
    architecture_doc = repo / "docs/dev/reference.md"
    architecture_doc.write_text(
        architecture_doc.read_text().replace(
            "<!-- architecture-map:end -->",
            "| **Wave** — alternate definition | — | — | — | — | — | — |\n"
            "<!-- architecture-map:end -->",
        )
    )

    assert "concept named more than once: Wave" in _errors(repo)


def test_retired_runtime_language_fails_outside_named_history(repo: Path) -> None:
    _write(repo, "README.md", "Start a project session.\n")

    assert "stale vocabulary 'Project Session' at README.md:1" in _errors(repo)


def test_retired_runtime_language_fails_in_website_source(repo: Path) -> None:
    _write(repo, "website/main.py", 'MODEL = "Project Session"\n')

    assert "stale vocabulary 'Project Session' at website/main.py:1" in _errors(repo)


def test_generated_website_docs_do_not_duplicate_the_authoritative_scan(repo: Path) -> None:
    _write(repo, "website/docs/dev/index.md", "Project Session\n")

    assert architecture.check_repository(repo).ok


@pytest.mark.parametrize("directory", [".lf/tmp/archive", ".lf/log", ".lf/prompts"])
def test_historical_evidence_does_not_define_current_architecture(
    repo: Path, directory: str
) -> None:
    _write(
        repo,
        f"{directory}/review.md",
        "Project Session\n# architecture-shim: retired-bridge\n",
    )

    assert architecture.check_repository(repo).ok

    _write(repo, ".lf/skills/review.md", "Project Session\n")

    assert "stale vocabulary 'Project Session' at .lf/skills/review.md:1" in _errors(repo)


def test_named_historical_sql_scope_accepts_retired_language(repo: Path) -> None:
    architecture_doc = repo / "docs/dev/reference.md"
    architecture_doc.write_text(
        architecture_doc.read_text().replace(
            "| `Project Session` | — | Project Work |",
            "| `Project Session` | `rust/loopflow-storage/src/migrations/` | Project Work |",
        )
    )
    migration = repo / "rust/loopflow-storage/src/migrations/0.1.001_initial.sql"
    migration.write_text(migration.read_text() + "-- Project Session history\n")

    assert architecture.check_repository(repo).ok


def test_unused_historical_scope_fails(repo: Path) -> None:
    architecture_doc = repo / "docs/dev/reference.md"
    architecture_doc.write_text(
        architecture_doc.read_text().replace(
            "| `Project Session` | — | Project Work |",
            "| `Project Session` | `release/` | Project Work |",
        )
    )

    assert "unused vocabulary scope 'release/' for Project Session" in _errors(repo)


def test_new_compatibility_marker_must_join_the_seam_inventory(repo: Path) -> None:
    _write(repo, "scripts/bridge.py", "# architecture-shim: surprise\n")

    assert "compatibility seam missing from map: shim:surprise" in _errors(repo)


def test_declared_compatibility_seam_needs_a_source_marker(repo: Path) -> None:
    architecture_doc = repo / "docs/dev/reference.md"
    architecture_doc.write_text(
        architecture_doc.read_text().replace(
            "<!-- architecture-shims:end -->",
            "| `shim:ghost` | Current model | Remove when history expires. |\n"
            "<!-- architecture-shims:end -->",
        )
    )

    assert "compatibility seam has no source marker: shim:ghost" in _errors(repo)


def test_new_dto_projection_must_join_the_projection_inventory(repo: Path) -> None:
    _write(repo, "tests/fixtures/dto/example.json", "{}\n")

    assert "read projection missing from map: tests/fixtures/dto/" in _errors(repo)


def test_dead_authoritative_link_fails(repo: Path) -> None:
    architecture_doc = repo / "docs/dev/reference.md"
    architecture_doc.write_text(
        architecture_doc.read_text().replace("wave/types.rs", "wave/missing.rs")
    )

    assert "architecture link has no target" in _errors(repo)


def test_history_tables_have_their_own_inventory(repo: Path) -> None:
    doc = repo / architecture.ARCHITECTURE
    doc.write_text(doc.read_text().replace(", `history.waves`", ""))
    assert "SQLite owner/mirror missing from map: history.waves" in _errors(repo)


@pytest.mark.parametrize("stale", ["removed_table", "history.removed_table", "removed_table.id"])
def test_stale_persistence_entries_fail_even_when_all_live_tables_are_mapped(
    repo: Path, stale: str
) -> None:
    doc = repo / architecture.ARCHITECTURE
    doc.write_text(doc.read_text().replace("`history.waves`", f"`history.waves`, `{stale}`"))
    assert f"stale Persistence entry: {stale}" in _errors(repo)


def test_column_reference_checks_its_table_without_counting_as_another_owner(repo: Path) -> None:
    doc = repo / architecture.ARCHITECTURE
    doc.write_text(doc.read_text().replace("`waves`", "`waves` (key `waves.id`)"))
    assert architecture.check_repository(repo).ok


@pytest.mark.parametrize(
    "sql",
    [
        "select * FROM waves",
        "select * from main.waves",
        "select * FROM x JOIN [waves] w ON 1=1",
        'INSERT INTO "waves" VALUES (?)',
        "UPDATE OR IGNORE waves SET id=1",
        "DELETE FROM `waves`",
        "DROP TABLE IF EXISTS waves",
    ],
)
def test_new_production_sql_cannot_touch_a_leaving_table(repo: Path, sql: str) -> None:
    _write(repo, f"{architecture.MIGRATIONS}/mark.sql", "-- leaving: waves LOO-42\n")
    path = "rust/loopflow-storage/src/new_reader.rs"
    _write(repo, path, f'fn query() -> &\'static str {{ r#"{sql}"# }}\n')
    assert f"production SQL references leaving table waves: {path}" in _errors(repo)


@pytest.mark.parametrize(
    ("sql", "table"),
    [
        ('INSERT OR REPLACE INTO main."workspaces" VALUES (?)', "workspaces"),
        ("REPLACE INTO pull_requests VALUES (?)", "pull_requests"),
        ("WITH changed AS (SELECT 1) UPDATE OR FAIL [Workspaces] SET base_commit=''", "workspaces"),
        ("DELETE FROM `pull_requests` WHERE id=?", "pull_requests"),
    ],
)
def test_only_workspace_storage_can_write_its_tables(repo: Path, sql: str, table: str) -> None:
    path = "rust/loopflow-storage/src/other_writer.rs"
    _write(repo, path, f'const SQL: &str = r#"{sql}"#;\n')
    assert f"Workspace SQL writes {table} outside its storage module at {path}:1" in _errors(repo)


@pytest.mark.parametrize(
    "writer",
    [
        "reserve_workspace",
        "sync_workspace",
        "reserve_workspace_pr",
        "attach_workspace_pr",
        "record_workspace_pr_copy",
        "settle_unowned_pr",
        "end_unowned_workspace",
    ],
)
def test_only_workspace_ops_can_call_workspace_writes(repo: Path, writer: str) -> None:
    path = "rust/loopflow-execution/src/ops/other_writer.rs"
    _write(repo, path, f"fn write() {{ SqliteStore::{writer}(store, id) }}\n")
    assert f"Workspace write {writer} outside ops/workspace at {path}:1" in _errors(repo)


def test_only_workspace_ops_can_materialize_workspaces(repo: Path) -> None:
    git = str(architecture.GIT_WORKTREES)
    _write(
        repo,
        git,
        "pub(crate) fn materialize_workspace() {}\n"
        "fn bypass() { materialize_workspace() }\n"
        "#[cfg(test)]\nfn fixture() { materialize_workspace() }\n",
    )
    other = "rust/loopflow-execution/src/ops/checkout.rs"
    _write(repo, other, "fn bypass() { git::worktrees::materialize_workspace() }\n")
    _write(repo, str(architecture.WORKSPACE_OPS), "fn place() { materialize_workspace() }\n")
    assert [error for error in _errors(repo).splitlines() if "materialize_workspace" in error] == [
        f"materialize_workspace outside ops/workspace at {git}:2",
        f"materialize_workspace outside ops/workspace at {other}:1",
    ]


@pytest.mark.parametrize(
    "command",
    [
        'git(&["worktree", "add", path]);',
        'cmd.args([r#"worktree"#, /* subcommand */ "add"]);',
        'cmd.arg("worktree")\n    .arg("add");',
        'shell(r#"git -C repo worktree add --detach checkout"#);',
        r'shell("git worktree\tadd checkout");',
    ],
)
def test_raw_worktree_add_must_stay_in_git_worktrees(repo: Path, command: str) -> None:
    paths = [
        str(architecture.GIT_WORKTREES.with_name("mod.rs")),
        str(architecture.WORKSPACE_OPS),
        "rust/loopflow/src/lf/commands/checkout.rs",
    ]
    for path in paths:
        _write(repo, path, f"fn bypass() {{\n    {command}\n}}\n")

    assert sorted(error for error in _errors(repo).splitlines() if "git worktree add" in error) == [
        f"git worktree add outside git/worktrees at {path}:2" for path in sorted(paths)
    ]


def test_raw_worktree_add_check_allows_git_worktrees_comments_and_tests(repo: Path) -> None:
    add = 'fn add() { git(&["worktree", "add", path]); }\n'
    _write(repo, str(architecture.GIT_WORKTREES), add)
    _write(
        repo,
        "rust/loopflow-execution/src/ops/checkout.rs",
        "// git worktree add checkout\n"
        '/* git(&["worktree", "add", path]); */\n'
        'fn move_checkout() { git(&["worktree", "move", old, new]); }\n'
        "#[cfg(test)]\n" + add,
    )
    assert architecture.check_repository(repo).ok


def test_workspace_writer_check_allows_reads_tests_and_the_owner(repo: Path) -> None:
    _write(
        repo,
        "rust/loopflow-storage/src/read_workspace.rs",
        'const READ: &str = "SELECT * FROM workspaces JOIN pull_requests";\n'
        '#[cfg(test)]\nconst WRITE: &str = "DELETE FROM pull_requests";\n',
    )
    _write(
        repo, str(architecture.WORKSPACE_STORAGE), 'const SQL: &str = "DELETE FROM workspaces";\n'
    )
    _write(
        repo,
        str(architecture.WORKSPACE_OPS),
        "fn end() { store.end_unowned_workspace(id) }\n",
    )
    assert architecture.check_repository(repo).ok


@pytest.mark.parametrize(
    "literal",
    ['"SELECT id FROM \\\n         waves"', r'"SELECT id\nFROM waves"', r'"SELECT id FROM\twaves"'],
)
def test_rust_escapes_cannot_hide_a_leaving_table(repo: Path, literal: str) -> None:
    _write(repo, f"{architecture.MIGRATIONS}/mark.sql", "-- leaving: waves LOO-42\n")
    path = "rust/loopflow-storage/src/new_reader.rs"
    _write(repo, path, f"fn query() -> &'static str {{ {literal} }}\n")
    assert f"production SQL references leaving table waves: {path}" in _errors(repo)


def test_sql_in_tests_comments_or_ordinary_identifiers_is_not_production(repo: Path) -> None:
    _write(repo, f"{architecture.MIGRATIONS}/mark.sql", "-- leaving: waves LOO-42\n")
    _write(
        repo,
        "rust/loopflow-storage/src/samples.rs",
        """
// let sql = "SELECT * FROM waves";
#[cfg(test)]
#[path = "fixture.rs"]
mod samples;
#[cfg(test)]
mod tests {
    const SQL: &str = r#"} FROM waves"#;
    const ALSO_SQL: &str = "SELECT * FROM waves";
}
#[cfg(any(test, feature = "test-support"))]
pub fn sample() -> &'static str { "SELECT * FROM waves" }
fn waves() {}
""",
    )
    _write(repo, "rust/loopflow-storage/src/fixture.rs", 'const SQL: &str = "FROM waves";')
    assert architecture.check_repository(repo).ok


def test_commented_cfg_cannot_hide_a_production_module(repo: Path) -> None:
    _write(repo, f"{architecture.MIGRATIONS}/mark.sql", "-- leaving: waves LOO-42\n")
    _write(repo, "rust/loopflow-storage/src/lib.rs", "// #[cfg(test)]\nmod reader;\n")
    reader = "rust/loopflow-storage/src/reader.rs"
    _write(repo, reader, 'const SQL: &str = "SELECT * FROM waves";')
    assert f"production SQL references leaving table waves: {reader}" in _errors(repo)


def test_leaving_exemption_expires_when_reference_is_gone(
    repo: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _write(repo, f"{architecture.MIGRATIONS}/mark.sql", "-- leaving: waves LOO-42\n")
    path = "rust/loopflow-storage/src/old_reader.rs"
    monkeypatch.setattr(architecture, "LEAVING_REFERENCES", {("waves", path)})
    _write(repo, path, 'const SQL: &str = "SELECT * FROM waves";')
    assert architecture.check_repository(repo).ok
    (repo / path).unlink()
    assert f"stale leaving-table exemption for waves: {path}" in _errors(repo)


def test_keeping_a_table_does_not_keep_a_column_or_its_exemption(
    repo: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    base = architecture.MIGRATIONS
    _write(repo, f"{base}/mark.sql", "-- leaving: waves LOO-42\n-- leaving: waves.id LOO-42\n")
    _write(repo, f"{base}/resume.sql", "-- keeping: waves LOO-43\n")
    path = "rust/loopflow-storage/src/old_reader.rs"
    _write(repo, path, 'const SQL: &str = "SELECT id FROM waves";')
    assert architecture.check_repository(repo).ok
    monkeypatch.setattr(architecture, "LEAVING_REFERENCES", {("waves", path)})
    assert f"stale leaving-table exemption for waves: {path}" in _errors(repo)


@pytest.mark.parametrize(
    ("path", "dependency", "source"),
    [
        ("work.rs", "git", "use crate::git;"),
        ("work/nested.rs", "linear", "pub use crate::{ops::{\n linear::{self, call},\n work}};"),
        ("work/nested.rs", "git", "fn call() { crate::git :: root(); }"),
        ("workspace.rs", "linear", "use crate::{ops::{linear, tracker}};"),
        ("workspace/branch.rs", "linear", "fn call() { crate::ops::linear::close(); }"),
        ("run.rs", "linear", "fn call() { super::linear::close(); }"),
        ("run/state.rs", "linear", "pub use crate::linear::tracker;"),
    ],
)
def test_ops_seams_reject_imports_and_qualified_calls(
    repo: Path, path: str, dependency: str, source: str
) -> None:
    _write(repo, (architecture.OPS / path).as_posix(), source)
    seam = path.split("/")[0].removesuffix(".rs")
    report = architecture.check_repository(repo)
    assert f"ops/{seam} seam forbids {dependency}/" in "\n".join(report.errors)
    assert next(s for s in report.ops_seams if s.name == f"ops/{seam}").status == "FAIL"


def test_planning_mutations_stay_in_work_ops(repo: Path) -> None:
    owner = (architecture.OPS / "work.rs").as_posix()
    caller = "rust/loopflow/src/example.rs"
    mutation = "fn save() { store.edit_work_settings(); }"
    _write(repo, owner, mutation)
    _write(repo, caller, mutation)
    report = architecture.check_repository(repo)
    assert report.errors == [f"route edit_work_settings through ops/work: {caller}"]
    _write(repo, caller, "#[cfg(test)] " + mutation)
    assert architecture.check_repository(repo).ok


def test_zero_file_ops_seams_are_pending_in_text_and_json(
    repo: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    _write(
        repo,
        (architecture.OPS / "run.rs").as_posix(),
        "#[cfg(test)] fn fixture() { crate::linear::probe(); }\nfn read() {}",
    )
    report = architecture.check_repository(repo)
    assert report.ok
    architecture._print_report(report)
    output = capsys.readouterr().out
    assert "PENDING  ops/work seam: 0 files scanned" in output
    assert "PENDING  ops/workspace seam: 0 files scanned" in output
    assert "PASS  ops/run seam: 1 files scanned" in output
    assert [(seam["status"], seam["files_scanned"]) for seam in report.to_dict()["ops_seams"]] == [
        ("PENDING", 0),
        ("PENDING", 0),
        ("PASS", 1),
    ]


@pytest.mark.parametrize(
    ("crate", "dependency", "section"),
    [
        ("loopflow-model", "loopflow-storage", "[dependencies]"),
        ("loopflow-model", "loopflow", "[build-dependencies]"),
        ("loopflow-storage", "loopflow-execution", "[target.'cfg(unix)'.dependencies]"),
    ],
)
def test_crate_boundaries_reject_aliases_and_workspace_inheritance(
    repo: Path, crate: str, dependency: str, section: str
) -> None:
    _write(repo, "Cargo.toml", f'[workspace.dependencies]\nupward = {{ package = "{dependency}" }}')
    _write(repo, f"rust/{crate}/Cargo.toml", f"{section}\nupward = {{ workspace = true }}\n")
    assert f"{crate} must not depend on {dependency}" in _errors(repo)


@pytest.mark.parametrize("guard", [architecture.HUB_GUARD, architecture.CONFIG_GUARD])
def test_removed_behavioral_test_fails_default_mode(repo: Path, guard: tuple[Path, str]) -> None:
    path, name = guard
    _write(repo, path.as_posix(), f"// #[test] fn {name}() {{}}")
    assert f"missing behavioral guard {name}: {path}" in _errors(repo)


def test_behavioral_mode_runs_focused_guards_and_surfaces_failures(
    repo: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    calls = []
    real_run = architecture.subprocess.run

    def run(args, **kwargs):
        if args[0] == "cargo":
            calls.append(args[-1])
            assert "LF_HOME" not in kwargs["env"]
            assert kwargs["stdin"] == architecture.subprocess.DEVNULL
            if len(calls) == 2:
                return architecture.subprocess.CompletedProcess(
                    args, 1, "test result: FAILED. 0 passed;\n"
                )
            count = 0 if len(calls) == 3 else 1
            return architecture.subprocess.CompletedProcess(
                args, 0, f"test result: ok. {count} passed;\n"
            )
        return real_run(args, **kwargs)

    monkeypatch.setattr(architecture, "REPO_ROOT", repo)
    monkeypatch.setattr(architecture.subprocess, "run", run)
    monkeypatch.setenv("LF_HOME", str(repo))
    monkeypatch.setattr(sys, "argv", ["check_architecture.py"])
    assert architecture.main() == 0
    assert not calls
    monkeypatch.setattr(sys, "argv", ["check_architecture.py", "--behavioral", "--json"])
    assert architecture.main() == 1
    assert calls == [
        "contract::",
        f"sqlite::plan_carriers::tests::{architecture.HUB_GUARD[1]}",
        f"config_tests::{architecture.CONFIG_GUARD[1]}",
    ]
    output = capsys.readouterr().out
    assert f"behavioral guard failed: {calls[1]}" in output
    assert f"behavioral guard ran no tests: {calls[2]}" in output


def test_new_contract_needs_a_producer_or_a_pinned_entry(repo: Path) -> None:
    _write(repo, f"{architecture.CONTRACTS}/work.rs", "pub struct Draft;")
    _write(repo, "rust/loopflow/src/other.rs", "pub struct Draft; // contract::Draft")
    _write(repo, "rust/loopflow/tests/producer.rs", "use loopflow_model::contract::Draft;")
    assert "new unproduced contract: Draft" in _errors(repo)


def test_contract_ratchet_expires_when_production_adopts_the_type(
    repo: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _write(repo, f"{architecture.CONTRACTS}/work.rs", "pub struct Draft;")
    monkeypatch.setattr(architecture, "UNPRODUCED_CONTRACTS", {"Draft"})
    assert architecture.check_repository(repo).ok
    _write(repo, "rust/loopflow/src/producer.rs", "use loopflow_model::{contract::{\n Draft}};")
    assert "stale unproduced-contract entry: Draft" in _errors(repo)


@pytest.mark.parametrize("name", ["WorkRecord", "RunAdmitResponse"])
def test_contract_types_reject_filler_suffixes(
    repo: Path, monkeypatch: pytest.MonkeyPatch, name: str
) -> None:
    _write(repo, f"{architecture.CONTRACTS}/work.rs", f"pub struct {name};")
    monkeypatch.setattr(architecture, "UNPRODUCED_CONTRACTS", {name})
    assert f"contract type {name} uses filler suffix" in _errors(repo)
