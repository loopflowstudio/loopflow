#!/usr/bin/env python3
"""Mechanically enforce repository conventions that previously lived only in prose.

uv run python scripts/check_repo_rules.py
uv run python scripts/check_repo_rules.py --json
uv run python scripts/check_repo_rules.py --check-commit-msg .git/COMMIT_EDITMSG
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

import tomllib
import yaml

REPO_ROOT = Path(__file__).resolve().parent.parent

WIRE_DTO_FILES = (
    Path("rust/loopflow/src/server/wire.rs"),
    Path("rust/loopflow-execution/src/machine/wire.rs"),
    Path("rust/loopflow-execution/src/transport/wire.rs"),
    Path("rust/loopflow-execution/src/terminal_holder/wire.rs"),
    Path("rust/loopflow-storage/src/rental.rs"),
)
WIRE_DTO_DIRS = (
    Path("rust/loopflow-model/src/contract"),
    Path("rust/loopflow-execution/src/engine"),
    Path("rust/loopflow/src/lf/commands"),
)
RUST_CRATES = (
    "loopflow",
    "loopflow-definitions",
    "loopflow-execution",
    "loopflow-harness",
    "loopflow-model",
    "loopflow-storage",
    "loopflow-terminal",
)
PROHIBITED_FILENAME = re.compile(r"(^v2_|_old\.|_new\.|_backup\.)")
OUTCOME_UNKNOWN_CTOR = re.compile(
    r"\bError::(?:new|machine)\s*\(\s*(?:[\w:]+::)?ErrorCode::OutcomeUnknown\b"
)
ACTION_USES = re.compile(r"^\s*-?\s*uses:\s*([^\s#]+)")
SHA_PIN = re.compile(r"@[0-9a-f]{40}$")
HEX_LITERAL = re.compile(r"#[0-9a-fA-F]{3,8}\b")
AGENTS_MD_MAX_BYTES = 16_384
QA_MD_MAX_LINES = 150
ALLOWED_SKILL_KEYS = frozenset(
    {
        "action_style",
        "allowed-tools",
        "agent",
        "context",
        "description",
        "diff_files",
        "docs",
        "effort",
        "extends",
        "interactive",
        "model",
        "name",
        "produces",
        "requires",
        "tags",
    }
)
AI_FOOTER = re.compile(
    r"^(?:Co-Authored-By:\s*.*(?:Claude|Anthropic|OpenAI|Codex|Gemini|Copilot|noreply@anthropic\.com)"
    r"|Generated with \[?Claude Code)",
    re.IGNORECASE | re.MULTILINE,
)


def _production_rust(source: str) -> str:
    pattern = re.compile(r"#\[cfg\(test\)]\s*mod\s+[A-Za-z0-9_]+\s*\{")
    while match := pattern.search(source):
        opening = source.find("{", match.start())
        depth = 0
        closing = None
        for index in range(opening, len(source)):
            if source[index] == "{":
                depth += 1
            elif source[index] == "}":
                depth -= 1
                if depth == 0:
                    closing = index
                    break
        if closing is None:
            return source[: match.start()]
        source = source[: match.start()] + source[closing + 1 :]
    return source


def _is_test_rust(relative: Path) -> bool:
    return (
        "tests" in relative.parts
        or "test_support" in relative.parts
        or relative.stem == "tests"
        or relative.stem.endswith("_tests")
    )


def _check_empty_init_py(root: Path) -> list[str]:
    errors: list[str] = []
    for base in ("python", "scripts", "tests"):
        directory = root / base
        if not directory.is_dir():
            continue
        for path in sorted(directory.rglob("__init__.py")):
            if path.read_text(errors="replace").strip():
                errors.append(f"non-empty __init__.py at {path.relative_to(root).as_posix()}")
    return errors


def _check_no_use_super_star(root: Path) -> list[str]:
    errors: list[str] = []
    for crate in RUST_CRATES:
        src_dir = root / "rust" / crate / "src"
        if not src_dir.is_dir():
            continue
        for path in sorted(src_dir.rglob("*.rs")):
            relative = path.relative_to(root)
            if _is_test_rust(relative):
                continue
            source = _production_rust(path.read_text(errors="replace"))
            for number, line in enumerate(source.splitlines(), start=1):
                if re.search(r"\buse\s+super::\*", line):
                    errors.append(
                        f"wildcard super import at {relative.as_posix()}:{number}; "
                        "use explicit imports"
                    )
    return errors


def _check_outcome_unknown_construction(root: Path) -> list[str]:
    errors: list[str] = []
    for path in sorted((root / "rust").rglob("*.rs")):
        relative = path.relative_to(root)
        if "target" in relative.parts or relative == Path(
            "rust/loopflow-execution/src/engine/mod.rs"
        ):
            continue
        source = path.read_text(errors="replace")
        for match in OUTCOME_UNKNOWN_CTOR.finditer(source):
            number = source.count("\n", 0, match.start()) + 1
            errors.append(
                f"literal OutcomeUnknown at {relative.as_posix()}:{number}; "
                "use Error::unconfirmed for retry guidance"
            )
    return errors


def _check_no_dto_serde_default(root: Path) -> list[str]:
    errors: list[str] = []
    targets: list[Path] = [root / p for p in WIRE_DTO_FILES if (root / p).is_file()]
    for directory in WIRE_DTO_DIRS:
        full = root / directory
        if full.is_dir():
            targets.extend(sorted(full.rglob("*.rs")))
    seen: set[Path] = set()
    for path in targets:
        if path in seen:
            continue
        seen.add(path)
        relative = path.relative_to(root)
        if _is_test_rust(relative):
            continue
        source = _production_rust(path.read_text(errors="replace"))
        for number, line in enumerate(source.splitlines(), start=1):
            if "serde(default" in line:
                errors.append(
                    f"wire DTO default forbidden at {relative.as_posix()}:{number}; "
                    "wire fields must be explicit"
                )
            if "#[derive(" in line and "Deserialize" in line and "Default" in line:
                errors.append(
                    f"wire DTO Default derive forbidden at {relative.as_posix()}:{number}; "
                    "wire types must not derive Default"
                )
    return errors


def _check_no_prohibited_filenames(root: Path) -> list[str]:
    errors: list[str] = []
    for base in ("rust", "python", "scripts", "swift"):
        directory = root / base
        if not directory.is_dir():
            continue
        for path in sorted(directory.rglob("*")):
            if not path.is_file():
                continue
            if any(
                part in {"target", ".build", "DerivedData", "__pycache__"} for part in path.parts
            ):
                continue
            if PROHIBITED_FILENAME.search(path.name):
                errors.append(
                    "prohibited parallel implementation filename: "
                    f"{path.relative_to(root).as_posix()}"
                )
    return errors


def _check_workflows(root: Path) -> list[str]:
    errors: list[str] = []
    workflows = root / ".github/workflows"
    if not workflows.is_dir():
        return errors
    for path in sorted(workflows.glob("*.yml")):
        rel = path.relative_to(root).as_posix()
        text = path.read_text(errors="replace")
        for number, line in enumerate(text.splitlines(), start=1):
            match = ACTION_USES.match(line)
            if not match:
                continue
            ref = match.group(1)
            if ref.startswith("./"):
                continue
            if not SHA_PIN.search(ref):
                errors.append(f"unpinned workflow action at {rel}:{number}: {ref}")
        data = yaml.safe_load(text) or {}
        for job_name, job in (data.get("jobs") or {}).items():
            if not isinstance(job, dict):
                continue
            steps = job.get("steps") or []
            runs = "\n".join(str(step.get("run", "")) for step in steps if isinstance(step, dict))
            compiles_rust = (
                "cargo " in runs and "cargo fetch" not in runs and "--binaries-metadata" not in runs
            )
            checks_rules = "check_repo_rules.py" in runs
            checks_migrations = "check_migrations.py" in runs
            if not (compiles_rust or checks_rules or checks_migrations):
                continue
            checkouts = [
                step
                for step in steps
                if isinstance(step, dict)
                and str(step.get("uses", "")).startswith("actions/checkout@")
            ]
            if checks_migrations and not (compiles_rust or checks_rules):
                # The migration checker reads only the canonical main history.
                checkout_index = max(
                    (index for index, step in enumerate(steps) if step in checkouts), default=-1
                )
                migration_index = next(
                    index
                    for index, step in enumerate(steps)
                    if isinstance(step, dict) and "check_migrations.py" in str(step.get("run", ""))
                )
                if any(
                    isinstance(step, dict)
                    and "if" not in step
                    and step.get("run")
                    == "git fetch --unshallow --no-tags origin main:refs/remotes/origin/main"
                    for step in steps[checkout_index + 1 : migration_index]
                ):
                    continue
            if checkouts and not any(
                (step.get("with") or {}).get("fetch-depth") == 0 for step in checkouts
            ):
                errors.append(
                    f"workflow job {rel}::{job_name} runs history-dependent checks "
                    "without fetch-depth: 0"
                )
    return errors


def _check_swift_rules(root: Path) -> list[str]:
    errors: list[str] = []
    swift_root = root / "swift"
    if not swift_root.is_dir():
        return errors
    for path in sorted(swift_root.rglob("*.swift")):
        rel = path.relative_to(root).as_posix()
        lines = path.read_text(errors="replace").splitlines()
        in_production = any(
            rel.startswith(prefix)
            for prefix in (
                "swift/Loopflow/",
                "swift/LoopflowDesign/",
                "swift/LoopflowMac/",
                "swift/LoopflowMobile/",
                "swift/LoopflowiOS/",
            )
        )
        for number, line in enumerate(lines, start=1):
            stripped = line.strip()
            if stripped.startswith("//"):
                continue
            if "isolated deinit" in stripped:
                errors.append(f"isolated deinit forbidden for CI Swift toolchain at {rel}:{number}")
            if in_production and "waitUntilExit()" in stripped:
                for back in range(number - 1, max(-1, number - 60), -1):
                    header = lines[back]
                    if re.search(r"\bfunc\s+", header):
                        if re.search(r"\basync\b", header):
                            errors.append(
                                f"blocking waitUntilExit() inside async function at {rel}:{number}"
                            )
                        break
    return errors


def _check_website_css(root: Path) -> list[str]:
    errors: list[str] = []
    css_path = root / "website/static/style.css"
    if not css_path.is_file():
        return errors
    in_comment = False
    for number, line in enumerate(css_path.read_text(errors="replace").splitlines(), start=1):
        cleaned = re.sub(r"/\*.*?\*/", "", line)
        if in_comment:
            if "*/" in cleaned:
                cleaned = cleaned.split("*/", 1)[1]
                in_comment = False
            else:
                continue
        if "/*" in cleaned:
            cleaned = cleaned.split("/*", 1)[0]
            in_comment = True
        if "!important" in cleaned:
            errors.append(f"!important forbidden in website/static/style.css:{number}")
        if HEX_LITERAL.search(cleaned):
            errors.append(f"hardcoded hex color in website/static/style.css:{number}")
    return errors


def _check_harness_crate_boundaries(root: Path) -> list[str]:
    manifest_path = root / "rust/loopflow-harness/Cargo.toml"
    if not manifest_path.is_file():
        return []
    manifest = tomllib.loads(manifest_path.read_text())
    deps = set(manifest.get("dependencies", {})) | set(manifest.get("dev-dependencies", {}))
    forbidden = sorted(deps & {"loopflow-storage", "loopflow-execution", "loopflow"})
    if forbidden:
        return [f"rust/loopflow-harness/Cargo.toml must not depend on {', '.join(forbidden)}"]
    return []


def _check_agents_md_size(root: Path) -> list[str]:
    agents = root / "AGENTS.md"
    if not agents.is_file():
        return []
    size = agents.stat().st_size
    if size > AGENTS_MD_MAX_BYTES:
        return [
            f"AGENTS.md is {size} bytes (limit {AGENTS_MD_MAX_BYTES}); "
            "move enforceable rules to lints/tests and trim prose"
        ]
    return []


def _parse_frontmatter(text: str) -> tuple[dict[str, object] | None, str | None]:
    lines = text.splitlines()
    if not lines or lines[0].strip() != "---":
        return None, None
    end_idx = None
    for idx in range(1, len(lines)):
        if lines[idx].strip() == "---":
            end_idx = idx
            break
    if end_idx is None:
        return None, "unterminated YAML frontmatter"
    try:
        parsed = yaml.safe_load("\n".join(lines[1:end_idx]))
    except yaml.YAMLError as exc:
        return None, f"malformed YAML frontmatter: {exc}"
    if parsed is None:
        return {}, None
    if not isinstance(parsed, dict):
        return None, "YAML frontmatter must be a mapping"
    return parsed, None


def _check_skills_and_qa_hygiene(root: Path) -> list[str]:
    errors: list[str] = []
    builtins_root = root / "rust/loopflow-definitions/src/builtins"
    builtin_stems: set[str] = set()
    if builtins_root.is_dir():
        for path in sorted(builtins_root.rglob("skill/*.md")):
            builtin_stems.add(path.stem)
            rel = path.relative_to(root).as_posix()
            fm, err = _parse_frontmatter(path.read_text(errors="replace"))
            if err:
                errors.append(f"{rel}: {err}")
                continue
            if fm is not None:
                unknown = sorted(set(fm) - ALLOWED_SKILL_KEYS)
                if unknown:
                    errors.append(f"{rel}: unknown frontmatter keys {unknown}")
                for forbidden in ("docs", "interactive"):
                    if forbidden in fm:
                        errors.append(f"{rel}: builtin skill must not declare '{forbidden}'")

    repo_skills = root / ".lf/skills"
    if repo_skills.is_dir():
        for path in sorted(repo_skills.glob("*.md")):
            rel = path.relative_to(root).as_posix()
            fm, err = _parse_frontmatter(path.read_text(errors="replace"))
            if err:
                errors.append(f"{rel}: {err}")
                continue
            if fm is not None:
                unknown = sorted(set(fm) - ALLOWED_SKILL_KEYS)
                if unknown:
                    errors.append(f"{rel}: unknown frontmatter keys {unknown}")
                if fm.get("extends") == "builtin" and builtin_stems:
                    stem = path.stem
                    if stem not in builtin_stems and stem.replace("-", "_") not in builtin_stems:
                        errors.append(
                            f"{rel}: extends: builtin has no matching builtin skill for '{stem}'"
                        )

    qa_dir = root / ".lf/qa"
    if qa_dir.is_dir():
        for path in sorted(qa_dir.glob("*.md")):
            line_count = len(path.read_text(errors="replace").splitlines())
            if line_count > QA_MD_MAX_LINES:
                rel = path.relative_to(root).as_posix()
                errors.append(
                    f"{rel}: {line_count} lines exceeds QA playbook limit ({QA_MD_MAX_LINES}); "
                    "keep durable recipes concise and move behavior checks to tests"
                )
    return errors


def check_commit_message(message: str) -> list[str]:
    if AI_FOOTER.search(message):
        return ["commit message contains prohibited AI attribution footer"]
    return []


SERVER_SCHEMA = "tests/fixtures/dto/server_schema.json"
_SCHEMA_ANNOTATIONS = {
    "description",
    "examples",
    "title",
    "x-result-example",
    "x-revision",
    "x-min-revision",
}
_SCHEMA_MAPS = {"properties", "$defs", "patternProperties", "dependentSchemas"}


def _wire_shape(value: object) -> object:
    if isinstance(value, list):
        return [_wire_shape(item) for item in value]
    if not isinstance(value, dict):
        return value

    shape = {}
    for key, child in value.items():
        if key in _SCHEMA_ANNOTATIONS:
            continue
        if key in _SCHEMA_MAPS and isinstance(child, dict):
            # Names here belong to the protocol, even when called "description".
            shape[key] = {name: _wire_shape(schema) for name, schema in child.items()}
        elif key in {"const", "enum", "default"}:
            shape[key] = child
        else:
            shape[key] = _wire_shape(child)
    return shape


def _parse_server_schema(source: str, label: str) -> dict:
    try:
        schema = json.loads(source)
    except ValueError as error:
        raise ValueError(f"{label}: invalid JSON ({error})") from error
    if not isinstance(schema, dict) or type(schema.get("x-revision")) is not int:
        raise ValueError(f"{label}: expected an integer x-revision")
    return schema


def _check_protocol_revision_bump(root: Path, base: str | None) -> list[str]:
    fixture = root / SERVER_SCHEMA
    if not fixture.is_file() or not (root / ".git").exists():
        return []

    env = os.environ.copy()
    for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
        env.pop(name, None)

    def git(*args: str) -> str | None:
        result = subprocess.run(["git", *args], cwd=root, env=env, capture_output=True, text=True)
        return result.stdout.strip() if result.returncode == 0 else None

    ref = base if base is not None else "origin/main"
    commit = git("rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}")
    if not commit:
        return [] if base is None else [f"cannot resolve protocol revision base {ref!r}"]

    def schema_at(commit: str) -> dict | None:
        path = f"{commit}:{SERVER_SCHEMA}"
        source = git("show", path)
        return _parse_server_schema(source, path) if source is not None else None

    try:
        current = _parse_server_schema(fixture.read_text(), SERVER_SCHEMA)
        target = schema_at(commit)
        if target is None:
            return []
        revision, baseline = current["x-revision"], target["x-revision"]
        if revision > baseline or current == target:
            return []
        shape = _wire_shape(current)
        if shape == _wire_shape(target):
            return []

        # A stale branch may differ only because the base advanced after the fork.
        fork = git("merge-base", "HEAD", commit)
        if fork and fork != commit and shape == _wire_shape(schema_at(fork)):
            return []
    except ValueError as error:
        return [str(error)]

    return [
        f"{SERVER_SCHEMA} changes the wire shape without bumping x-revision above "
        f"{ref} ({revision} <= {baseline}); bump REVISION/MIN_REVISION in "
        "rust/loopflow-execution/src/machine/wire.rs, revision/minRevision in "
        "swift/Loopflow/Services/ServerProtocol.swift, and regenerate with "
        f"`cargo run -p loopflow --bin lf -- server describe --json > {SERVER_SCHEMA}`"
    ]


def check_repository(root: Path = REPO_ROOT, base: str | None = None) -> list[str]:
    checks = (
        _check_empty_init_py,
        _check_no_use_super_star,
        _check_outcome_unknown_construction,
        _check_no_dto_serde_default,
        _check_no_prohibited_filenames,
        _check_workflows,
        _check_swift_rules,
        _check_website_css,
        _check_harness_crate_boundaries,
        _check_agents_md_size,
        _check_skills_and_qa_hygiene,
    )
    errors = _check_protocol_revision_bump(root, base)
    for check in checks:
        errors.extend(check(root))
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="protocol revision base (default: origin/main)")
    parser.add_argument("--json", action="store_true", help="emit JSON report")
    parser.add_argument(
        "--check-commit-msg",
        type=Path,
        help="validate a commit message file instead of the repository",
    )
    args = parser.parse_args()
    if args.check_commit_msg is not None:
        errors = check_commit_message(args.check_commit_msg.read_text(errors="replace"))
    else:
        errors = check_repository(base=args.base)
    if args.json:
        print(json.dumps({"ok": not errors, "errors": errors}, indent=2))
    elif errors:
        print("Repository rule violations:")
        for error in errors:
            print(f"- {error}")
    else:
        print("Repository rule checks passed.")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
