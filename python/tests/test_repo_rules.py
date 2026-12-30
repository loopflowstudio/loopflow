import json
import subprocess
from pathlib import Path

import pytest

from scripts.check_repo_rules import check_commit_message, check_repository


def _write(root: Path, relative: str, content: str) -> None:
    target = root / relative
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(content)


def test_current_repository_passes_all_rules() -> None:
    assert check_repository() == []


def test_rejects_non_empty_init_py(tmp_path: Path) -> None:
    _write(tmp_path, "python/pkg/__init__.py", "from .a import x\n")
    errors = check_repository(tmp_path)
    assert any("non-empty __init__.py" in error for error in errors)


def test_rejects_wildcard_super_import_in_production_rust(tmp_path: Path) -> None:
    _write(tmp_path, "rust/loopflow/src/foo.rs", "use super::*;\n")
    _write(
        tmp_path,
        "rust/loopflow/src/bar.rs",
        "#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
    )
    errors = check_repository(tmp_path)
    assert len(errors) == 1
    assert "foo.rs:1" in errors[0]


def test_literal_outcome_unknown_requires_unconfirmed_outside_engine(tmp_path: Path) -> None:
    literal = 'Error::new(ErrorCode::OutcomeUnknown, "lost");\n'
    _write(tmp_path, "rust/loopflow-execution/src/engine/mod.rs", literal)
    _write(tmp_path, "rust/loopflow/target/generated.rs", literal)
    _write(tmp_path, "rust/loopflow/src/write.rs", literal)
    _write(
        tmp_path,
        "rust/loopflow/tests/write.rs",
        'Error::unconfirmed("lost");\n'
        'Error::new(code, "lost");\n'
        'crate::engine::Error::machine(\n    crate::engine::ErrorCode::OutcomeUnknown, "lost");\n',
    )
    errors = check_repository(tmp_path)
    assert len(errors) == 2
    assert "src/write.rs:1" in errors[0]
    assert "tests/write.rs:3" in errors[1]
    assert all("Error::unconfirmed" in error for error in errors)


def test_rejects_serde_default_in_wire_dto(tmp_path: Path) -> None:
    _write(
        tmp_path,
        "rust/loopflow/src/server/wire.rs",
        "#[derive(Deserialize)]\nstruct Wire {\n    #[serde(default)]\n    x: bool,\n}\n",
    )
    errors = check_repository(tmp_path)
    assert any("wire DTO default forbidden" in error for error in errors)


def test_rejects_prohibited_parallel_filenames(tmp_path: Path) -> None:
    _write(tmp_path, "python/v2_runner.py", "")
    _write(tmp_path, "rust/loopflow/src/server_old.rs", "")
    errors = check_repository(tmp_path)
    assert len(errors) == 2


@pytest.mark.parametrize("command", ["cargo test", "uv run python scripts/check_repo_rules.py"])
def test_rejects_unpinned_workflow_action_and_shallow_job(tmp_path: Path, command: str) -> None:
    _write(
        tmp_path,
        ".github/workflows/ci.yml",
        (
            "name: CI\n"
            "jobs:\n"
            "  build:\n"
            "    steps:\n"
            "      - uses: actions/checkout@v4\n"
            f"      - run: {command}\n"
        ),
    )
    errors = check_repository(tmp_path)
    assert any("unpinned workflow action" in error for error in errors)
    assert any("without fetch-depth: 0" in error for error in errors)


def test_rejects_swift_isolated_deinit_and_async_wait_until_exit(tmp_path: Path) -> None:
    _write(
        tmp_path,
        "swift/LoopflowMac/Bad.swift",
        (
            "final class Bad {\n"
            "    isolated deinit {}\n"
            "    func run() async {\n"
            "        process.waitUntilExit()\n"
            "    }\n"
            "}\n"
        ),
    )
    errors = check_repository(tmp_path)
    assert any("isolated deinit" in error for error in errors)
    assert any("waitUntilExit()" in error for error in errors)


def test_rejects_website_css_important_and_hex(tmp_path: Path) -> None:
    _write(
        tmp_path,
        "website/static/style.css",
        ".a { color: #ff0000 !important; }\n",
    )
    errors = check_repository(tmp_path)
    assert any("!important" in error for error in errors)
    assert any("hardcoded hex" in error for error in errors)


def test_rejects_harness_depending_on_storage(tmp_path: Path) -> None:
    _write(
        tmp_path,
        "rust/loopflow-harness/Cargo.toml",
        (
            '[package]\nname = "loopflow-harness"\n[dependencies]\n'
            'loopflow-storage = { path = "../loopflow-storage" }\n'
        ),
    )
    errors = check_repository(tmp_path)
    assert any("loopflow-storage" in error for error in errors)


def test_rejects_ai_attribution_commit_footer() -> None:
    assert check_commit_message("Fix parser\n\nCo-Authored-By: Claude <noreply@anthropic.com>\n")
    assert check_commit_message("Fix parser\n") == []


def test_rejects_wire_dto_default_derive(tmp_path: Path) -> None:
    _write(
        tmp_path,
        "rust/loopflow/src/server/wire.rs",
        "#[derive(Debug, Deserialize, Default)]\nstruct Wire { x: bool }\n",
    )
    errors = check_repository(tmp_path)
    assert any("Default derive forbidden" in error for error in errors)


def test_rejects_oversized_agents_md(tmp_path: Path) -> None:
    _write(tmp_path, "AGENTS.md", "x" * 20_000)
    errors = check_repository(tmp_path)
    assert any("AGENTS.md is 20000 bytes" in error for error in errors)


def test_rejects_bad_skill_frontmatter_and_oversized_qa(tmp_path: Path) -> None:
    _write(
        tmp_path,
        "rust/loopflow-definitions/src/builtins/task/skill/real.md",
        "---\ndocs: README.md\n---\nBody.\n",
    )
    _write(
        tmp_path,
        ".lf/skills/ghost.md",
        "---\nextends: builtin\n---\nBody.\n",
    )
    _write(
        tmp_path,
        ".lf/qa/bloated.md",
        "Read when testing.\n" + ("line\n" * 160),
    )
    errors = check_repository(tmp_path)
    assert any("must not declare 'docs'" in error for error in errors)
    assert any("no matching builtin skill" in error for error in errors)
    assert any("exceeds QA playbook limit" in error for error in errors)


_SCHEMA = "tests/fixtures/dto/server_schema.json"


def _git(root: Path, *args: str) -> str:
    git = ["git", "-c", "user.email=test@example.com", "-c", "user.name=Test"]
    return subprocess.check_output(
        [*git, "-c", "commit.gpgsign=false", *args], cwd=root, text=True
    ).strip()


def _schema(root: Path, revision: int, **fields: object) -> None:
    _write(root, _SCHEMA, json.dumps({"x-revision": revision, **fields}))


@pytest.fixture
def protocol_repo(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
        monkeypatch.delenv(name, raising=False)
    _git(tmp_path, "init", "-q")
    _schema(tmp_path, 17)
    _git(tmp_path, "add", _SCHEMA)
    _git(tmp_path, "commit", "-qm", "Initial schema")
    _git(tmp_path, "update-ref", "refs/remotes/origin/main", "HEAD")
    return tmp_path


def test_wire_change_requires_new_revision(
    protocol_repo: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("GIT_DIR", "missing")
    assert check_repository(protocol_repo) == []
    _schema(protocol_repo, 17, **{"x-effect": "write"})
    (error,) = check_repository(protocol_repo)
    assert "origin/main (17 <= 17)" in error
    assert "wire.rs" in error and "ServerProtocol.swift" in error and "server describe" in error
    _schema(protocol_repo, 18, **{"x-effect": "write"})
    assert check_repository(protocol_repo) == []


@pytest.mark.parametrize("name", ["description", "title"])
def test_annotations_are_ignored_but_property_names_survive(protocol_repo: Path, name: str) -> None:
    _schema(protocol_repo, 17, **{name: "docs", "examples": [{}], "x-result-example": {}})
    assert check_repository(protocol_repo) == []
    _schema(protocol_repo, 17, properties={name: {"type": "string"}})
    (error,) = check_repository(protocol_repo)
    assert "wire shape" in error


def test_concurrent_revision_bumps(protocol_repo: Path) -> None:
    root = protocol_repo
    _schema(root, 18, type="string")
    _git(root, "commit", "-qam", "First queued change")
    parent = _git(root, "rev-parse", "HEAD")
    _schema(root, 18, type="number")
    assert check_repository(root) == []
    (error,) = check_repository(root, base=parent)
    assert f"{parent} (18 <= 18)" in error

    _git(root, "update-ref", "refs/remotes/origin/main", parent)
    _git(root, "checkout", "-qf", "--detach", "HEAD^")
    assert check_repository(root) == []  # unrelated stale branch
    _schema(root, 18, type="string")
    assert check_repository(root) == []  # parent already landed
    _schema(root, 18, type="number")
    (error,) = check_repository(root)
    assert "origin/main (18 <= 18)" in error
    _schema(root, 19, type="number")
    assert check_repository(root) == []


@pytest.mark.parametrize("content", ["{", "{}", '{"x-revision": true}', '{"x-revision": "17"}'])
def test_invalid_protocol_fixture(protocol_repo: Path, content: str) -> None:
    _write(protocol_repo, _SCHEMA, content)
    (error,) = check_repository(protocol_repo)
    assert _SCHEMA in error


def test_only_implicit_missing_base_is_optional(protocol_repo: Path) -> None:
    _git(protocol_repo, "update-ref", "-d", "refs/remotes/origin/main")
    assert check_repository(protocol_repo) == []
    (error,) = check_repository(protocol_repo, base="origin/main")
    assert "cannot resolve" in error
