#!/usr/bin/env python3
"""Check Loopflow's bounded architecture map against the current tree.

    uv run python scripts/check_architecture.py
    uv run python scripts/check_architecture.py --json

The check is deliberately finite. It covers live SQLite tables, root CLI
families, executable/process entrypoints, provider kinds, literal Rust subprocess
edges, declared read projections and
compatibility seams, and exact retired vocabulary. It does not claim that every
public Rust item is an architectural concept.
"""

from __future__ import annotations

import argparse
import fnmatch
import json
import os
import re
import sqlite3
import subprocess
import sys
from collections import Counter
from collections.abc import Iterator
from contextlib import closing
from dataclasses import asdict, dataclass
from pathlib import Path

import tomllib

if __package__:
    from .check_migrations import replay_leaving_marks
else:
    from check_migrations import replay_leaving_marks

REPO_ROOT = Path(__file__).resolve().parent.parent
ARCHITECTURE = Path("docs/dev/reference.md")
MIGRATIONS = Path("rust/loopflow-storage/src/migrations")
HISTORY = Path("rust/loopflow-storage/src/history.rs")
OPS = Path("rust/loopflow-execution/src/ops")
CONTRACTS = Path("rust/loopflow-model/src/contract")
HUB_GUARD = (
    Path("rust/loopflow-storage/src/sqlite/plan_carriers.rs"),
    "hub_serialization_never_leaks_machine_local_facts",
)
CONFIG_GUARD = (
    Path("rust/loopflow/tests/config_tests.rs"),
    "git_config_stays_byte_unchanged_across_mutating_cli",
)
LF_MOD = Path("rust/loopflow/src/lf/mod.rs")
CRATE_MANIFEST = Path("rust/loopflow/Cargo.toml")
PROVIDERS = Path("rust/loopflow-storage/src/provider.rs")
GRAPHS = Path(".lf/graphs")

CODE_TOKEN = re.compile(r"`([^`]+)`")
MARKDOWN_LINK = re.compile(r"\[([^]]+)]\(([^)]+)\)")
RELEASED_MIGRATION = re.compile(r"^(\d+)\.(\d+)\.(?:(\d+)\.)?(\d{3})_[a-z0-9_]+\.sql$")
SLUG_MIGRATION = re.compile(r"^[a-z][a-z0-9_]*\.sql$")
COMMAND_EDGE = re.compile(
    r"(?<!clap::)(?:std::process::|tokio::process::)?Command::new\(\s*\"([^\"]+)\""
)
SHIM_MARKER = re.compile(r"architecture-shim:\s*([a-z0-9-]+)")
GRAPH_COMMAND = re.compile(r"^\s*-\s*cmd:\s*([a-z0-9_-]+)\s*$", re.MULTILINE)
PERSISTENCE_NAME = re.compile(r"[a-z_][a-z0-9_]*(?:\.[a-z_][a-z0-9_]*)?")
RUST_NON_CODE = re.compile(
    r'(?P<string>\b(?:br|cr|r)(?P<hashes>#*)".*?"(?P=hashes)|"(?:\\.|[^"\\])*")'
    r"|//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])'",
    re.DOTALL,
)
TEST_CFG = re.compile(
    r"#(?P<file>!)?\s*\[\s*cfg\s*\(\s*(?:test|all\(\s*test\s*,[^)]*\)|"
    r'any\(\s*test\s*,\s*feature\s*=\s*"test-support"\s*\))\s*\)\s*]'
)
TEST_MODULE = re.compile(
    r'\s*(?:#\s*\[\s*path\s*=\s*"([^"]+)"\s*]\s*)?'
    r"(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;"
)
SQL_TABLE = re.compile(
    r"\b(?:FROM|INTO|JOIN|UPDATE|TABLE)\s+"
    r"(?:(?:OR\s+\w+|IF\s+(?:NOT\s+)?EXISTS)\s+)?"
    r'(?:["`\[]?\w+["`\]]?\s*\.\s*)?(?:["`\[])?([a-z_][a-z0-9_]*)\b',
    re.IGNORECASE,
)
WORKSPACE_SQL_WRITE = re.compile(
    r"\b(?:INSERT\s+(?:OR\s+\w+\s+)?INTO|REPLACE\s+INTO|"
    r"UPDATE(?:\s+OR\s+\w+)?|DELETE\s+FROM)\s+"
    r'(?:["`\[]?\w+["`\]]?\s*\.\s*)?(?:["`\[])?(workspaces|pull_requests)\b',
    re.IGNORECASE,
)
WORKSPACE_STORAGE = Path("rust/loopflow-storage/src/sqlite/workspaces.rs")
WORKSPACE_OPS = Path("rust/loopflow-execution/src/ops/workspace.rs")
GIT_WORKTREES = Path("rust/loopflow-execution/src/git/worktrees.rs")
GIT_WORKTREE_ADD_OWNERS = {GIT_WORKTREES, GIT_WORKTREES.with_name("mod.rs")}
MATERIALIZE_WORKSPACE = re.compile(r"\b(?:(?P<definition>fn)\s+)?materialize_workspace\b")
WORKTREE_ADD_SHELL = re.compile(r"\bworktree\s+add\b")
WORKTREE_ADD_ARGS = re.compile(r"\s*(?:,|\)\s*\.\s*arg\s*\()\s*")
WORKSPACE_WRITES = {
    "reserve_workspace",
    "sync_workspace",
    "reserve_workspace_pr",
    "attach_workspace_pr",
    "record_workspace_pr_copy",
    "settle_unowned_pr",
    "end_unowned_workspace",
}
CONTRACT_TYPE = re.compile(r"^\s*pub\s+(?:struct|enum|type)\s+([A-Z]\w*)", re.MULTILINE)
FORBIDDEN_CONTRACT_SUFFIXES = (
    "Breakdown",
    "Entry",
    "Node",
    "Overlay",
    "Payload",
    "Reading",
    "Record",
    "Response",
    "Snapshot",
    "Summary",
)
OPS_SEAMS = {"work": ("git", "linear"), "workspace": ("linear",), "run": ("linear",)}
WORK_STORE_WRITES = {
    "add_memory",
    "append_task_comment",
    "edit_memory",
    "edit_work_settings",
    "promote_memory",
    "retire_memory",
    "save_work",
    "set_work_pin",
    "update_work",
}
CRATE_BOUNDARIES = {
    "loopflow-model": {"loopflow-storage", "loopflow-execution", "loopflow"},
    "loopflow-storage": {"loopflow-execution", "loopflow"},
}
# Delete an entry as soon as its compatibility reader goes away.
LEAVING_REFERENCES = {
    ("ondemands", "rust/loopflow-execution/src/config/migrate.rs"),
    ("pools", "rust/loopflow-execution/src/config/migrate.rs"),
    ("processes", "rust/loopflow-storage/src/canonical_ids.rs"),
    ("processes", "rust/loopflow-storage/src/sqlite/processes.rs"),
    ("processes", "rust/loopflow-storage/src/sqlite/retention.rs"),
    ("provider_accounts", "rust/loopflow-execution/src/config/migrate.rs"),
    ("provider_accounts", "rust/loopflow-storage/src/sqlite.rs"),
    ("provider_session_accounts", "rust/loopflow-storage/src/sqlite.rs"),
    ("provider_session_accounts", "rust/loopflow-storage/src/sqlite/session_events.rs"),
    ("provider_session_accounts", "rust/loopflow-storage/src/sqlite/sessions.rs"),
    # Read-only binary inspection before promotion also accepts the previous owner schema.
    ("graph_processes", "rust/loopflow-storage/src/sqlite/processes.rs"),
    ("graph_process_steps", "rust/loopflow-storage/src/sqlite/processes.rs"),
    ("task_graphs", "rust/loopflow-storage/src/sqlite/processes.rs"),
    # Prune reads older registries without claiming or migrating them.
    ("task_checkouts", "rust/loopflow-storage/src/sqlite.rs"),
}
# Delete entries when producers import these DTOs.
UNPRODUCED_CONTRACTS = {
    "SkillUsage",
    "TaskSpend",
    "UsageReport",
    "WorkspaceList",
}

TEXT_SUFFIXES = {".md", ".py", ".rs", ".sh", ".sql", ".swift", ".toml", ".yaml", ".yml"}
SCAN_ROOTS = (
    Path("README.md"),
    Path("RELEASE_NOTES.md"),
    Path("AGENTS.md"),
    Path(".github/CI.md"),
    Path("rust/loopflow/tests/README.md"),
    Path("tests/e2e/README.md"),
    Path("DESIGN.md"),
    Path("deploy"),
    Path("docs"),
    Path("release"),
    Path("skills"),
    Path("scripts"),
    Path("python/loopflow"),
    Path("rust/loopflow/src"),
    Path("rust/loopflow-execution"),
    Path("rust/loopflow-storage"),
    Path("swift/Loopflow"),
    Path("swift/LoopflowMac"),
    Path("swift/README.md"),
    Path("website"),
    Path(".lf"),
)
IGNORED_PARTS = {".git", ".venv", "node_modules", "target", "DerivedData", "__pycache__"}
# Generated docs, historical evidence and local receipts are not live architecture.
IGNORED_PREFIXES = (
    Path("website/docs"),
    Path(".lf/tmp"),
    Path(".lf/log"),
    Path(".lf/prompts"),
)


@dataclass(frozen=True)
class Coverage:
    name: str
    mapped: int
    discovered: int


@dataclass(frozen=True)
class OpsSeam:
    name: str
    files_scanned: int
    forbids: tuple[str, ...]
    status: str


@dataclass
class Report:
    coverage: list[Coverage]
    ops_seams: list[OpsSeam]
    errors: list[str]

    @property
    def ok(self) -> bool:
        return not self.errors

    def to_dict(self) -> dict[str, object]:
        return {
            "schema_version": 1,
            "ok": self.ok,
            "coverage": [asdict(item) for item in self.coverage],
            "ops_seams": [asdict(item) for item in self.ops_seams],
            "errors": self.errors,
        }


def _section(text: str, name: str) -> str:
    start = f"<!-- architecture-{name}:start -->"
    end = f"<!-- architecture-{name}:end -->"
    try:
        return text.split(start, 1)[1].split(end, 1)[0]
    except IndexError as error:
        raise ValueError(f"architecture document is missing {start} / {end}") from error


def _table(section: str) -> list[dict[str, str]]:
    lines = [line.strip() for line in section.splitlines() if line.strip().startswith("|")]
    if len(lines) < 2:
        raise ValueError("architecture section has no Markdown table")

    def cells(line: str) -> list[str]:
        return [cell.strip() for cell in line.strip().strip("|").split("|")]

    headers = [header.casefold() for header in cells(lines[0])]
    rows: list[dict[str, str]] = []
    for line in lines[2:]:
        values = cells(line)
        if len(values) != len(headers):
            raise ValueError(
                f"architecture table row has {len(values)} cells, expected {len(headers)}"
            )
        rows.append(dict(zip(headers, values, strict=True)))
    return rows


def _tokens(rows: list[dict[str, str]], *columns: str) -> Counter[str]:
    tokens: Counter[str] = Counter()
    for row in rows:
        for column in columns:
            tokens.update(CODE_TOKEN.findall(row.get(column, "")))
    return tokens


def _extract_braced(source: str, marker: str) -> str:
    start = source.find(marker)
    if start == -1:
        raise ValueError(f"source is missing {marker}")
    opening = source.find("{", start)
    if opening == -1:
        raise ValueError(f"{marker} has no opening brace")
    depth = 0
    for index in range(opening, len(source)):
        character = source[index]
        if character == "{":
            depth += 1
        elif character == "}":
            depth -= 1
            if depth == 0:
                return source[opening + 1 : index]
    raise ValueError(f"{marker} has no closing brace")


def _kebab(name: str) -> str:
    return re.sub(r"(?<!^)(?=[A-Z])", "-", name).lower()


def _discover_commands(root: Path) -> tuple[set[str], set[str]]:
    body = _extract_braced((root / LF_MOD).read_text(), "pub enum Commands")
    commands: set[str] = set()
    internal: set[str] = set()
    pending_attributes = ""
    attribute_depth = 0

    for line in body.splitlines():
        if line.startswith("    #[") or attribute_depth:
            pending_attributes += " " + line.strip()
            attribute_depth += line.count("[") - line.count("]")
            continue
        match = re.match(r"^    ([A-Z][A-Za-z0-9_]*)\s*(?:\{|\(|,)", line)
        if match is None:
            continue
        variant = match.group(1)
        if variant == "External":
            pending_attributes = ""
            continue
        custom = re.search(r'\bname\s*=\s*"([^"]+)"', pending_attributes)
        name = custom.group(1) if custom else _kebab(variant)
        token = f"lf {name}"
        commands.add(token)
        if name.startswith("__"):
            internal.add(token)
        pending_attributes = ""
    return commands, internal


def _discover_internal_graph_commands(root: Path, internal: set[str]) -> Counter[str]:
    commands: set[str] = set()
    graphs = root / GRAPHS
    if not graphs.is_dir():
        return Counter()
    for path in sorted((*graphs.glob("*.yaml"), *graphs.glob("*.yml"))):
        for name in GRAPH_COMMAND.findall(path.read_text()):
            command = f"lf {name}"
            if command in internal:
                commands.add(command)
    return Counter(commands)


def _discover_binaries(root: Path) -> set[str]:
    manifest = tomllib.loads((root / CRATE_MANIFEST).read_text())
    return {entry["name"] for entry in manifest.get("bin", []) if "name" in entry}


def _discover_providers(root: Path) -> set[str]:
    source = (root / PROVIDERS).read_text()
    implementation = _extract_braced(source, "pub fn as_str")
    mappings = re.findall(r'Self::[A-Za-z0-9_]+\s*=>\s*"([^"]+)"', implementation)
    return {f"provider:{name}" for name in mappings}


def _blank(text: str) -> str:
    return "\n".join(" " * len(line) for line in text.split("\n"))


def _rust_code(source: str) -> str:
    return RUST_NON_CODE.sub(lambda match: _blank(match[0]), source)


def _production_rust(source: str) -> str:
    if not TEST_CFG.search(source):
        return source
    code = _rust_code(source)
    parts = []
    cursor = 0
    for match in TEST_CFG.finditer(source):
        if match.start() < cursor or code[match.start()] != "#":
            continue
        if match["file"] and re.fullmatch(r"\s*(?:#!\[[^]]*]\s*)*", code[: match.start()]):
            return ""
        parts.append(source[cursor : match.start()])
        nested = 0
        for token in re.finditer(r"[{}\[\]();]", code[match.end() :]):
            character = token[0]
            if character in "{[(":
                nested += 1
            elif character in "}])":
                nested -= 1
            if nested == 0 and character in "};":
                cursor = match.end() + token.end()
                break
        else:
            cursor = len(code)
        parts.append(_blank(source[match.start() : cursor]))
    return "".join(parts) + source[cursor:]


def _rust_sources(root: Path) -> dict[Path, str]:
    paths = sorted(
        path
        for src in (root / "rust").glob("*/src")
        if src.parent.name != "loopflow-test-support"
        for path in src.rglob("*.rs")
        if "tests" not in path.relative_to(src).parts
        and path.name not in {"tests.rs", "migration_runner.rs", "test_fixture.rs"}
        and not path.stem.endswith("_tests")
        and MIGRATIONS not in path.relative_to(root).parents
    )
    sources = {path.relative_to(root): path.read_text() for path in paths}
    test_modules = set()
    for path, source in sources.items():
        declarations = [
            (cfg.start(), module)
            for cfg in TEST_CFG.finditer(source)
            if (module := TEST_MODULE.match(source, cfg.end()))
        ]
        if not declarations:
            continue
        code = _rust_code(source)
        for start, match in declarations:
            if code[start] != "#":
                continue
            override, name = match.groups()
            if override is not None:
                test_modules.add(Path(os.path.normpath(path.parent / override)))
            else:
                base = (
                    path.parent
                    if path.name in {"lib.rs", "main.rs", "mod.rs"}
                    else path.with_suffix("")
                )
                test_modules.update((base / f"{name}.rs", base / name / "mod.rs"))
    return {
        path: _production_rust(source)
        for path, source in sources.items()
        if path not in test_modules
        and not any(parent / "mod.rs" in test_modules for parent in path.parents)
    }


def _discover_executable_edges(sources: dict[Path, str]) -> set[str]:
    edges: set[str] = set()
    for source in sources.values():
        edges.update(f"process:{name}" for name in COMMAND_EDGE.findall(source))
    return edges


def _ordered_migrations(root: Path) -> list[Path]:
    """Released batches in id order, then slugs in origin/main's merge order
    (as `build.rs` orders them), then unmerged slugs by name."""
    directory = root / MIGRATIONS
    released = []
    slugs = []
    for path in directory.glob("*.sql"):
        if match := RELEASED_MIGRATION.match(path.name):
            major, minor, patch, ordinal = match.groups()
            key = (int(major), int(minor), -1 if patch is None else int(patch), int(ordinal))
            released.append((key, path))
        elif SLUG_MIGRATION.match(path.name):
            slugs.append(path)
    shallow = (
        subprocess.run(
            ["git", "rev-parse", "--is-shallow-repository"],
            cwd=root,
            capture_output=True,
            text=True,
        ).stdout.strip()
        == "true"
    )
    log = subprocess.run(
        [
            "git",
            "log",
            "origin/main",
            "--first-parent",
            "--diff-merges=first-parent",
            "--no-renames",
            "--diff-filter=A",
            "--reverse",
            "--name-only",
            "--format=",
            "--",
            "rust/loopflow/src/store/migrations",
            str(MIGRATIONS),
        ],
        cwd=root,
        capture_output=True,
        text=True,
    )
    merged: list[str] = []
    packaged = root / "rust/loopflow-storage/migration-order.txt"
    if (shallow or log.returncode != 0) and packaged.is_file():
        for line in packaged.read_text().splitlines():
            slug = line.strip()
            if slug:
                merged.append(f"{slug}.sql")
    if log.returncode == 0:
        for line in log.stdout.splitlines():
            name = Path(line).name
            if name and name not in merged:
                merged.append(name)
    slugs.sort(
        key=lambda path: (
            (0, merged.index(path.name), "") if path.name in merged else (1, 0, path.name)
        )
    )
    return [path for _key, path in sorted(released)] + slugs


def _sqlite_tables(connection: sqlite3.Connection) -> set[str]:
    rows = connection.execute(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT GLOB 'sqlite_*'"
    )
    return {row[0] for row in rows}


def _discover_tables(root: Path, migrations: list[tuple[str, str]]) -> set[str]:
    with closing(sqlite3.connect(":memory:")) as connection:
        connection.execute(
            "CREATE TABLE schema_migrations (version TEXT PRIMARY KEY, applied_at INTEGER NOT NULL)"
        )
        for index, (name, sql) in enumerate(migrations):
            connection.executescript(sql)
            connection.execute(
                "INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (?, ?)",
                (Path(name).stem, index),
            )
        tables = _sqlite_tables(connection)

    history = re.search(r'\bconst SCHEMA: &str = "([^"]*)";', (root / HISTORY).read_text())
    if history is None:
        raise ValueError(f"{HISTORY}: cannot find history SCHEMA SQL")
    with closing(sqlite3.connect(":memory:")) as connection:
        connection.executescript(history[1].replace("{p}", ""))
        return tables | {f"history.{table}" for table in _sqlite_tables(connection)}


def _persistence_errors(tables: set[str], persistence: Counter[str]) -> list[str]:
    errors = []
    for token in sorted(persistence.keys() - tables):
        if not PERSISTENCE_NAME.fullmatch(token):
            continue
        owner = token.split(".", 1)[0]
        if token.startswith("history.") or owner not in tables:
            errors.append(f"stale Persistence entry: {token}")
    return errors


def _unescape(literal: str) -> str:
    """Read the Rust escapes that can separate words."""
    joined = re.sub(r"\\\n\s*", "", literal)
    return re.sub(r"\\[nrt]", " ", joined).replace(r"\"", '"')


def _leaving_errors(migrations: list[tuple[str, str]], sources: dict[Path, str]) -> list[str]:
    leaving = {member for member in replay_leaving_marks(migrations) if "." not in member}
    # No word boundaries: an escape such as `\n` may touch the name in source.
    candidates = re.compile("|".join(map(re.escape, leaving)), re.IGNORECASE)
    references = {
        (table.lower(), path.as_posix())
        for path, source in sources.items()
        if candidates.search(source)
        for token in RUST_NON_CODE.finditer(source)
        if token["string"]
        for table in SQL_TABLE.findall(_unescape(token["string"]))
        if table.lower() in leaving
    }
    return [
        f"production SQL references leaving table {table}: {path}"
        for table, path in sorted(references - LEAVING_REFERENCES)
    ] + [
        f"stale leaving-table exemption for {table}: {path}"
        for table, path in sorted(LEAVING_REFERENCES - references)
    ]


def _words(names: set[str], flags: int = 0) -> re.Pattern[str]:
    if not names:
        return re.compile(r"(?!)")
    return re.compile(r"\b(?:" + "|".join(map(re.escape, sorted(names))) + r")\b", flags)


def _workspace_writer_errors(sources: dict[Path, str]) -> list[str]:
    """Workspace owns DML. Task lifecycle transactions compose its storage primitives."""
    errors = []
    writes = _words(WORKSPACE_WRITES)
    for path, source in sources.items():
        if path == WORKSPACE_STORAGE:
            continue
        if "workspaces" in source.lower() or "pull_requests" in source.lower():
            for token in RUST_NON_CODE.finditer(source):
                if token["string"]:
                    for table in WORKSPACE_SQL_WRITE.findall(_unescape(token["string"])):
                        line = source.count("\n", 0, token.start()) + 1
                        errors.append(
                            f"Workspace SQL writes {table.lower()} "
                            f"outside its storage module at {path}:{line}"
                        )
        if path == WORKSPACE_OPS or not writes.search(source):
            continue
        code = _rust_code(source)
        for call in writes.finditer(code):
            line = code.count("\n", 0, call.start()) + 1
            errors.append(f"Workspace write {call[0]} outside ops/workspace at {path}:{line}")
    return errors


def _raw_worktree_adds(source: str) -> Iterator[int]:
    worktree = None
    for token in RUST_NON_CODE.finditer(source):
        if not (literal := token["string"]):
            continue
        value = literal[literal.index('"') + 1 : literal.rindex('"')]
        if token["hashes"] is None:
            value = _unescape(value)
        if WORKTREE_ADD_SHELL.search(value):
            yield token.start()
        if value == "add" and worktree is not None:
            separator = _rust_code(source[worktree.end() : token.start()])
            if WORKTREE_ADD_ARGS.fullmatch(separator):
                yield worktree.start()
        worktree = token if value == "worktree" else None


def _workspace_checkout_errors(sources: dict[Path, str]) -> list[str]:
    errors = []
    for path, source in sources.items():
        if path != WORKSPACE_OPS and "materialize_workspace" in source:
            for call in MATERIALIZE_WORKSPACE.finditer(_rust_code(source)):
                if path == GIT_WORKTREES and call["definition"]:
                    continue
                line = source.count("\n", 0, call.start()) + 1
                errors.append(f"materialize_workspace outside ops/workspace at {path}:{line}")
        if path not in GIT_WORKTREE_ADD_OWNERS and "worktree" in source:
            for offset in _raw_worktree_adds(source):
                line = source.count("\n", 0, offset) + 1
                errors.append(f"git worktree add outside git/worktrees or git/mod at {path}:{line}")
    return errors


def _ops_seams(sources: dict[Path, str], errors: list[str]) -> list[OpsSeam]:
    seams = []
    for name, forbidden in OPS_SEAMS.items():
        files = {
            path: _rust_code(source)
            for path, source in sources.items()
            if path == OPS / f"{name}.rs" or OPS / name in path.parents
        }
        before = len(errors)
        words = _words(set(forbidden))
        for path, code in files.items():
            # A grouped import may name a module without any adjacent `::`.
            used = set(words.findall(" ".join(re.findall(r"\buse\s+[^;]+;", code))))
            used.update(re.findall(rf"({words.pattern})\s*::", code))
            for dependency in sorted(used):
                errors.append(f"ops/{name} seam forbids {dependency}/: {path}")
        if name == "work":
            writers = _words(WORK_STORE_WRITES)
            calls = re.compile(rf"\.\s*({writers.pattern})\s*\(")
            for path, source in sources.items():
                if path not in files and path.parts[1] in {"loopflow", "loopflow-execution"}:
                    for writer in sorted(set(calls.findall(_rust_code(source)))):
                        errors.append(f"route {writer} through ops/work: {path}")
        status = "PENDING" if not files else "PASS" if len(errors) == before else "FAIL"
        seams.append(OpsSeam(f"ops/{name}", len(files), forbidden, status))
    return seams


def _crate_boundary_errors(root: Path) -> list[str]:
    workspace = tomllib.loads((root / "Cargo.toml").read_text())
    workspace_deps = workspace.get("workspace", {}).get("dependencies", {})
    errors = []
    for crate, forbidden in CRATE_BOUNDARIES.items():
        manifest = Path("rust") / crate / "Cargo.toml"
        cargo = tomllib.loads((root / manifest).read_text())
        found = set()
        for scope in (cargo, *cargo.get("target", {}).values()):
            for section in ("dependencies", "build-dependencies", "dev-dependencies"):
                for alias, spec in scope.get(section, {}).items():
                    if isinstance(spec, dict) and spec.get("workspace"):
                        spec = workspace_deps.get(alias)
                    package = spec.get("package", alias) if isinstance(spec, dict) else alias
                    if package in forbidden:
                        found.add(package)
        errors.extend(f"{manifest}: {crate} must not depend on {dep}" for dep in sorted(found))
    return errors


def _contract_errors(sources: dict[Path, str]) -> list[str]:
    declared = {
        name
        for path, source in sources.items()
        if CONTRACTS in path.parents
        for name in CONTRACT_TYPE.findall(_rust_code(source))
    }
    names = _words(declared)
    referenced = set()
    for path, source in sources.items():
        if CONTRACTS in path.parents or "contract" not in source or not names.search(source):
            continue
        code = _rust_code(source)
        modules = {"contract"}
        modules.update(re.findall(r"\bcontract\s+as\s+(\w+)", code))
        qualified = re.compile(rf"{_words(modules).pattern}\s*::\s*(\w+|\{{[^}}]*\}}|\*)")
        for target in qualified.findall(code):
            referenced.update(names.findall(code if target == "*" else target))
    unproduced = declared - referenced
    naming = [
        f"contract type {name} uses filler suffix {suffix}; "
        "use a bare noun or *Status/*List/*Detail/*Request/*Result"
        for name in sorted(declared)
        for suffix in FORBIDDEN_CONTRACT_SUFFIXES
        if name.endswith(suffix)
    ]
    return (
        naming
        + [f"new unproduced contract: {name}" for name in sorted(unproduced - UNPRODUCED_CONTRACTS)]
        + [
            f"stale unproduced-contract entry: {name}"
            for name in sorted(UNPRODUCED_CONTRACTS - unproduced)
        ]
    )


def _behavioral_guard_errors(root: Path) -> list[str]:
    errors = []
    for path, test in (HUB_GUARD, CONFIG_GUARD):
        source = _rust_code((root / path).read_text()) if (root / path).is_file() else ""
        if not re.search(rf"#\[test]\s*fn\s+{test}\s*\(", source):
            errors.append(f"missing behavioral guard {test}: {path}")
    return errors


def _run_behavioral_guards(root: Path) -> list[str]:
    suites = (
        ("-p", "loopflow-model", "--lib", "contract::"),
        ("-p", "loopflow-storage", "--lib", f"sqlite::plan_carriers::tests::{HUB_GUARD[1]}"),
        ("-p", "loopflow", "--test", "integration", f"config_tests::{CONFIG_GUARD[1]}"),
    )
    env = {key: value for key, value in os.environ.items() if not key.startswith("LF_")}
    errors = []
    for *args, test in suites:
        try:
            result = subprocess.run(
                ["cargo", "test", *args, test],
                cwd=root,
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                text=True,
                check=False,
            )
        except OSError as error:
            return [f"cannot run behavioral guards: {error}"]
        sys.stderr.write(result.stdout)
        if result.returncode:
            errors.append(f"behavioral guard failed: {test}")
        elif not re.search(r"^test result: ok\. [1-9]\d* passed;", result.stdout, re.MULTILINE):
            errors.append(f"behavioral guard ran no tests: {test}")
    return errors


def _shim_coverage(
    sources: dict[Path, str],
    mapped: Counter[str],
    errors: list[str],
) -> Coverage:
    discovered = {
        f"shim:{name}" for source in sources.values() for name in SHIM_MARKER.findall(source)
    }
    declared = {token for token in mapped if token.startswith("shim:")}
    dead = sorted(declared - discovered)
    if dead:
        errors.append(f"compatibility seam has no source marker: {', '.join(dead)}")
    return _cover("compatibility seam", discovered, mapped, errors)


def _projection_coverage(
    root: Path,
    rows: list[dict[str, str]],
    tables: set[str],
    errors: list[str],
) -> Coverage:
    mapped = _tokens(rows, "projection")
    discovered = set(mapped) & tables
    fixtures = root / "tests/fixtures"
    if fixtures.is_dir():
        discovered.update(
            f"{path.relative_to(root).as_posix()}/"
            for path in fixtures.iterdir()
            if path.is_dir() and any(path.glob("*.json"))
        )

    for row in rows:
        sources = CODE_TOKEN.findall(row.get("projection", ""))
        if not any(
            source in tables or (source.endswith("/") and (root / source.rstrip("/")).is_dir())
            for source in sources
        ):
            errors.append(f"read projection has no live source: {row.get('projection', '')}")
    return _cover("read projection", discovered, mapped, errors)


def _scan_sources(root: Path, production_rust: dict[Path, str]) -> dict[Path, str]:
    files: set[Path] = set()
    for configured in SCAN_ROOTS:
        path = root / configured
        if path.is_file():
            files.add(path)
            continue
        if not path.is_dir():
            continue
        for candidate in path.rglob("*"):
            relative = candidate.relative_to(root)
            if not candidate.is_file() or candidate.suffix not in TEXT_SUFFIXES:
                continue
            if IGNORED_PARTS.intersection(relative.parts):
                continue
            if any(prefix == relative or prefix in relative.parents for prefix in IGNORED_PREFIXES):
                continue
            files.add(candidate)
    sources = {}
    for path in sorted(files):
        relative = path.relative_to(root)
        if relative in production_rust:
            sources[relative] = production_rust[relative]
        else:
            text = path.read_text(errors="replace")
            sources[relative] = _production_rust(text) if path.suffix == ".rs" else text
    return sources


def _scope_matches(relative: str, scope: str) -> bool:
    if scope.endswith("/"):
        return relative.startswith(scope)
    return fnmatch.fnmatch(relative, scope)


def _vocabulary_errors(sources: dict[Path, str], rows: list[dict[str, str]]) -> list[str]:
    errors: list[str] = []
    for row in rows:
        patterns = CODE_TOKEN.findall(row.get("retired term", ""))
        scopes = CODE_TOKEN.findall(row.get("allowed scopes", ""))
        used_scopes: set[str] = set()
        for path, source in sources.items():
            if path == ARCHITECTURE:
                continue
            relative = path.as_posix()
            matching_scopes = {scope for scope in scopes if _scope_matches(relative, scope)}
            for pattern in patterns:
                case_sensitive = pattern.isupper()
                needle = pattern if case_sensitive else pattern.casefold()
                haystack = source if case_sensitive else source.casefold()
                if needle not in haystack:
                    continue
                if matching_scopes:
                    used_scopes.update(matching_scopes)
                    continue
                for number, line in enumerate(haystack.splitlines(), start=1):
                    if needle in line:
                        errors.append(f"stale vocabulary {pattern!r} at {relative}:{number}")
        for scope in sorted(set(scopes) - used_scopes):
            errors.append(f"unused vocabulary scope {scope!r} for {', '.join(patterns)}")
    return errors


def _concept_errors(rows: list[dict[str, str]]) -> list[str]:
    errors: list[str] = []
    concepts: list[str] = []
    for row in rows:
        cell = row.get("concept", "")
        match = re.match(r"^\*\*([^*]+)\*\*", cell)
        if match is None:
            errors.append(f"architecture concept has no bold name: {cell}")
            continue
        concepts.append(match.group(1).strip())

    duplicates = sorted(name for name, count in Counter(concepts).items() if count > 1)
    if duplicates:
        errors.append(f"concept named more than once: {', '.join(duplicates)}")
    return errors


def _link_errors(root: Path, text: str) -> list[str]:
    errors: list[str] = []
    architecture_dir = (root / ARCHITECTURE).parent
    for label, target in MARKDOWN_LINK.findall(text):
        if "://" in target or target.startswith("#"):
            continue
        path_text = target.split("#", 1)[0]
        path = (architecture_dir / path_text).resolve()
        try:
            path.relative_to(root.resolve())
        except ValueError:
            errors.append(f"architecture link escapes the repository: {target}")
            continue
        if not path.exists():
            errors.append(f"architecture link has no target: {target}")
            continue
        symbol = label.strip("`")
        if path.is_file() and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", symbol):
            if re.search(rf"\b{re.escape(symbol)}\b", path.read_text(errors="replace")) is None:
                errors.append(f"architecture link labels missing symbol {symbol} in {path_text}")
    return errors


def _wave_locator_errors(sources: dict[Path, str]) -> list[str]:
    errors: list[str] = []
    for relative, source in sources.items():
        for number, line in enumerate(source.splitlines(), start=1):
            if "get_wave_by_name(" in line:
                errors.append(
                    f"bare Wave lookup get_wave_by_name at {relative}:{number}; "
                    "resolve by WaveId or WaveLocator"
                )
            if "resolve_managed_wave_name" in line:
                errors.append(
                    f"name-only Wave resolver at {relative}:{number}; "
                    "resolve the Wave row and derive its display name at the leaf"
                )
    return errors


def _cover(
    name: str,
    discovered: set[str],
    mapped: Counter[str],
    errors: list[str],
) -> Coverage:
    missing = sorted(item for item in discovered if mapped[item] == 0)
    duplicates = sorted(item for item in discovered if mapped[item] > 1)
    if missing:
        errors.append(f"{name} missing from map: {', '.join(missing)}")
    if duplicates:
        errors.append(f"{name} mapped more than once: {', '.join(duplicates)}")
    covered = len(discovered) - len(missing) - len(duplicates)
    return Coverage(name=name, mapped=covered, discovered=len(discovered))


def check_repository(root: Path = REPO_ROOT) -> Report:
    errors: list[str] = []
    coverage: list[Coverage] = []
    seams: list[OpsSeam] = []
    architecture_path = root / ARCHITECTURE
    try:
        text = architecture_path.read_text()
        map_section = _section(text, "map")
        map_rows = _table(map_section)
        projections_section = _section(text, "projections")
        projection_rows = _table(projections_section)
        shims_section = _section(text, "shims")
        shim_rows = _table(shims_section)
        vocabulary_rows = _table(_section(text, "vocabulary"))

        errors.extend(_concept_errors(map_rows))

        persistence = _tokens(map_rows, "persistence")
        processes = _tokens(map_rows, "process owner")
        public = _tokens(map_rows, "public surface")
        edges = _tokens(map_rows, "external edge")
        shim_tokens = _tokens(shim_rows, "seam")

        commands, internal_commands = _discover_commands(root)
        command_locations = public + processes + shim_tokens
        coverage.append(
            _cover(
                "public API",
                commands - internal_commands,
                command_locations,
                errors,
            )
        )
        coverage.append(
            _cover(
                "process boundary",
                _discover_binaries(root) | internal_commands,
                processes + _discover_internal_graph_commands(root, internal_commands),
                errors,
            )
        )
        migrations = [(path.name, path.read_text()) for path in _ordered_migrations(root)]
        tables = _discover_tables(root, migrations)
        coverage.append(_cover("SQLite owner/mirror", tables, persistence, errors))
        errors.extend(_persistence_errors(tables, persistence))
        coverage.append(_projection_coverage(root, projection_rows, tables, errors))
        coverage.append(_cover("provider edge", _discover_providers(root), edges, errors))
        sources = _rust_sources(root)
        coverage.append(
            _cover("subprocess edge", _discover_executable_edges(sources), edges, errors)
        )
        scanned = _scan_sources(root, sources)
        coverage.append(_shim_coverage(scanned, shim_tokens, errors))
        errors.extend(_vocabulary_errors(scanned, vocabulary_rows))
        errors.extend(_link_errors(root, map_section + projections_section + shims_section))
        errors.extend(_wave_locator_errors(sources))
        errors.extend(_leaving_errors(migrations, sources))
        errors.extend(_workspace_writer_errors(sources))
        errors.extend(_workspace_checkout_errors(sources))
        seams = _ops_seams(sources, errors)
        errors.extend(_crate_boundary_errors(root))
        errors.extend(_contract_errors(sources))
        errors.extend(_behavioral_guard_errors(root))
    except (OSError, ValueError, IndexError, sqlite3.Error) as error:
        errors.append(str(error))
    return Report(coverage=coverage, ops_seams=seams, errors=errors)


def _print_report(report: Report) -> None:
    print("Architecture map coverage")
    for item in report.coverage:
        status = "PASS" if item.mapped == item.discovered else "FAIL"
        print(f"  {status}  {item.name}: {item.mapped}/{item.discovered}")
    for seam in report.ops_seams:
        forbids = ", ".join(f"{name}/" for name in seam.forbids)
        print(
            f"  {seam.status}  {seam.name} seam: {seam.files_scanned} files scanned"
            f" (forbids {forbids})"
        )
    if report.errors:
        print("\nUnexplained architecture drift:")
        for error in report.errors:
            print(f"- {error}")
        return
    print("\nZero unexplained owners, mirrors, shims, or stale vocabulary.")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--json", action="store_true", help="emit a versioned JSON report")
    parser.add_argument(
        "--behavioral", action="store_true", help="also run the focused Cargo guards"
    )
    args = parser.parse_args()
    report = check_repository(REPO_ROOT)
    if args.behavioral:
        report.errors.extend(_run_behavioral_guards(REPO_ROOT))
    if args.json:
        print(json.dumps(report.to_dict(), indent=2, sort_keys=True))
    else:
        _print_report(report)
    return 0 if report.ok else 1


if __name__ == "__main__":
    sys.exit(main())
