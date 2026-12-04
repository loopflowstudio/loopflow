from pathlib import Path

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


def test_rejects_unpinned_workflow_action_and_shallow_rust_job(tmp_path: Path) -> None:
    _write(
        tmp_path,
        ".github/workflows/ci.yml",
        (
            "name: CI\n"
            "jobs:\n"
            "  build:\n"
            "    steps:\n"
            "      - uses: actions/checkout@v4\n"
            "      - run: cargo test\n"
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
