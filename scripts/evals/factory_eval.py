#!/usr/bin/env python3
"""Repo-agnostic eval and benchmark harness for Loopflow agents, skills, Graphs, and context.

Works on any Git repository:
    uv run python scripts/evals/factory_eval.py list --suite <suite.yaml>
    uv run python scripts/evals/factory_eval.py run --suite <suite.yaml> --repo <path> --out <dir>
    uv run python scripts/evals/factory_eval.py grade --suite <suite.yaml> --out <dir>
    uv run python scripts/evals/factory_eval.py report --suite <suite.yaml> --out <dir>
"""

from __future__ import annotations

import argparse
import ast
import concurrent.futures
import json
import os
import random
import re
import shutil
import sqlite3
import statistics
import subprocess
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import yaml

DEFAULT_RUBRIC = """\
Grade on a 40-point scale:
- correctness (0-15): edge cases, contract rigor, error handling, absence of subtle bugs
- idiomatic_fit (0-10): matches repository style, types, naming, and architecture boundaries
- simplicity (0-10): concise, zero dead code, no unnecessary abstractions or bloat
- test_quality (0-5): focused behavioral tests covering real boundaries, not mock wiring
"""

IGNORED_DIFF_PREFIXES = (".venv", "target", ".lf/prompts", "node_modules", ".build", "DerivedData")


# ── Suite schema ─────────────────────────────────────────────────────────────


@dataclass(frozen=True)
class Arm:
    name: str
    mode: str  # claude | codex | lf-skill | lf-graph
    ref: str | None = None
    model: str | None = None
    agent: str | None = None
    skill: str | None = None
    graph: str | None = None
    graph_yaml: str | None = None
    wave: str | None = None
    memory_file: str | None = None
    memory_entries: tuple[str, ...] = ()
    settings: dict[str, Any] = field(default_factory=dict)
    append_files: tuple[str, ...] = ()
    overlay_files: dict[str, str] = field(default_factory=dict)
    max_turns: int = 25
    timeout_seconds: int = 600


@dataclass(frozen=True)
class EvalTask:
    id: str
    tier: str
    prompts: tuple[Path, ...]
    base_commit: str | None = None
    holdout_dir: Path | None = None
    probe_cmd: str | None = None
    rubric_path: Path | None = None
    cache_paths: tuple[str, ...] = ()
    symlink_paths: tuple[str, ...] = ()
    setup_cmd: str | None = None


@dataclass(frozen=True)
class PruneRule:
    min_median_delta: float = 2.0
    max_task_regression: float = 1.0
    baseline_arm: str | None = None


@dataclass(frozen=True)
class Suite:
    name: str
    root: Path
    replicates: int
    judge_provider: str
    judge_model: str | None
    judge_reasoning_effort: str
    prune_rule: PruneRule
    arms: tuple[Arm, ...]
    tasks: tuple[EvalTask, ...]


def _resolve_path(base: Path, raw: str | None) -> Path | None:
    if raw is None:
        return None
    p = Path(raw)
    return p if p.is_absolute() else (base / p).resolve()


def load_suite(path: Path) -> Suite:
    suite_path = path.resolve()
    base = suite_path.parent
    raw = yaml.safe_load(suite_path.read_text()) or {}

    arms: list[Arm] = []
    for item in raw.get("arms") or []:
        mode = item["mode"]
        if mode not in {"claude", "codex", "lf-skill", "lf-graph"}:
            raise ValueError(f"Unsupported arm mode: {mode!r}")
        if mode == "lf-skill" and not item.get("skill"):
            raise ValueError(f"Arm {item['name']!r} with mode=lf-skill requires 'skill'")
        if mode == "lf-graph" and not item.get("graph"):
            raise ValueError(f"Arm {item['name']!r} with mode=lf-graph requires 'graph'")
        arms.append(
            Arm(
                name=str(item["name"]),
                mode=mode,
                ref=item.get("ref"),
                model=item.get("model"),
                agent=item.get("agent"),
                skill=item.get("skill"),
                graph=item.get("graph"),
                graph_yaml=item.get("graph_yaml"),
                wave=item.get("wave"),
                memory_file=item.get("memory_file"),
                memory_entries=tuple(item.get("memory_entries") or ()),
                settings=dict(item.get("settings") or {}),
                append_files=tuple(item.get("append_files") or ()),
                overlay_files=dict(item.get("overlay_files") or {}),
                max_turns=int(item.get("max_turns", 25)),
                timeout_seconds=int(item.get("timeout_seconds", 600)),
            )
        )

    tasks: list[EvalTask] = []
    for item in raw.get("tasks") or []:
        if item.get("checkpoints"):
            prompts = tuple(_resolve_path(base, p) for p in item["checkpoints"])
        elif item.get("prompt"):
            prompts = (_resolve_path(base, item["prompt"]),)
        else:
            raise ValueError(f"Task {item['id']!r} requires 'prompt' or 'checkpoints'")
        tasks.append(
            EvalTask(
                id=str(item["id"]),
                tier=str(item.get("tier", "small")),
                prompts=tuple(p for p in prompts if p is not None),
                base_commit=item.get("base_commit"),
                holdout_dir=_resolve_path(base, item.get("holdout_dir")),
                probe_cmd=item.get("probe_cmd"),
                rubric_path=_resolve_path(base, item.get("rubric")),
                cache_paths=tuple(item.get("cache_paths") or ()),
                symlink_paths=tuple(item.get("symlink_paths") or ()),
                setup_cmd=item.get("setup_cmd"),
            )
        )

    judge = raw.get("judge") or {}
    prune = raw.get("prune_rule") or {}
    return Suite(
        name=str(raw.get("name", suite_path.stem)),
        root=base,
        replicates=int(raw.get("replicates", 3)),
        judge_provider=str(judge.get("provider", "codex")),
        judge_model=judge.get("model"),
        judge_reasoning_effort=str(judge.get("reasoning_effort", "medium")),
        prune_rule=PruneRule(
            min_median_delta=float(prune.get("min_median_delta", 2.0)),
            max_task_regression=float(prune.get("max_task_regression", 1.0)),
            baseline_arm=prune.get("baseline_arm"),
        ),
        arms=tuple(arms),
        tasks=tuple(tasks),
    )


# ── Isolation & Git helpers ──────────────────────────────────────────────────


def _clean_env(extra: dict[str, str] | None = None) -> dict[str, str]:
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("LF_", "LOOPFLOW_", "CLAUDE", "CODEX"))
    }
    if extra:
        env.update(extra)
    return env


def _git(cwd: Path, *args: str) -> str:
    return subprocess.run(
        ["git", *args], cwd=cwd, check=True, capture_output=True, text=True
    ).stdout


def load_memory_bodies(arm: Arm, suite_root: Path) -> list[str]:
    """Resolve active memory entry bodies from arm.memory_file and arm.memory_entries."""
    bodies: list[str] = []
    if arm.memory_file:
        path = _resolve_path(suite_root, arm.memory_file)
        if path is None or not path.is_file():
            raise FileNotFoundError(f"Arm {arm.name!r} memory_file not found: {arm.memory_file}")
        raw_text = path.read_text()
        parsed = json.loads(raw_text) if path.suffix == ".json" else yaml.safe_load(raw_text)
        entries = parsed.get("entries", []) if isinstance(parsed, dict) else parsed
        if isinstance(entries, list):
            for entry in entries:
                if isinstance(entry, str):
                    if entry.strip():
                        bodies.append(entry)
                elif isinstance(entry, dict):
                    if entry.get("retired_at") is not None:
                        continue
                    body = entry.get("body")
                    if not isinstance(body, str) or not body.strip():
                        continue
                    if arm.wave:
                        owner = entry.get("owner") or {}
                        kind = owner.get("kind") if isinstance(owner, dict) else None
                        owner_name = entry.get("owner_name")
                        if kind == "wave" and owner_name != arm.wave:
                            continue
                        if kind == "task":
                            continue
                    bodies.append(body)
    bodies.extend(b for b in arm.memory_entries if b.strip())
    return bodies


def _seed_lf_memory(
    checkout: Path,
    lf_home: Path,
    arm: Arm,
    bodies: list[str],
    lf_bin: str,
) -> tuple[int, int]:
    """Register arm.wave and seed work memory into the disposable LF_HOME via `lf memory add`."""
    if arm.mode not in {"lf-skill", "lf-graph"} or (not bodies and not arm.wave):
        return 0, 0
    lf_path = shutil.which(lf_bin) or lf_bin
    env = _clean_env({"LF_HOME": str(lf_home)})
    if arm.wave:
        # Register the Wave in disposable LF_HOME; tracker-credential errors are non-fatal here.
        subprocess.run(
            [lf_path, "wave", "create", arm.wave],
            cwd=checkout,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
        )
    if not bodies:
        return 0, 0
    scope = ["--wave", arm.wave] if arm.wave else ["--repository"]
    total_bytes = 0
    for body in bodies:
        subprocess.run(
            [lf_path, "memory", "add", *scope],
            cwd=checkout,
            env=env,
            input=body,
            capture_output=True,
            text=True,
            check=True,
        )
        total_bytes += len(body.encode("utf-8"))
    return len(bodies), total_bytes


def _stage_sandbox(
    repo: Path,
    task: EvalTask,
    arm: Arm,
    run_dir: Path,
    suite_root: Path,
) -> tuple[Path, Path, str]:
    if run_dir.exists():
        shutil.rmtree(run_dir)
    run_dir.mkdir(parents=True)
    checkout = run_dir / "repo"
    lf_home = run_dir / "lf_home"
    lf_home.mkdir()

    ref = arm.ref or task.base_commit or "HEAD"
    subprocess.run(
        ["git", "clone", "--quiet", "--local", "--no-checkout", str(repo), str(checkout)],
        check=True,
    )
    origin_main = subprocess.run(
        ["git", "rev-parse", "--verify", "refs/remotes/origin/main"],
        cwd=checkout,
        capture_output=True,
        text=True,
    )
    _git(checkout, "remote", "remove", "origin")
    if origin_main.returncode == 0 and origin_main.stdout.strip():
        _git(checkout, "update-ref", "refs/remotes/origin/main", origin_main.stdout.strip())
    _git(checkout, "checkout", "--quiet", "--detach", ref)

    # Apply arm file overlays (candidate AGENTS.md, skills, or custom graph YAML)
    overlaid: list[str] = []
    for rel, source_or_text in arm.overlay_files.items():
        target = checkout / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        candidate = suite_root / source_or_text
        if candidate.is_file():
            target.write_text(candidate.read_text())
        else:
            target.write_text(source_or_text)
        overlaid.append(rel)

    if arm.graph_yaml and arm.graph:
        rel = f".lf/graphs/{arm.graph}.yaml"
        target = checkout / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        candidate = suite_root / arm.graph_yaml
        target.write_text(candidate.read_text() if candidate.is_file() else arm.graph_yaml)
        overlaid.append(rel)

    if overlaid:
        _git(checkout, "add", "--force", "--", *overlaid)
        _git(
            checkout,
            "-c",
            "user.name=eval",
            "-c",
            "user.email=eval@localhost",
            "commit",
            "--quiet",
            "--message",
            "eval overlay",
        )

    start_sha = _git(checkout, "rev-parse", "HEAD").strip()

    # Fast isolated build caches (APFS CoW on macOS; regular copy fallback elsewhere)
    for rel in task.cache_paths:
        src = repo / rel
        dst = checkout / rel
        if src.exists() and not dst.exists():
            dst.parent.mkdir(parents=True, exist_ok=True)
            cp = subprocess.run(["cp", "-cR", str(src), str(dst)], capture_output=True)
            if cp.returncode != 0:
                shutil.copytree(src, dst)

    for rel in task.symlink_paths:
        src = repo / rel
        dst = checkout / rel
        if src.exists() and not dst.exists():
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.symlink_to(src.resolve())

    # Disposable LF_HOME with read-only symlink to real accounts if present
    real_accounts = Path.home() / ".lf" / "accounts"
    if real_accounts.exists():
        (lf_home / "accounts").symlink_to(real_accounts)

    if task.setup_cmd:
        subprocess.run(
            task.setup_cmd,
            shell=True,
            cwd=checkout,
            env=_clean_env({"LF_HOME": str(lf_home)}),
            stdin=subprocess.DEVNULL,
            check=True,
        )

    return checkout, lf_home, start_sha


def capture_clean_diff(checkout: Path, start_sha: str, extra_ignore: tuple[str, ...] = ()) -> str:
    """Return a clean git diff vs start_sha, excluding build caches and symlinks."""
    ignored = set(IGNORED_DIFF_PREFIXES) | set(extra_ignore)
    untracked = _git(checkout, "ls-files", "--others", "--exclude-standard").splitlines()
    to_intent = [
        p
        for p in untracked
        if not any(p == ig or p.startswith(f"{ig}/") for ig in ignored)
        and not (checkout / p).is_symlink()
    ]
    if to_intent:
        _git(checkout, "add", "-N", "--", *to_intent)
    exclude_specs = [f":(exclude){ig}" for ig in sorted(ignored)]
    return _git(checkout, "diff", "--no-color", start_sha, "--", ".", *exclude_specs)


# ── Slop & Structural Metrics (SlopCodeBench-inspired) ──────────────────────


def _max_fn_lines_python(source: str) -> int:
    try:
        tree = ast.parse(source)
    except SyntaxError:
        return 0
    lengths = [
        (node.end_lineno - node.lineno + 1)
        for node in ast.walk(tree)
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.end_lineno
    ]
    return max(lengths, default=0)


def _max_fn_lines_braced(source: str) -> int:
    lines = source.splitlines()
    pattern = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:fn|func)\s+\w+")
    best = 0
    for idx, line in enumerate(lines):
        if not pattern.match(line):
            continue
        depth = 0
        started = False
        for end in range(idx, len(lines)):
            depth += lines[end].count("{") - lines[end].count("}")
            if "{" in lines[end]:
                started = True
            if started and depth <= 0:
                best = max(best, end - idx + 1)
                break
    return best


def compute_slop_metrics(checkout: Path, start_sha: str, diff_text: str) -> dict[str, Any]:
    added = sum(
        1 for line in diff_text.splitlines() if line.startswith("+") and not line.startswith("+++")
    )
    removed = sum(
        1 for line in diff_text.splitlines() if line.startswith("-") and not line.startswith("---")
    )
    changed_files = sorted(set(re.findall(r"^\+\+\+ b/(.+)$", diff_text, re.M)))

    max_fn_before = 0
    max_fn_after = 0
    new_sql_tables: list[str] = []
    new_sql_columns: list[str] = []

    for rel in changed_files:
        path = checkout / rel
        if not path.is_file():
            continue
        after_src = path.read_text(errors="replace")
        before = subprocess.run(
            ["git", "show", f"{start_sha}:{rel}"],
            cwd=checkout,
            capture_output=True,
            text=True,
        )
        before_src = before.stdout if before.returncode == 0 else ""

        if path.suffix == ".py":
            max_fn_before = max(max_fn_before, _max_fn_lines_python(before_src))
            max_fn_after = max(max_fn_after, _max_fn_lines_python(after_src))
        elif path.suffix in {".rs", ".swift"}:
            max_fn_before = max(max_fn_before, _max_fn_lines_braced(before_src))
            max_fn_after = max(max_fn_after, _max_fn_lines_braced(after_src))
        elif path.suffix == ".sql":
            new_sql_tables.extend(
                re.findall(
                    r"CREATE\s+TABLE(?:\s+IF\s+NOT\s+EXISTS)?\s+([A-Za-z0-9_]+)", after_src, re.I
                )
            )
            new_sql_columns.extend(
                re.findall(
                    r"ALTER\s+TABLE\s+\w+\s+ADD(?:\s+COLUMN)?\s+([A-Za-z0-9_]+)", after_src, re.I
                )
            )

    return {
        "files_changed": len(changed_files),
        "lines_added": added,
        "lines_removed": removed,
        "net_lines": added - removed,
        "max_fn_lines_before": max_fn_before,
        "max_fn_lines_after": max_fn_after,
        "max_fn_lines_delta": max_fn_after - max_fn_before,
        "new_sql_tables": sorted(set(new_sql_tables)),
        "new_sql_columns": sorted(set(new_sql_columns)),
    }


# ── Transcript Leak Audit ────────────────────────────────────────────────────


def _audit_lf_home(lf_home: Path) -> dict[str, Any]:
    """Extract token/cost/step telemetry from a disposable LF_HOME's history.db."""
    history_db = lf_home / "history.db"
    if not history_db.is_file():
        return {}
    try:
        conn = sqlite3.connect(f"file:{history_db}?mode=ro", uri=True)
        rows = conn.execute(
            "SELECT skill, graph, step, provider, model, status, "
            "input_tokens, cached_input_tokens, cache_write_tokens, "
            "output_tokens, total_input_tokens, cost_usd "
            "FROM turns ORDER BY id"
        ).fetchall()
        conn.close()
    except sqlite3.Error:
        return {}
    if not rows:
        return {}
    costs = [r[11] for r in rows if r[11] is not None]
    return {
        "lf_turns": len(rows),
        "lf_steps": [
            {
                "skill": r[0],
                "graph": r[1],
                "step": r[2],
                "provider": r[3],
                "model": r[4],
                "status": r[5],
            }
            for r in rows
        ],
        "input_tokens": sum(r[6] or 0 for r in rows),
        "cache_read_input_tokens": sum(r[7] or 0 for r in rows),
        "cache_creation_input_tokens": sum(r[8] or 0 for r in rows),
        "output_tokens": sum(r[9] or 0 for r in rows),
        "total_input_tokens": sum(r[10] or 0 for r in rows),
        "cost_usd": round(sum(costs), 4) if costs else None,
    }


def audit_transcript(
    transcript_path: Path, checkout: Path, mode: str, lf_home: Path | None = None
) -> dict[str, Any]:
    if mode in {"lf-skill", "lf-graph"} and lf_home is not None:
        lf_meta = _audit_lf_home(lf_home)
        return {
            "leaks": [],
            "md_files_opened": [],
            "cost_usd": lf_meta.get("cost_usd"),
            "num_turns": lf_meta.get("lf_turns"),
            "cache_creation_input_tokens": lf_meta.get("cache_creation_input_tokens"),
            "cache_read_input_tokens": lf_meta.get("cache_read_input_tokens"),
            "output_tokens": lf_meta.get("output_tokens"),
            "total_input_tokens": lf_meta.get("total_input_tokens"),
            "lf_steps": lf_meta.get("lf_steps", []),
        }
    if not transcript_path.is_file():
        return {"leaks": [], "md_files_opened": [], "cost_usd": None, "num_turns": None}

    text = transcript_path.read_text(errors="replace")
    checkout_res = str(checkout.resolve())
    checkout_raw = str(checkout)
    leaks: list[str] = []
    opened: set[str] = set()
    cost_usd: float | None = None
    num_turns: int | None = None
    cache_create: int | None = None
    cache_read: int | None = None
    output_tokens: int | None = None

    for raw in text.splitlines():
        raw = raw.strip()
        if not raw or not raw.startswith("{"):
            continue
        try:
            ev = json.loads(raw)
        except json.JSONDecodeError:
            continue

        if mode == "claude":
            etype = ev.get("type")
            if etype == "system" and ev.get("subtype") == "init":
                for field_name in ("skills", "mcp_servers", "slash_commands"):
                    val = ev.get(field_name) or []
                    if val:
                        leaks.append(f"leaked {field_name}: {val}")
            elif etype == "assistant":
                for block in (ev.get("message") or {}).get("content") or []:
                    if not isinstance(block, dict) or block.get("type") != "tool_use":
                        continue
                    name = block.get("name")
                    inp = block.get("input") or {}
                    if name == "Read" and isinstance(inp.get("file_path"), str):
                        fp = inp["file_path"]
                        if fp.startswith(checkout_res + "/"):
                            opened.add(fp[len(checkout_res) + 1 :])
                        elif fp.startswith(checkout_raw + "/"):
                            opened.add(fp[len(checkout_raw) + 1 :])
                        elif "/tool-results/" not in fp:
                            leaks.append(f"external file read: {fp}")
                    elif name == "Bash" and isinstance(inp.get("command"), str):
                        cmd = inp["command"]
                        if "<<" not in cmd and re.search(r"\b(cat|head|tail|sed|less)\b", cmd):
                            for match in re.findall(r"[\w./-]+\.md\b", cmd):
                                opened.add(match)
            elif etype == "result":
                usage = ev.get("usage") or {}
                cost_usd = ev.get("total_cost_usd")
                num_turns = ev.get("num_turns")
                cache_create = usage.get("cache_creation_input_tokens")
                cache_read = usage.get("cache_read_input_tokens")
                output_tokens = usage.get("output_tokens")
        elif mode == "codex":
            item = ev.get("item") if isinstance(ev.get("item"), dict) else {}
            if item.get("type") == "command_execution" and isinstance(item.get("command"), str):
                cmd = item["command"]
                if "<<" not in cmd and re.search(r"\b(cat|head|tail|sed|less)\b", cmd):
                    for match in re.findall(r"[\w./-]+\.md\b", cmd):
                        opened.add(match)
            usage = ev.get("usage") if isinstance(ev.get("usage"), dict) else None
            if usage:
                output_tokens = usage.get("output_tokens")
                cache_read = usage.get("cached_input_tokens")

    md_opened = sorted(p for p in opened if p.endswith(".md"))
    return {
        "leaks": sorted(set(leaks)),
        "md_files_opened": md_opened,
        "cost_usd": cost_usd,
        "num_turns": num_turns,
        "cache_creation_input_tokens": cache_create,
        "cache_read_input_tokens": cache_read,
        "output_tokens": output_tokens,
    }


# ── Execution across all 4 Arm modes ────────────────────────────────────────


def _run_checkpoint(
    arm: Arm,
    prompt_text: str,
    checkout: Path,
    lf_home: Path,
    run_dir: Path,
    cp_index: int,
    lf_bin: str,
    memory_bodies: list[str] | None = None,
) -> tuple[int | str, float, Path]:
    transcript = run_dir / f"transcript_cp{cp_index}.jsonl"
    stderr_log = run_dir / f"stderr_cp{cp_index}.log"
    env = _clean_env()

    if arm.mode == "claude":
        cmd = [
            "claude",
            "-p",
            prompt_text,
            "--setting-sources",
            "",
            "--disable-slash-commands",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--dangerously-skip-permissions",
            "--output-format",
            "stream-json",
            "--verbose",
            "--max-turns",
            str(arm.max_turns),
        ]
        if arm.model:
            cmd.extend(["--model", arm.model])
        parts: list[str] = []
        for rel in arm.append_files:
            fp = checkout / rel
            if fp.is_file():
                parts.append(f"<!-- source: {rel} -->\n{fp.read_text()}")
        if memory_bodies:
            label = f"Wave {arm.wave}" if arm.wave else "Repository"
            for idx, body in enumerate(memory_bodies, start=1):
                parts.append(f"<!-- work_memory ({label} #{idx}) -->\n{body}")
        if parts:
            append_path = run_dir / f"append_cp{cp_index}.md"
            append_path.write_text("\n\n".join(parts))
            cmd.extend(["--append-system-prompt-file", str(append_path)])
    elif arm.mode == "codex":
        cmd = [
            "codex",
            "exec",
            "--ephemeral",
            "--json",
            "--dangerously-bypass-approvals-and-sandbox",
            prompt_text,
        ]
        if arm.model:
            cmd.extend(["--model", arm.model])
    elif arm.mode in {"lf-skill", "lf-graph"}:
        env["LF_HOME"] = str(lf_home)
        lf_path = shutil.which(lf_bin) or lf_bin
        cmd = [lf_path, "-b"]
        if arm.wave:
            cmd.extend(["--wave", arm.wave])
        if arm.agent:
            cmd.extend(["-a", arm.agent])
        for key, value in arm.settings.items():
            encoded = value if isinstance(value, str) else yaml.safe_dump(value).strip()
            cmd.extend(["--setting", f"{key}={encoded}"])
        if arm.mode == "lf-skill":
            cmd.extend(["skill", arm.skill or "", prompt_text])
        else:
            cmd.extend(["graph", arm.graph or "", prompt_text])
    else:
        raise ValueError(f"Unsupported mode: {arm.mode}")

    started = time.monotonic()
    try:
        with transcript.open("w") as out, stderr_log.open("w") as err:
            proc = subprocess.run(
                cmd,
                cwd=checkout,
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=out,
                stderr=err,
                timeout=arm.timeout_seconds,
            )
        exit_code: int | str = proc.returncode
    except subprocess.TimeoutExpired:
        exit_code = "timeout"
    return exit_code, round(time.monotonic() - started, 2), transcript


def _run_holdout_probe(
    task: EvalTask, checkout: Path, checkpoint: int | None = None
) -> dict[str, Any]:
    if not task.probe_cmd:
        return {"score": 0, "max": 0, "checks": {}}
    with tempfile.TemporaryDirectory(prefix="lf-eval-holdout-") as tmp:
        holdout_copy = Path(tmp) / "holdout"
        if task.holdout_dir and task.holdout_dir.is_dir():
            shutil.copytree(task.holdout_dir, holdout_copy)
        else:
            holdout_copy.mkdir()
        cp_val = checkpoint if checkpoint is not None else len(task.prompts)
        rendered = task.probe_cmd.format(
            holdout=str(holdout_copy), repo=str(checkout), checkpoint=cp_val
        )
        try:
            proc = subprocess.run(
                rendered,
                shell=True,
                cwd=checkout,
                env=_clean_env(),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=360,
            )
        except subprocess.TimeoutExpired:
            return {"score": 0, "max": 60, "checks": {"error": "probe_timeout"}}
        stdout = proc.stdout.strip()
        match = re.search(r"\{.*\}\s*$", stdout, re.S)
        if match:
            try:
                parsed = json.loads(match.group(0))
                if isinstance(parsed, dict) and "score" in parsed:
                    return parsed
            except json.JSONDecodeError:
                pass
        return {
            "score": 60 if proc.returncode == 0 else 0,
            "max": 60,
            "checks": {
                "exit_code": proc.returncode,
                "stdout_tail": stdout[-500:],
                "stderr_tail": proc.stderr.strip()[-500:],
            },
        }


def run_replicate(
    suite: Suite,
    repo: Path,
    task: EvalTask,
    arm: Arm,
    rep: int,
    out_root: Path,
    lf_bin: str,
) -> dict[str, Any]:
    run_dir = out_root / task.id / f"{arm.name}_r{rep}"
    checkout, lf_home, start_sha = _stage_sandbox(repo, task, arm, run_dir, suite.root)
    memory_bodies = load_memory_bodies(arm, suite.root)
    if arm.mode in {"lf-skill", "lf-graph"}:
        mem_count, mem_bytes = _seed_lf_memory(checkout, lf_home, arm, memory_bodies, lf_bin)
    else:
        mem_count = len(memory_bodies)
        mem_bytes = sum(len(b.encode("utf-8")) for b in memory_bodies)

    checkpoints_out: list[dict[str, Any]] = []
    total_wall = 0.0
    final_exit: int | str = 0
    all_leaks: list[str] = []
    all_md_opened: set[str] = set()
    total_cost = 0.0
    has_cost = False

    for idx, prompt_path in enumerate(task.prompts, start=1):
        prompt_text = prompt_path.read_text()
        exit_code, elapsed, transcript = _run_checkpoint(
            arm, prompt_text, checkout, lf_home, run_dir, idx, lf_bin, memory_bodies=memory_bodies
        )
        total_wall += elapsed
        final_exit = exit_code
        audit = audit_transcript(transcript, checkout, arm.mode, lf_home=lf_home)
        all_leaks.extend(audit["leaks"])
        all_md_opened.update(audit["md_files_opened"])
        if audit["cost_usd"] is not None:
            total_cost += audit["cost_usd"]
            has_cost = True
        cp_diff = capture_clean_diff(checkout, start_sha, task.cache_paths + task.symlink_paths)
        cp_slop = compute_slop_metrics(checkout, start_sha, cp_diff)
        cp_probe = (
            _run_holdout_probe(task, checkout, checkpoint=idx) if len(task.prompts) > 1 else None
        )
        checkpoints_out.append(
            {
                "checkpoint": idx,
                "exit_code": exit_code,
                "wall_seconds": elapsed,
                "audit": audit,
                "slop": cp_slop,
                **({"probes": cp_probe} if cp_probe is not None else {}),
            }
        )
        # Checkpoint commit so subsequent checkpoints build on prior work cleanly
        if idx < len(task.prompts):
            _git(checkout, "add", "-A")
            _git(
                checkout,
                "-c",
                "user.name=eval",
                "-c",
                "user.email=eval@localhost",
                "commit",
                "--quiet",
                "--allow-empty",
                "--message",
                f"checkpoint {idx}",
            )

    diff_text = capture_clean_diff(checkout, start_sha, task.cache_paths + task.symlink_paths)
    (run_dir / "diff.patch").write_text(diff_text)
    slop = compute_slop_metrics(checkout, start_sha, diff_text)
    probes = _run_holdout_probe(task, checkout)

    result = {
        "suite": suite.name,
        "task": task.id,
        "tier": task.tier,
        "arm": arm.name,
        "mode": arm.mode,
        "wave": arm.wave,
        "memory_entries_seeded": mem_count,
        "memory_bytes_seeded": mem_bytes,
        "rep": rep,
        "start_sha": start_sha,
        "exit_code": final_exit,
        "wall_seconds": round(total_wall, 2),
        "cost_usd": round(total_cost, 4) if has_cost else None,
        "leaks": sorted(set(all_leaks)),
        "md_files_opened": sorted(all_md_opened),
        "slop": slop,
        "probes": probes,
        "checkpoints": checkpoints_out,
    }
    (run_dir / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    cost_str = f"${total_cost:.3f}" if has_cost else "n/a"
    print(
        f"[{task.id}][{arm.name} r{rep}] exit={final_exit} time={total_wall:.1f}s "
        f"probe={probes['score']}/{probes.get('max', 60)} "
        f"net_loc={slop['net_lines']:+d} md_opened={len(all_md_opened)} cost={cost_str}",
        flush=True,
    )
    return result


# ── Blinded Judge & Prune Rule ───────────────────────────────────────────────


def sanitize_diff(diff_text: str, arm_names: tuple[str, ...]) -> str:
    cleaned = re.sub(r"\b[0-9a-f]{7,40}\b", "<HASH>", diff_text)
    for name in arm_names:
        if len(name) >= 4:
            cleaned = re.sub(re.escape(name), "<REDACTED>", cleaned, flags=re.I)
    return cleaned


def _run_judge(
    cand_id: str,
    task: EvalTask,
    diff_text: str,
    probes: dict[str, Any],
    slop: dict[str, Any],
    suite: Suite,
) -> dict[str, Any]:
    task_prompt = "\n\n---\n\n".join(p.read_text() for p in task.prompts)
    rubric = (
        task.rubric_path.read_text()
        if task.rubric_path and task.rubric_path.is_file()
        else DEFAULT_RUBRIC
    )
    prompt = (
        f"You are a strict, blinded code reviewer grading ONE anonymized candidate "
        f"solution (`{cand_id}`).\n"
        "You have no knowledge of which model, prompt, skill, or Graph produced it.\n\n"
        f"## Task specification\n{task_prompt}\n\n"
        f"## Hidden holdout probe results\n{json.dumps(probes, indent=2)}\n\n"
        f"## Structural metrics\n{json.dumps(slop, indent=2)}\n\n"
        f"## Anonymized git diff\n```diff\n"
        f"{sanitize_diff(diff_text, tuple(a.name for a in suite.arms))[:28000]}\n```\n\n"
        f"## Rubric\n{rubric}\n\n"
        "Return ONLY a single valid JSON object (no markdown fences):\n"
        f'{{"candidate": "{cand_id}", "correctness": <int>, "idiomatic_fit": <int>, '
        '"simplicity": <int>, "test_quality": <int>, "total": <int 0-40>, '
        '"notes": "<2 concise sentences naming concrete flaws or strengths>"}\n'
    )
    with tempfile.TemporaryDirectory(prefix="lf-eval-judge-") as td:
        out_file = Path(td) / "judge.txt"
        if suite.judge_provider == "codex":
            cmd = [
                "codex",
                "exec",
                "--ephemeral",
                "--skip-git-repo-check",
                "-c",
                f'model_reasoning_effort="{suite.judge_reasoning_effort}"',
                "-o",
                str(out_file),
                prompt,
            ]
            if suite.judge_model:
                cmd.extend(["--model", suite.judge_model])
            proc = subprocess.run(
                cmd,
                cwd=td,
                env=_clean_env(),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=180,
            )
            raw = (
                out_file.read_text(errors="replace").strip()
                if out_file.exists()
                else proc.stdout.strip()
            )
        elif suite.judge_provider == "claude":
            cmd = [
                "claude",
                "-p",
                prompt,
                "--setting-sources",
                "",
                "--disable-slash-commands",
                "--strict-mcp-config",
                "--no-session-persistence",
                "--output-format",
                "text",
                "--max-turns",
                "1",
            ]
            if suite.judge_model:
                cmd.extend(["--model", suite.judge_model])
            proc = subprocess.run(
                cmd,
                cwd=td,
                env=_clean_env(),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=180,
            )
            raw = proc.stdout.strip()
        else:
            raise ValueError(f"Unsupported judge provider: {suite.judge_provider}")

        match = re.search(r"\{.*\}", raw, re.S)
        if not match:
            return {"candidate": cand_id, "error": raw[:300], "total": 0}
        parsed = json.loads(match.group(0))
        if all(k in parsed for k in ("correctness", "idiomatic_fit", "simplicity", "test_quality")):
            parsed["total"] = sum(
                int(parsed[k])
                for k in ("correctness", "idiomatic_fit", "simplicity", "test_quality")
            )
        else:
            parsed["total"] = int(parsed.get("total", 0))
        return parsed


def evaluate_prune_rule(
    summary: dict[str, Any], rule: PruneRule, arm_order: list[str]
) -> dict[str, Any]:
    """Compare each candidate arm against baseline_arm (or the first arm in arm_order)."""
    if not arm_order:
        return {"winner": None, "comparisons": []}
    baseline = rule.baseline_arm if rule.baseline_arm in arm_order else arm_order[0]
    base_med = summary["by_arm"][baseline]["median_total"]
    comparisons = []
    winner = baseline
    winner_med = base_med

    for arm in arm_order:
        if arm == baseline:
            continue
        arm_med = summary["by_arm"][arm]["median_total"]
        delta = round(arm_med - base_med, 2)
        worst_reg = 0.0
        for key, row in summary["by_task_arm"].items():
            task_id, arm_name = key.split(":", 1)
            if arm_name != arm:
                continue
            base_row = summary["by_task_arm"].get(f"{task_id}:{baseline}")
            if base_row:
                reg = base_row["median_total"] - row["median_total"]
                worst_reg = max(worst_reg, reg)
        passes = delta >= rule.min_median_delta and worst_reg <= rule.max_task_regression
        comparisons.append(
            {
                "arm": arm,
                "vs_baseline": baseline,
                "median_delta": delta,
                "worst_task_regression": round(worst_reg, 2),
                "passes_prune_rule": passes,
            }
        )
        if passes and arm_med > winner_med:
            winner = arm
            winner_med = arm_med

    return {"baseline": baseline, "winner": winner, "comparisons": comparisons}


def grade_and_report(suite: Suite, out_root: Path, workers: int = 3) -> dict[str, Any]:
    task_map = {t.id: t for t in suite.tasks}
    records: list[tuple[EvalTask, dict[str, Any], str]] = []
    for res_path in sorted(out_root.glob("*/*/result.json")):
        meta = json.loads(res_path.read_text())
        task = task_map.get(meta["task"])
        if task is None:
            continue
        diff_path = res_path.parent / "diff.patch"
        diff = diff_path.read_text() if diff_path.is_file() else ""
        records.append((task, meta, diff))

    rng = random.Random(20261204)
    order = list(range(len(records)))
    rng.shuffle(order)

    blind_key: dict[str, dict[str, Any]] = {}
    judge_jobs = []
    for idx, rec_idx in enumerate(order, start=1):
        task, meta, diff = records[rec_idx]
        cand_id = f"cand_{idx:02d}"
        blind_key[cand_id] = {"task": task.id, "arm": meta["arm"], "rep": meta["rep"]}
        judge_jobs.append((cand_id, task, diff, meta["probes"], meta["slop"]))

    (out_root / "blind_key.json").write_text(json.dumps(blind_key, indent=2) + "\n")
    judge_scores: dict[str, dict[str, Any]] = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        futs = {
            pool.submit(_run_judge, cid, t, d, p, s, suite): cid for cid, t, d, p, s in judge_jobs
        }
        for fut in concurrent.futures.as_completed(futs):
            cid = futs[fut]
            res = fut.result()
            judge_scores[cid] = res
            print(f"  [{cid}] judge={res.get('total')}/40 {res.get('notes', '')[:85]}", flush=True)

    rows = []
    for cid, info in sorted(blind_key.items()):
        rdir = out_root / info["task"] / f"{info['arm']}_r{info['rep']}"
        meta = json.loads((rdir / "result.json").read_text())
        j = judge_scores[cid]
        total = int(meta["probes"]["score"]) + int(j["total"])
        rows.append({**meta, "candidate": cid, "judge": j, "total_score": total})

    arm_names = [a.name for a in suite.arms if any(r["arm"] == a.name for r in rows)]
    by_arm: dict[str, Any] = {}
    by_task_arm: dict[str, Any] = {}
    for arm_name in arm_names:
        a_rows = [r for r in rows if r["arm"] == arm_name]
        costs = [r["cost_usd"] for r in a_rows if r["cost_usd"] is not None]
        by_arm[arm_name] = {
            "n": len(a_rows),
            "median_total": statistics.median([r["total_score"] for r in a_rows]),
            "mean_total": round(statistics.mean([r["total_score"] for r in a_rows]), 2),
            "median_probe": statistics.median([r["probes"]["score"] for r in a_rows]),
            "median_judge": statistics.median([r["judge"]["total"] for r in a_rows]),
            "median_net_loc": statistics.median([r["slop"]["net_lines"] for r in a_rows]),
            "median_seconds": round(statistics.median([r["wall_seconds"] for r in a_rows]), 1),
            "total_cost_usd": round(sum(costs), 3) if costs else None,
            "leaks": sum(len(r["leaks"]) for r in a_rows),
        }
        for task in suite.tasks:
            ta_rows = [r for r in a_rows if r["task"] == task.id]
            if ta_rows:
                by_task_arm[f"{task.id}:{arm_name}"] = {
                    "scores": [r["total_score"] for r in ta_rows],
                    "probes": [r["probes"]["score"] for r in ta_rows],
                    "judges": [r["judge"]["total"] for r in ta_rows],
                    "median_total": statistics.median([r["total_score"] for r in ta_rows]),
                }

    summary = {"by_arm": by_arm, "by_task_arm": by_task_arm}
    verdict = evaluate_prune_rule(summary, suite.prune_rule, arm_names)
    report = {"suite": suite.name, "summary": summary, "verdict": verdict, "replicates": rows}
    (out_root / "scorecard.json").write_text(json.dumps(report, indent=2) + "\n")
    return report


def format_markdown_report(report: dict[str, Any]) -> str:
    header = (
        "| Arm | n | Median Total | Probe | Judge | Median Net LOC "
        "| Median Time | Total Cost | Leaks |"
    )
    lines = [
        f"# Eval Scorecard: {report['suite']}",
        "",
        header,
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for arm, stats in report["summary"]["by_arm"].items():
        cost = f"${stats['total_cost_usd']:.3f}" if stats["total_cost_usd"] is not None else "n/a"
        row = (
            f"| `{arm}` | {stats['n']} | **{stats['median_total']}** | {stats['median_probe']} | "
            f"{stats['median_judge']} | {stats['median_net_loc']:+g} | "
            f"{stats['median_seconds']}s | {cost} | {stats['leaks']} |"
        )
        lines.append(row)
    verdict = report.get("verdict") or {}
    winner = verdict.get("winner")
    baseline = verdict.get("baseline")
    lines.extend(["", f"**Prune-rule winner:** `{winner}` (baseline `{baseline}`)"])
    for comp in verdict.get("comparisons") or []:
        status = "KEEP" if comp["passes_prune_rule"] else "DROP"
        lines.append(
            f"- `{comp['arm']}` vs `{comp['vs_baseline']}`: delta={comp['median_delta']:+.2f}, "
            f"worst_regression={comp['worst_task_regression']:.2f} → **{status}**"
        )
    return "\n".join(lines) + "\n"


# ── CLI ──────────────────────────────────────────────────────────────────────


def reprobe_existing(
    suite: Suite, out_root: Path, task_filter: list[str] | None = None, workers: int = 1
) -> None:
    """Re-run holdout probes and rebuild result.json from existing completed sandboxes."""
    task_map = {t.id: t for t in suite.tasks}
    arm_map = {a.name: a for a in suite.arms}
    jobs: list[tuple[EvalTask, Arm, int, Path]] = []
    for task_dir in sorted(out_root.iterdir()):
        if not task_dir.is_dir() or task_dir.name not in task_map:
            continue
        if task_filter and task_dir.name not in task_filter:
            continue
        task = task_map[task_dir.name]
        for run_dir in sorted(task_dir.iterdir()):
            if not run_dir.is_dir() or not (run_dir / "repo").is_dir():
                continue
            m = re.match(r"^(.+)_r(\d+)$", run_dir.name)
            if not m or m.group(1) not in arm_map:
                continue
            jobs.append((task, arm_map[m.group(1)], int(m.group(2)), run_dir))

    def _one(job: tuple[EvalTask, Arm, int, Path]) -> None:
        task, arm, rep, run_dir = job
        checkout = run_dir / "repo"
        lf_home = run_dir / "lf_home"
        prior = (
            json.loads((run_dir / "result.json").read_text())
            if (run_dir / "result.json").is_file()
            else {}
        )
        start_sha = prior.get("start_sha") or _git(checkout, "rev-parse", "HEAD").strip()
        diff_text = capture_clean_diff(checkout, start_sha, task.cache_paths + task.symlink_paths)
        (run_dir / "diff.patch").write_text(diff_text)
        slop = compute_slop_metrics(checkout, start_sha, diff_text)
        transcripts = sorted(run_dir.glob("transcript_cp*.jsonl"))
        all_leaks: list[str] = []
        all_md: set[str] = set()
        total_cost = 0.0
        has_cost = False
        for tp in transcripts:
            audit = audit_transcript(tp, checkout, arm.mode, lf_home=lf_home)
            all_leaks.extend(audit["leaks"])
            all_md.update(audit["md_files_opened"])
            if audit["cost_usd"] is not None:
                total_cost += audit["cost_usd"]
                has_cost = True
        probes = _run_holdout_probe(task, checkout)
        result = {
            "suite": suite.name,
            "task": task.id,
            "tier": task.tier,
            "arm": arm.name,
            "mode": arm.mode,
            "rep": rep,
            "start_sha": start_sha,
            "exit_code": prior.get("exit_code", 0),
            "wall_seconds": prior.get("wall_seconds", 0.0),
            "cost_usd": round(total_cost, 4) if has_cost else prior.get("cost_usd"),
            "leaks": sorted(set(all_leaks)),
            "md_files_opened": sorted(all_md),
            "slop": slop,
            "probes": probes,
            "checkpoints": prior.get("checkpoints", []),
        }
        (run_dir / "result.json").write_text(json.dumps(result, indent=2) + "\n")
        score = probes["score"]
        max_pts = probes.get("max", 60)
        print(
            f"[reprobe][{task.id}][{arm.name} r{rep}] probe={score}/{max_pts} "
            f"net_loc={slop['net_lines']:+d}",
            flush=True,
        )

    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        for fut in [pool.submit(_one, j) for j in jobs]:
            fut.result()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_list = sub.add_parser("list", help="Inspect tasks, arms, and prune rule (no spend)")
    p_list.add_argument("--suite", type=Path, required=True)

    p_run = sub.add_parser("run", help="Run isolated replicates across tasks and arms")
    p_run.add_argument("--suite", type=Path, required=True)
    p_run.add_argument("--repo", type=Path, default=Path.cwd())
    p_run.add_argument("--out", type=Path, required=True)
    p_run.add_argument("--tasks", nargs="*", help="Filter to specific task IDs")
    p_run.add_argument("--arms", nargs="*", help="Filter to specific arm names")
    p_run.add_argument("--replicates", type=int, help="Override replicate count")
    p_run.add_argument("--workers", type=int, default=3)
    p_run.add_argument("--lf", default="lf", help="lf binary for lf-skill/lf-graph arms")

    p_reprobe = sub.add_parser(
        "reprobe", help="Re-run holdout probes on existing completed sandboxes"
    )
    p_reprobe.add_argument("--suite", type=Path, required=True)
    p_reprobe.add_argument("--out", type=Path, required=True)
    p_reprobe.add_argument("--tasks", nargs="*", help="Filter to specific task IDs")
    p_reprobe.add_argument("--workers", type=int, default=1)

    p_grade = sub.add_parser("grade", help="Run blinded cross-provider judge and emit scorecard")
    p_grade.add_argument("--suite", type=Path, required=True)
    p_grade.add_argument("--out", type=Path, required=True)
    p_grade.add_argument("--workers", type=int, default=3)

    p_rep = sub.add_parser("report", help="Render Markdown scorecard from scorecard.json")
    p_rep.add_argument("--out", type=Path, required=True)

    args = parser.parse_args()
    if args.cmd == "report":
        report = json.loads((args.out / "scorecard.json").read_text())
        print(format_markdown_report(report))
        return 0

    suite = load_suite(args.suite)
    if args.cmd == "list":
        print(
            json.dumps(
                {
                    "suite": suite.name,
                    "replicates": suite.replicates,
                    "judge": suite.judge_provider,
                    "prune_rule": suite.prune_rule.__dict__,
                    "arms": [
                        {"name": a.name, "mode": a.mode, "ref": a.ref, "settings": a.settings}
                        for a in suite.arms
                    ],
                    "tasks": [
                        {"id": t.id, "tier": t.tier, "checkpoints": len(t.prompts)}
                        for t in suite.tasks
                    ],
                },
                indent=2,
            )
        )
        return 0

    if args.cmd == "run":
        tasks = [t for t in suite.tasks if not args.tasks or t.id in args.tasks]
        arms = [a for a in suite.arms if not args.arms or a.name in args.arms]
        reps = args.replicates or suite.replicates
        args.out.mkdir(parents=True, exist_ok=True)
        jobs = [(t, a, r) for t in tasks for a in arms for r in range(1, reps + 1)]
        print(f"Running {len(jobs)} isolated trials (workers={args.workers})...", flush=True)
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
            futs = [
                pool.submit(run_replicate, suite, args.repo.resolve(), t, a, r, args.out, args.lf)
                for t, a, r in jobs
            ]
            for fut in concurrent.futures.as_completed(futs):
                fut.result()
        return 0

    if args.cmd == "reprobe":
        reprobe_existing(suite, args.out, task_filter=args.tasks, workers=args.workers)
        return 0

    report = grade_and_report(suite, args.out, workers=args.workers)
    print("\n" + format_markdown_report(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
