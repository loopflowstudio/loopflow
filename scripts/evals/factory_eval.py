#!/usr/bin/env python3
"""Repo-agnostic eval and experiment runner for Loopflow.

Model:
  Eval       = Task (skill or graph + prompt(s) + base_commit + holdout) + Judge (skill)
  Config     = Loopflow configuration overlay (settings, SOUL.md, overlay_files, memory, lf_bin)
  Experiment = Eval(s) + Configs + WinRule -> validate, run, grade, report, apply (--publish)

Usage:
    uv run python scripts/evals/factory_eval.py validate --evals .lf/evals
    uv run python scripts/evals/factory_eval.py list --experiment <exp.yaml>
    uv run python scripts/evals/factory_eval.py run --experiment <exp.yaml> --repo . --out /tmp/out
    uv run python scripts/evals/factory_eval.py grade --experiment <exp.yaml> --out /tmp/out
    uv run python scripts/evals/factory_eval.py report --out /tmp/out
    uv run python scripts/evals/factory_eval.py apply \\
      --experiment <exp.yaml> --out /tmp/out --repo . [--publish]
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

IGNORED_DIFF_PREFIXES = (
    ".venv",
    "target",
    ".lf/prompts",
    ".lf/tmp",
    "node_modules",
    ".build",
    "DerivedData",
)


# ── Domain types: Eval, Config, WinRule, Experiment ──────────────────────────


@dataclass(frozen=True)
class Eval:
    """One reusable eval: Task + Judge skill + optional fixed base_config."""

    id: str
    root: Path
    tier: str = "medium"
    task: str = "implement"  # skill name, or "graph:<name>"
    judge: str = "eval-judge"  # skill name or path to a local judge .md skill
    prompts: tuple[Path, ...] = ()
    base_commit: str | None = None
    reference_commit: str | None = None
    holdout_dir: Path | None = None
    probe_cmd: str | None = None
    cache_paths: tuple[str, ...] = ()
    symlink_paths: tuple[str, ...] = ()
    setup_cmd: str | None = None
    base_config: Config | None = None
    scale: str = "unit"  # "unit" -> [0.0, 1.0]; "unbounded" -> [0.0, inf), higher is always better


@dataclass(frozen=True)
class Config:
    """One Loopflow configuration to test and optionally install if it wins."""

    name: str
    root: Path
    lf_bin: str = "lf"
    agent: str | None = None
    task_override: str | None = None  # override eval.task (e.g. "graph:build" vs "implement")
    settings: dict[str, Any] = field(default_factory=dict)
    soul: str | None = None  # path relative to root, or inline SOUL.md text
    overlay_files: dict[str, str] = field(default_factory=dict)
    wave: str | None = None
    memory_file: str | None = None
    memory_entries: tuple[str, ...] = ()
    timeout_seconds: int = 600
    # Optional bare-harness baseline (no lf); normal configs leave harness=None and run `lf -b`.
    harness: str | None = None  # None | "claude" | "codex"
    model: str | None = None
    max_turns: int = 25


@dataclass(frozen=True)
class WinRule:
    baseline: str | None = None
    min_median_delta: float = 0.02
    max_eval_regression: float = 0.01
    max_cost_ratio: float | None = None


@dataclass(frozen=True)
class Experiment:
    name: str
    root: Path
    evals: tuple[Eval, ...]
    configs: tuple[Config, ...]
    base_config: Config | None = None
    replicates: int = 3
    judge_agent: str | None = None
    judge_lf_bin: str = "lf"
    win_rule: WinRule = field(default_factory=WinRule)


def merge_configs(
    *layers: Config | None, name: str | None = None
) -> Config:
    """Merge Config layers in precedence order (later layers win).

    Used to combine eval.base_config -> experiment.base_config -> candidate config
    at run time while keeping candidate config clean for `apply`.
    """
    present = [c for c in layers if c is not None]
    if not present:
        raise ValueError("merge_configs requires at least one Config")
    last = present[-1]
    merged_settings: dict[str, Any] = {}
    merged_overlays: dict[str, str] = {}
    merged_mem_entries: list[str] = []
    lf_bin = "lf"
    agent: str | None = None
    task_override: str | None = None
    soul: str | None = None
    wave: str | None = None
    memory_file: str | None = None
    timeout_seconds = 600
    harness: str | None = None
    model: str | None = None
    max_turns = 25

    for cfg in present:
        merged_settings.update(cfg.settings)
        for rel, src in cfg.overlay_files.items():
            # Resolve relative file paths eagerly against each layer's own root.
            merged_overlays[rel] = _read_path_or_inline(cfg.root, src)
        if cfg.soul is not None:
            soul = _read_path_or_inline(cfg.root, cfg.soul)
        if cfg.lf_bin != "lf":
            lf_bin = cfg.lf_bin
        if cfg.agent is not None:
            agent = cfg.agent
        if cfg.task_override is not None:
            task_override = cfg.task_override
        if cfg.wave is not None:
            wave = cfg.wave
        if cfg.memory_file is not None:
            resolved = _resolve_path(cfg.root, cfg.memory_file)
            memory_file = str(resolved) if resolved is not None else cfg.memory_file
        merged_mem_entries.extend(cfg.memory_entries)
        if cfg.timeout_seconds != 600:
            timeout_seconds = cfg.timeout_seconds
        if cfg.harness is not None:
            harness = cfg.harness
        if cfg.model is not None:
            model = cfg.model
        if cfg.max_turns != 25:
            max_turns = cfg.max_turns

    return Config(
        name=name or last.name,
        root=last.root,
        lf_bin=lf_bin,
        agent=agent,
        task_override=task_override,
        settings=merged_settings,
        soul=soul,
        overlay_files=merged_overlays,
        wave=wave,
        memory_file=memory_file,
        memory_entries=tuple(merged_mem_entries),
        timeout_seconds=timeout_seconds,
        harness=harness,
        model=model,
        max_turns=max_turns,
    )


def _resolve_path(base: Path, raw: str | None) -> Path | None:
    if raw is None:
        return None
    p = Path(raw)
    return p if p.is_absolute() else (base / p).resolve()


def _read_path_or_inline(base: Path, source_or_text: str) -> str:
    candidate = _resolve_path(base, source_or_text)
    if candidate is not None and candidate.is_file():
        return candidate.read_text()
    return source_or_text


def load_eval(path: Path) -> Eval:
    resolved = path.resolve()
    eval_file = resolved / "eval.yaml" if resolved.is_dir() else resolved
    if not eval_file.is_file():
        raise FileNotFoundError(f"Eval file not found: {eval_file}")
    base = eval_file.parent
    raw = yaml.safe_load(eval_file.read_text()) or {}

    if raw.get("checkpoints"):
        prompts = tuple(
            p for p in (_resolve_path(base, item) for item in raw["checkpoints"]) if p is not None
        )
    else:
        prompt_rel = raw.get("prompt", "prompt.md")
        p = _resolve_path(base, prompt_rel)
        prompts = (p,) if p is not None else ()
    if not prompts or any(not p.is_file() for p in prompts):
        raise ValueError(f"Eval {eval_file} references missing prompt file(s): {prompts}")

    holdout_raw = raw.get("holdout_dir")
    if holdout_raw is None and (base / "holdout").is_dir():
        holdout_dir: Path | None = (base / "holdout").resolve()
    else:
        holdout_dir = _resolve_path(base, holdout_raw)

    base_cfg_raw = raw.get("base_config")
    base_config = (
        load_config(
            {"name": f"{raw.get('id') or base.name}:base", **base_cfg_raw}
            if isinstance(base_cfg_raw, dict) and "name" not in base_cfg_raw
            else base_cfg_raw,
            base,
        )
        if base_cfg_raw is not None
        else None
    )

    scale = str(raw.get("scale", "unit"))
    if scale not in {"unit", "unbounded"}:
        raise ValueError(
            f"Eval {eval_file} has unsupported scale: {scale!r} (use 'unit' or 'unbounded')"
        )

    return Eval(
        id=str(raw.get("id") or base.name),
        root=base,
        tier=str(raw.get("tier", "medium")),
        task=str(raw.get("task", "implement")),
        judge=str(raw.get("judge", "eval-judge")),
        prompts=prompts,
        base_commit=raw.get("base_commit"),
        reference_commit=raw.get("reference_commit"),
        holdout_dir=holdout_dir,
        probe_cmd=raw.get("probe_cmd"),
        cache_paths=tuple(raw.get("cache_paths") or ()),
        symlink_paths=tuple(raw.get("symlink_paths") or ()),
        setup_cmd=raw.get("setup_cmd"),
        base_config=base_config,
        scale=scale,
    )


def discover_evals(paths: list[Path]) -> list[Eval]:
    found: list[Eval] = []
    seen: set[str] = set()
    for path in paths:
        resolved = path.resolve()
        if resolved.is_file():
            candidates = [resolved]
        elif (resolved / "eval.yaml").is_file():
            candidates = [resolved / "eval.yaml"]
        else:
            candidates = sorted(resolved.glob("*/eval.yaml"))
        for eval_file in candidates:
            ev = load_eval(eval_file)
            if ev.id in seen:
                raise ValueError(f"Duplicate eval id: {ev.id}")
            seen.add(ev.id)
            found.append(ev)
    return found


def load_config(raw_or_path: dict[str, Any] | str | Path, base: Path) -> Config:
    if isinstance(raw_or_path, (str, Path)):
        cfg_path = _resolve_path(base, str(raw_or_path))
        if cfg_path is None or not cfg_path.is_file():
            raise FileNotFoundError(f"Config file not found: {raw_or_path}")
        raw = yaml.safe_load(cfg_path.read_text()) or {}
        cfg_root = cfg_path.parent
        default_name = cfg_path.stem
    else:
        raw = raw_or_path
        cfg_root = base
        default_name = ""

    name = str(raw.get("name") or default_name)
    if not name:
        raise ValueError("Config requires a 'name'")
    harness = raw.get("harness")
    if harness is not None and harness not in {"claude", "codex"}:
        raise ValueError(f"Config {name!r} has unsupported harness: {harness!r}")

    return Config(
        name=name,
        root=cfg_root,
        lf_bin=str(raw.get("lf_bin", "lf")),
        agent=raw.get("agent"),
        task_override=raw.get("task_override"),
        settings=dict(raw.get("settings") or {}),
        soul=raw.get("soul"),
        overlay_files=dict(raw.get("overlay_files") or {}),
        wave=raw.get("wave"),
        memory_file=raw.get("memory_file"),
        memory_entries=tuple(raw.get("memory_entries") or ()),
        timeout_seconds=int(raw.get("timeout_seconds", 600)),
        harness=harness,
        model=raw.get("model"),
        max_turns=int(raw.get("max_turns", 25)),
    )


def load_experiment(path: Path) -> Experiment:
    exp_path = path.resolve()
    base = exp_path.parent
    raw = yaml.safe_load(exp_path.read_text()) or {}

    eval_paths = [_resolve_path(base, str(e)) for e in (raw.get("evals") or [])]
    evals = discover_evals([p for p in eval_paths if p is not None])
    if not evals:
        raise ValueError(f"Experiment {exp_path} resolved zero evals")

    configs = [load_config(c, base) for c in (raw.get("configs") or [])]
    if not configs:
        raise ValueError(f"Experiment {exp_path} requires at least one config")

    base_cfg_raw = raw.get("base_config")
    base_config = (
        load_config(
            {"name": f"{raw.get('name') or exp_path.stem}:base", **base_cfg_raw}
            if isinstance(base_cfg_raw, dict) and "name" not in base_cfg_raw
            else base_cfg_raw,
            base,
        )
        if base_cfg_raw is not None
        else None
    )

    win = raw.get("win_rule") or {}
    return Experiment(
        name=str(raw.get("name") or exp_path.stem),
        root=base,
        evals=tuple(evals),
        configs=tuple(configs),
        base_config=base_config,
        replicates=int(raw.get("replicates", 3)),
        judge_agent=raw.get("judge_agent"),
        judge_lf_bin=str(raw.get("judge_lf_bin", "lf")),
        win_rule=WinRule(
            baseline=win.get("baseline"),
            min_median_delta=float(win.get("min_median_delta", 0.02)),
            max_eval_regression=float(win.get("max_eval_regression", 0.01)),
            max_cost_ratio=float(win["max_cost_ratio"])
            if win.get("max_cost_ratio") is not None
            else None,
        ),
    )


# ── Isolation, Git, Config Application & Memory ─────────────────────────────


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


def _deep_set_dotted(target: dict[str, Any], dotted_key: str, value: Any) -> None:
    parts = dotted_key.split(".")
    cur = target
    for key in parts[:-1]:
        existing = cur.get(key)
        if not isinstance(existing, dict):
            existing = {}
            cur[key] = existing
        cur = existing
    cur[parts[-1]] = value


def apply_config_to_repo(config: Config, repo: Path) -> list[str]:
    """Install a Config's settings, SOUL.md, and overlay files into a repository."""
    touched: list[str] = []

    if config.settings:
        cfg_rel = ".lf/config.yaml"
        cfg_path = repo / cfg_rel
        cfg_path.parent.mkdir(parents=True, exist_ok=True)
        existing = yaml.safe_load(cfg_path.read_text()) if cfg_path.is_file() else {}
        if not isinstance(existing, dict):
            existing = {}
        for key, value in config.settings.items():
            _deep_set_dotted(existing, key, value)
        cfg_path.write_text(yaml.safe_dump(existing, sort_keys=False))
        touched.append(cfg_rel)

    if config.soul is not None:
        soul_rel = ".lf/SOUL.md"
        soul_path = repo / soul_rel
        soul_path.parent.mkdir(parents=True, exist_ok=True)
        soul_path.write_text(_read_path_or_inline(config.root, config.soul))
        touched.append(soul_rel)

    for rel, source_or_text in config.overlay_files.items():
        dst = repo / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(_read_path_or_inline(config.root, source_or_text))
        touched.append(rel)

    return touched


def load_memory_bodies(config: Config) -> list[str]:
    """Resolve active memory entry bodies from config.memory_file and config.memory_entries."""
    bodies: list[str] = []
    if config.memory_file:
        path = _resolve_path(config.root, config.memory_file)
        if path is None or not path.is_file():
            raise FileNotFoundError(
                f"Config {config.name!r} memory_file not found: {config.memory_file}"
            )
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
                    if config.wave:
                        owner = entry.get("owner") or {}
                        kind = owner.get("kind") if isinstance(owner, dict) else None
                        owner_name = entry.get("owner_name")
                        if kind == "wave" and owner_name != config.wave:
                            continue
                        if kind == "task":
                            continue
                    bodies.append(body)
    bodies.extend(b for b in config.memory_entries if b.strip())
    return bodies


def _seed_lf_memory(
    checkout: Path,
    lf_home: Path,
    config: Config,
    bodies: list[str],
) -> tuple[int, int]:
    if config.harness is not None or (not bodies and not config.wave):
        return 0, 0
    lf_path = shutil.which(config.lf_bin) or config.lf_bin
    env = _clean_env({"LF_HOME": str(lf_home)})
    if config.wave:
        subprocess.run(
            [lf_path, "wave", "create", config.wave],
            cwd=checkout,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
        )
    if not bodies:
        return 0, 0
    scope = ["--wave", config.wave] if config.wave else ["--repository"]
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


def _clone_at_ref(repo: Path, checkout: Path, ref: str) -> None:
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


def _attach_caches(repo: Path, checkout: Path, ev: Eval) -> None:
    for rel in ev.cache_paths:
        src = repo / rel
        dst = checkout / rel
        if src.exists() and not dst.exists():
            dst.parent.mkdir(parents=True, exist_ok=True)
            cp = subprocess.run(["cp", "-cR", str(src), str(dst)], capture_output=True)
            if cp.returncode != 0:
                shutil.copytree(src, dst)
    for rel in ev.symlink_paths:
        src = repo / rel
        dst = checkout / rel
        if src.exists() and not dst.exists():
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.symlink_to(src.resolve())


def _stage_sandbox(
    repo: Path,
    ev: Eval,
    config: Config,
    run_dir: Path,
) -> tuple[Path, Path, str]:
    if run_dir.exists():
        shutil.rmtree(run_dir)
    run_dir.mkdir(parents=True)
    checkout = run_dir / "repo"
    lf_home = run_dir / "lf_home"
    lf_home.mkdir()

    ref = ev.base_commit or "HEAD"
    _clone_at_ref(repo, checkout, ref)

    # Apply the Config's overlays (SOUL.md, skills/graphs, settings) onto the historical checkout
    # and commit them as the clean baseline so they don't appear in the agent's diff.
    overlaid = apply_config_to_repo(config, checkout)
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
            "--allow-empty",
            "--message",
            "eval config overlay",
        )

    start_sha = _git(checkout, "rev-parse", "HEAD").strip()
    _attach_caches(repo, checkout, ev)

    real_accounts = Path.home() / ".lf" / "accounts"
    if real_accounts.exists():
        (lf_home / "accounts").symlink_to(real_accounts)

    if ev.setup_cmd:
        subprocess.run(
            ev.setup_cmd,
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


# ── Structural & Slop Metrics ────────────────────────────────────────────────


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


# ── Telemetry & Transcript Leak Audit ────────────────────────────────────────


def _audit_lf_home(lf_home: Path) -> dict[str, Any]:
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
    transcript_path: Path, checkout: Path, harness: str | None, lf_home: Path | None = None
) -> dict[str, Any]:
    if harness is None and lf_home is not None:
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

        if harness == "claude":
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
        elif harness == "codex":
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

    return {
        "leaks": sorted(set(leaks)),
        "md_files_opened": sorted(p for p in opened if p.endswith(".md")),
        "cost_usd": cost_usd,
        "num_turns": num_turns,
        "cache_creation_input_tokens": cache_create,
        "cache_read_input_tokens": cache_read,
        "output_tokens": output_tokens,
    }


# ── Holdout Probes & Zero-LLM Eval Validation ────────────────────────────────


def _clamp_unit(value: float) -> float:
    return round(max(0.0, min(1.0, float(value))), 4)


def _clamp_nonneg(value: float) -> float:
    return round(max(0.0, float(value)), 4)


def _normalize_probe_result(
    parsed: dict[str, Any], *, scale: str = "unit"
) -> dict[str, Any]:
    raw_score = float(parsed.get("score", 0.0))
    raw_max = parsed.get("max")
    if scale == "unit":
        if raw_max is not None and float(raw_max) > 0:
            norm = _clamp_unit(raw_score / float(raw_max))
        else:
            norm = _clamp_unit(raw_score)
    else:
        norm = _clamp_nonneg(raw_score)
    out = dict(parsed)
    out["score"] = norm
    out.pop("max", None)
    return out


def _run_holdout_probe(
    ev: Eval, checkout: Path, checkpoint: int | None = None
) -> dict[str, Any]:
    if not ev.probe_cmd:
        return {"score": None, "checks": {}}
    with tempfile.TemporaryDirectory(prefix="lf-eval-holdout-") as tmp:
        holdout_copy = Path(tmp) / "holdout"
        if ev.holdout_dir and ev.holdout_dir.is_dir():
            shutil.copytree(ev.holdout_dir, holdout_copy)
        else:
            holdout_copy.mkdir()
        cp_val = checkpoint if checkpoint is not None else len(ev.prompts)
        rendered = ev.probe_cmd.format(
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
            return {"score": 0.0, "checks": {"error": "probe_timeout"}}
        stdout = proc.stdout.strip()
        match = re.search(r"\{.*\}\s*$", stdout, re.S)
        if match:
            try:
                parsed = json.loads(match.group(0))
                if isinstance(parsed, dict) and "score" in parsed:
                    return _normalize_probe_result(parsed, scale=ev.scale)
            except json.JSONDecodeError:
                pass
        return {
            "score": 1.0 if proc.returncode == 0 else 0.0,
            "checks": {
                "exit_code": proc.returncode,
                "stdout_tail": stdout[-500:],
                "stderr_tail": proc.stderr.strip()[-500:],
            },
        }


def validate_eval(ev: Eval, repo: Path) -> dict[str, Any]:
    """Verify holdout fails (< 1.0) at base_commit and passes (1.0) at reference_commit."""
    if not ev.probe_cmd:
        return {"id": ev.id, "valid": True, "skipped": "no probe_cmd (judge-only eval)"}
    if not ev.base_commit or not ev.reference_commit:
        return {
            "id": ev.id,
            "valid": False,
            "error": "validate requires both base_commit and reference_commit",
        }

    with tempfile.TemporaryDirectory(prefix=f"lf-eval-validate-{ev.id}-") as tmp:
        tmp_root = Path(tmp)
        base_checkout = tmp_root / "base"
        _clone_at_ref(repo, base_checkout, ev.base_commit)
        _attach_caches(repo, base_checkout, ev)
        base_probe = _run_holdout_probe(ev, base_checkout)

        ref_checkout = tmp_root / "reference"
        _clone_at_ref(repo, ref_checkout, ev.reference_commit)
        _attach_caches(repo, ref_checkout, ev)
        ref_probe = _run_holdout_probe(ev, ref_checkout)

    base_score = float(base_probe["score"] or 0.0)
    ref_score = float(ref_probe["score"] or 0.0)
    if ev.scale == "unit":
        base_failed = base_score < 1.0
        ref_passed = ref_score >= 1.0
    else:
        base_failed = True
        ref_passed = ref_score > base_score
    base_checks = base_probe.get("checks") or {}
    base_built = base_checks.get("compiled", True) and base_checks.get("baseline_ok", True)
    valid = bool(base_failed and ref_passed and base_built)

    return {
        "id": ev.id,
        "valid": valid,
        "base_commit": ev.base_commit,
        "reference_commit": ev.reference_commit,
        "base_probe": base_probe,
        "reference_probe": ref_probe,
    }


# ── Task Execution ───────────────────────────────────────────────────────────


def _run_checkpoint(
    ev: Eval,
    config: Config,
    prompt_text: str,
    checkout: Path,
    lf_home: Path,
    run_dir: Path,
    cp_index: int,
    memory_bodies: list[str] | None = None,
) -> tuple[int | str, float, Path]:
    transcript = run_dir / f"transcript_cp{cp_index}.jsonl"
    stderr_log = run_dir / f"stderr_cp{cp_index}.log"
    env = _clean_env()

    if config.harness == "claude":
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
            str(config.max_turns),
        ]
        if config.model:
            cmd.extend(["--model", config.model])
        if memory_bodies:
            label = f"Wave {config.wave}" if config.wave else "Repository"
            parts = [
                f"<!-- work_memory ({label} #{idx}) -->\n{body}"
                for idx, body in enumerate(memory_bodies, start=1)
            ]
            append_path = run_dir / f"append_cp{cp_index}.md"
            append_path.write_text("\n\n".join(parts))
            cmd.extend(["--append-system-prompt-file", str(append_path)])
    elif config.harness == "codex":
        cmd = [
            "codex",
            "exec",
            "--ephemeral",
            "--json",
            "--dangerously-bypass-approvals-and-sandbox",
            prompt_text,
        ]
        if config.model:
            cmd.extend(["--model", config.model])
    else:
        env["LF_HOME"] = str(lf_home)
        lf_path = shutil.which(config.lf_bin) or config.lf_bin
        cmd = [lf_path, "-b"]
        if config.wave:
            cmd.extend(["--wave", config.wave])
        if config.agent:
            cmd.extend(["-a", config.agent])
        for key, value in config.settings.items():
            encoded = value if isinstance(value, str) else yaml.safe_dump(value).strip()
            cmd.extend(["--setting", f"{key}={encoded}"])
        task_spec = config.task_override or ev.task
        if task_spec.startswith("graph:"):
            cmd.extend(["graph", task_spec.removeprefix("graph:"), prompt_text])
        else:
            cmd.extend(["skill", task_spec, prompt_text])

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
                timeout=config.timeout_seconds,
            )
        exit_code: int | str = proc.returncode
    except subprocess.TimeoutExpired:
        exit_code = "timeout"
    return exit_code, round(time.monotonic() - started, 2), transcript


def run_replicate(
    experiment: Experiment,
    repo: Path,
    ev: Eval,
    config: Config,
    rep: int,
    out_root: Path,
) -> dict[str, Any]:
    effective = merge_configs(ev.base_config, experiment.base_config, config, name=config.name)
    run_dir = out_root / ev.id / f"{config.name}_r{rep}"
    checkout, lf_home, start_sha = _stage_sandbox(repo, ev, effective, run_dir)
    memory_bodies = load_memory_bodies(effective)
    if effective.harness is None:
        mem_count, mem_bytes = _seed_lf_memory(checkout, lf_home, effective, memory_bodies)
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

    for idx, prompt_path in enumerate(ev.prompts, start=1):
        prompt_text = prompt_path.read_text()
        exit_code, elapsed, transcript = _run_checkpoint(
            ev, effective, prompt_text, checkout, lf_home, run_dir, idx, memory_bodies=memory_bodies
        )
        total_wall += elapsed
        final_exit = exit_code
        audit = audit_transcript(transcript, checkout, effective.harness, lf_home=lf_home)
        all_leaks.extend(audit["leaks"])
        all_md_opened.update(audit["md_files_opened"])
        if audit["cost_usd"] is not None:
            total_cost += audit["cost_usd"]
            has_cost = True
        cp_diff = capture_clean_diff(checkout, start_sha, ev.cache_paths + ev.symlink_paths)
        cp_slop = compute_slop_metrics(checkout, start_sha, cp_diff)
        cp_probe = _run_holdout_probe(ev, checkout, checkpoint=idx) if len(ev.prompts) > 1 else None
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
        if idx < len(ev.prompts):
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

    diff_text = capture_clean_diff(checkout, start_sha, ev.cache_paths + ev.symlink_paths)
    (run_dir / "diff.patch").write_text(diff_text)
    slop = compute_slop_metrics(checkout, start_sha, diff_text)
    probes = _run_holdout_probe(ev, checkout)

    result = {
        "experiment": experiment.name,
        "eval": ev.id,
        "tier": ev.tier,
        "task": effective.task_override or ev.task,
        "judge": ev.judge,
        "config": config.name,
        "wave": effective.wave,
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
    probe_str = f"{probes['score']:.3f}" if probes["score"] is not None else "n/a"
    print(
        f"[{ev.id}][{config.name} r{rep}] exit={final_exit} time={total_wall:.1f}s "
        f"probe={probe_str} net_loc={slop['net_lines']:+d} cost={cost_str}",
        flush=True,
    )
    return result


# ── Blinded Judge Skill & Win Rule ───────────────────────────────────────────


def sanitize_diff(diff_text: str, config_names: tuple[str, ...]) -> str:
    cleaned = re.sub(r"\b[0-9a-f]{7,40}\b", "<HASH>", diff_text)
    for name in config_names:
        if len(name) >= 4:
            cleaned = re.sub(re.escape(name), "<REDACTED>", cleaned, flags=re.I)
    return cleaned


def _parse_judge_json(raw: str, cand_id: str) -> dict[str, Any]:
    match = re.search(r"\{.*\}", raw, re.S)
    if not match:
        return {"candidate": cand_id, "error": raw[:300], "score": 0.0}
    try:
        parsed = json.loads(match.group(0))
    except json.JSONDecodeError as err:
        return {"candidate": cand_id, "error": f"{err}: {raw[:200]}", "score": 0.0}
    axes = ("ownership", "failure_bounds", "load_and_deletion")
    if all(k in parsed for k in axes):
        vals = [_clamp_unit(float(parsed[k])) for k in axes]
        for k, v in zip(axes, vals, strict=True):
            parsed[k] = v
        parsed["score"] = _clamp_unit(sum(vals) / len(vals))
    else:
        parsed["score"] = _clamp_unit(float(parsed.get("score", 0.0)))
    parsed["candidate"] = cand_id
    return parsed


def _run_judge_skill(
    cand_id: str,
    ev: Eval,
    diff_text: str,
    transcript_tail: str,
    probes: dict[str, Any],
    slop: dict[str, Any],
    experiment: Experiment,
) -> dict[str, Any]:
    """Run the eval's Judge Skill via `lf -b` in a clean disposable workspace."""
    task_prompt = "\n\n---\n\n".join(p.read_text() for p in ev.prompts)
    config_names = tuple(c.name for c in experiment.configs)
    sanitized_diff = sanitize_diff(diff_text, config_names)[:28000]
    sanitized_out = sanitize_diff(transcript_tail, config_names)[-12000:]

    packet = [
        f"Candidate: `{cand_id}`",
        f"## Task brief\n{task_prompt}",
        f"## Holdout probe results\n```json\n{json.dumps(probes, indent=2)}\n```",
        f"## Structural metrics\n```json\n{json.dumps(slop, indent=2)}\n```",
    ]
    if sanitized_diff.strip():
        packet.append(f"## Anonymized diff\n```diff\n{sanitized_diff}\n```")
    if not sanitized_diff.strip() and sanitized_out.strip():
        packet.append(f"## Anonymized output\n{sanitized_out}")
    message = "\n\n".join(packet)

    with tempfile.TemporaryDirectory(prefix="lf-eval-judge-") as td:
        td_path = Path(td)
        judge_home = td_path / "lf_home"
        judge_home.mkdir()
        real_accounts = Path.home() / ".lf" / "accounts"
        if real_accounts.exists():
            (judge_home / "accounts").symlink_to(real_accounts)

        judge_skill = ev.judge
        local_judge = _resolve_path(ev.root, ev.judge)
        if local_judge is not None and local_judge.is_file():
            skill_name = local_judge.stem
            dst = td_path / ".lf" / "skills" / f"{skill_name}.md"
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_text(local_judge.read_text())
            judge_skill = skill_name

        lf_path = shutil.which(experiment.judge_lf_bin) or experiment.judge_lf_bin
        cmd = [lf_path, "-b"]
        if experiment.judge_agent:
            cmd.extend(["-a", experiment.judge_agent])
        cmd.extend(["skill", judge_skill, message])

        proc = subprocess.run(
            cmd,
            cwd=td_path,
            env=_clean_env({"LF_HOME": str(judge_home)}),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=240,
        )
        raw = proc.stdout.strip() or proc.stderr.strip()
        return _parse_judge_json(raw, cand_id)


def evaluate_win_rule(
    summary: dict[str, Any], rule: WinRule, config_order: list[str]
) -> dict[str, Any]:
    """Compare candidate configs against baseline and pick the winner (higher is always better)."""
    if not config_order:
        return {"baseline": None, "winner": None, "comparisons": []}
    baseline = rule.baseline if rule.baseline in config_order else config_order[0]
    base_stats = summary["by_config"][baseline]
    base_med = base_stats["median_score"]
    base_cost = base_stats.get("total_cost_usd")

    comparisons = []
    winner = baseline
    winner_med = base_med

    for cfg in config_order:
        if cfg == baseline:
            continue
        cfg_stats = summary["by_config"][cfg]
        cfg_med = cfg_stats["median_score"]
        delta = round(cfg_med - base_med, 4)
        worst_reg = 0.0
        for key, row in summary["by_eval_config"].items():
            eval_id, cfg_name = key.split(":", 1)
            if cfg_name != cfg:
                continue
            base_row = summary["by_eval_config"].get(f"{eval_id}:{baseline}")
            if base_row:
                worst_reg = max(worst_reg, base_row["median_score"] - row["median_score"])

        cost_ok = True
        cfg_cost = cfg_stats.get("total_cost_usd")
        if (
            rule.max_cost_ratio is not None
            and base_cost
            and cfg_cost is not None
            and base_cost > 0
        ):
            cost_ok = (cfg_cost / base_cost) <= rule.max_cost_ratio

        passes = (
            delta >= rule.min_median_delta
            and worst_reg <= rule.max_eval_regression
            and cost_ok
        )
        comparisons.append(
            {
                "config": cfg,
                "vs_baseline": baseline,
                "median_delta": delta,
                "worst_eval_regression": round(worst_reg, 4),
                "cost_ok": cost_ok,
                "wins": passes,
            }
        )
        if passes and cfg_med > winner_med:
            winner = cfg
            winner_med = cfg_med

    return {"baseline": baseline, "winner": winner, "comparisons": comparisons}


def grade_and_report(experiment: Experiment, out_root: Path, workers: int = 3) -> dict[str, Any]:
    eval_map = {e.id: e for e in experiment.evals}
    records: list[tuple[Eval, dict[str, Any], str, str]] = []
    for res_path in sorted(out_root.glob("*/*/result.json")):
        meta = json.loads(res_path.read_text())
        eval_id = meta.get("eval")
        ev = eval_map.get(eval_id)
        if ev is None:
            continue
        diff_path = res_path.parent / "diff.patch"
        diff = diff_path.read_text() if diff_path.is_file() else ""
        transcripts = sorted(res_path.parent.glob("transcript_cp*.jsonl"))
        tail = transcripts[-1].read_text(errors="replace")[-12000:] if transcripts else ""
        records.append((ev, meta, diff, tail))

    rng = random.Random(20261204)
    order = list(range(len(records)))
    rng.shuffle(order)

    blind_key: dict[str, dict[str, Any]] = {}
    judge_jobs = []
    for idx, rec_idx in enumerate(order, start=1):
        ev, meta, diff, tail = records[rec_idx]
        cand_id = f"cand_{idx:02d}"
        blind_key[cand_id] = {"eval": ev.id, "config": meta["config"], "rep": meta["rep"]}
        judge_jobs.append((cand_id, ev, diff, tail, meta["probes"], meta["slop"]))

    (out_root / "blind_key.json").write_text(json.dumps(blind_key, indent=2) + "\n")
    judge_scores: dict[str, dict[str, Any]] = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        futs = {
            pool.submit(_run_judge_skill, cid, e, d, t, p, s, experiment): cid
            for cid, e, d, t, p, s in judge_jobs
        }
        for fut in concurrent.futures.as_completed(futs):
            cid = futs[fut]
            res = fut.result()
            judge_scores[cid] = res
            print(
                f"  [{cid}] judge={res.get('score', 0.0):.3f} {res.get('notes', '')[:85]}",
                flush=True,
            )

    rows = []
    for cid, info in sorted(blind_key.items()):
        rdir = out_root / info["eval"] / f"{info['config']}_r{info['rep']}"
        meta = json.loads((rdir / "result.json").read_text())
        j = judge_scores[cid]
        j_score = _clamp_unit(float(j.get("score", 0.0)))
        p_score = meta["probes"].get("score")
        ev_obj = eval_map[info["eval"]]
        if ev_obj.scale == "unbounded" and p_score is not None:
            combined = _clamp_nonneg(float(p_score))
        elif p_score is not None:
            combined = _clamp_unit(0.7 * float(p_score) + 0.3 * j_score)
        else:
            combined = j_score
        rows.append({**meta, "candidate": cid, "judge": j, "score": combined})

    config_names = [c.name for c in experiment.configs if any(r["config"] == c.name for r in rows)]
    by_config: dict[str, Any] = {}
    by_eval_config: dict[str, Any] = {}
    for cfg_name in config_names:
        c_rows = [r for r in rows if r["config"] == cfg_name]
        costs = [r["cost_usd"] for r in c_rows if r["cost_usd"] is not None]
        probe_vals = [
            float(r["probes"]["score"]) for r in c_rows if r["probes"]["score"] is not None
        ]
        by_config[cfg_name] = {
            "n": len(c_rows),
            "median_score": round(statistics.median([r["score"] for r in c_rows]), 4),
            "mean_score": round(statistics.mean([r["score"] for r in c_rows]), 4),
            "median_probe": round(statistics.median(probe_vals), 4) if probe_vals else None,
            "median_judge": round(statistics.median([r["judge"]["score"] for r in c_rows]), 4),
            "median_net_loc": statistics.median([r["slop"]["net_lines"] for r in c_rows]),
            "median_seconds": round(statistics.median([r["wall_seconds"] for r in c_rows]), 1),
            "total_cost_usd": round(sum(costs), 3) if costs else None,
            "leaks": sum(len(r["leaks"]) for r in c_rows),
        }
        for ev in experiment.evals:
            ec_rows = [r for r in c_rows if r["eval"] == ev.id]
            if ec_rows:
                by_eval_config[f"{ev.id}:{cfg_name}"] = {
                    "scores": [r["score"] for r in ec_rows],
                    "probes": [r["probes"]["score"] for r in ec_rows],
                    "judges": [r["judge"]["score"] for r in ec_rows],
                    "median_score": round(statistics.median([r["score"] for r in ec_rows]), 4),
                }

    summary = {"by_config": by_config, "by_eval_config": by_eval_config}
    outcome = evaluate_win_rule(summary, experiment.win_rule, config_names)
    report = {
        "experiment": experiment.name,
        "summary": summary,
        "outcome": outcome,
        "replicates": rows,
    }
    (out_root / "scorecard.json").write_text(json.dumps(report, indent=2) + "\n")
    return report


def format_markdown_report(report: dict[str, Any]) -> str:
    header = (
        "| Config | n | Median Score | Probe | Judge | Median Net LOC "
        "| Median Time | Total Cost | Leaks |"
    )
    lines = [
        f"# Experiment Scorecard: {report['experiment']}",
        "",
        header,
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for cfg, stats in report["summary"]["by_config"].items():
        cost = f"${stats['total_cost_usd']:.3f}" if stats["total_cost_usd"] is not None else "n/a"
        probe = f"{stats['median_probe']:.3f}" if stats.get("median_probe") is not None else "n/a"
        row = (
            f"| `{cfg}` | {stats['n']} | **{stats['median_score']:.3f}** | {probe} | "
            f"{stats['median_judge']:.3f} | {stats['median_net_loc']:+g} | "
            f"{stats['median_seconds']}s | {cost} | {stats['leaks']} |"
        )
        lines.append(row)
    outcome = report.get("outcome") or {}
    winner = outcome.get("winner")
    baseline = outcome.get("baseline")
    lines.extend(["", f"**Winner:** `{winner}` (baseline `{baseline}`)"])
    for comp in outcome.get("comparisons") or []:
        status = "WIN" if comp["wins"] else "KEEP BASELINE"
        lines.append(
            f"- `{comp['config']}` vs `{comp['vs_baseline']}`: delta={comp['median_delta']:+.3f}, "
            f"worst_regression={comp['worst_eval_regression']:.3f} → **{status}**"
        )
    return "\n".join(lines) + "\n"


def apply_winning_config(
    experiment: Experiment,
    scorecard_path: Path,
    repo: Path,
    *,
    commit: bool = False,
    publish: bool = False,
    lf_bin: str = "lf",
) -> dict[str, Any]:
    """Install the winning Config into repo, and optionally commit + publish a PR."""
    report = json.loads(scorecard_path.read_text())
    outcome = report.get("outcome") or {}
    winner_name = outcome.get("winner")
    baseline_name = outcome.get("baseline")
    if not winner_name or winner_name == baseline_name:
        return {
            "applied": False,
            "winner": winner_name,
            "baseline": baseline_name,
            "reason": "no candidate beat baseline under win_rule",
        }

    cfg_map = {c.name: c for c in experiment.configs}
    winner = cfg_map.get(winner_name)
    if winner is None:
        raise ValueError(f"Winning config {winner_name!r} not found in experiment")

    touched = apply_config_to_repo(winner, repo)
    if not touched:
        return {
            "applied": False,
            "winner": winner_name,
            "baseline": baseline_name,
            "reason": "winning config has no repo-installable settings, soul, or overlay files",
        }

    summary_md = format_markdown_report(report)
    title = f"Adopt winning Loopflow config `{winner.name}` from experiment `{experiment.name}`"
    result: dict[str, Any] = {
        "applied": True,
        "winner": winner_name,
        "baseline": baseline_name,
        "touched_files": touched,
    }

    if commit or publish:
        _git(repo, "add", "--", *touched)
        _git(repo, "commit", "-m", f"{title}\n\n{summary_md}")
        result["commit"] = _git(repo, "rev-parse", "HEAD").strip()

    if publish:
        lf_path = shutil.which(lf_bin) or lf_bin
        proc = subprocess.run(
            [lf_path, "publish", "--title", title, "--body", summary_md],
            cwd=repo,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            check=True,
        )
        result["publish_output"] = proc.stdout.strip()

    return result


# ── Reprobe & CLI ────────────────────────────────────────────────────────────


def reprobe_existing(
    experiment: Experiment,
    out_root: Path,
    eval_filter: list[str] | None = None,
    workers: int = 1,
) -> None:
    eval_map = {e.id: e for e in experiment.evals}
    cfg_map = {c.name: c for c in experiment.configs}
    jobs: list[tuple[Eval, Config, int, Path]] = []
    for eval_dir in sorted(out_root.iterdir()):
        if not eval_dir.is_dir() or eval_dir.name not in eval_map:
            continue
        if eval_filter and eval_dir.name not in eval_filter:
            continue
        ev = eval_map[eval_dir.name]
        for run_dir in sorted(eval_dir.iterdir()):
            if not run_dir.is_dir() or not (run_dir / "repo").is_dir():
                continue
            m = re.match(r"^(.+)_r(\d+)$", run_dir.name)
            if not m or m.group(1) not in cfg_map:
                continue
            jobs.append((ev, cfg_map[m.group(1)], int(m.group(2)), run_dir))

    def _one(job: tuple[Eval, Config, int, Path]) -> None:
        ev, cfg, rep, run_dir = job
        checkout = run_dir / "repo"
        lf_home = run_dir / "lf_home"
        prior = (
            json.loads((run_dir / "result.json").read_text())
            if (run_dir / "result.json").is_file()
            else {}
        )
        start_sha = prior.get("start_sha") or _git(checkout, "rev-parse", "HEAD").strip()
        diff_text = capture_clean_diff(checkout, start_sha, ev.cache_paths + ev.symlink_paths)
        (run_dir / "diff.patch").write_text(diff_text)
        slop = compute_slop_metrics(checkout, start_sha, diff_text)
        transcripts = sorted(run_dir.glob("transcript_cp*.jsonl"))
        all_leaks: list[str] = []
        all_md: set[str] = set()
        total_cost = 0.0
        has_cost = False
        for tp in transcripts:
            audit = audit_transcript(tp, checkout, cfg.harness, lf_home=lf_home)
            all_leaks.extend(audit["leaks"])
            all_md.update(audit["md_files_opened"])
            if audit["cost_usd"] is not None:
                total_cost += audit["cost_usd"]
                has_cost = True
        probes = _run_holdout_probe(ev, checkout)
        result = {
            **prior,
            "experiment": experiment.name,
            "eval": ev.id,
            "config": cfg.name,
            "rep": rep,
            "start_sha": start_sha,
            "cost_usd": round(total_cost, 4) if has_cost else prior.get("cost_usd"),
            "leaks": sorted(set(all_leaks)),
            "md_files_opened": sorted(all_md),
            "slop": slop,
            "probes": probes,
        }
        (run_dir / "result.json").write_text(json.dumps(result, indent=2) + "\n")
        probe_str = f"{probes['score']:.3f}" if probes["score"] is not None else "n/a"
        print(
            f"[reprobe][{ev.id}][{cfg.name} r{rep}] probe={probe_str} "
            f"net_loc={slop['net_lines']:+d}",
            flush=True,
        )

    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        for fut in [pool.submit(_one, j) for j in jobs]:
            fut.result()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_val = sub.add_parser(
        "validate", help="Verify evals fail at base_commit and pass at reference_commit"
    )
    p_val.add_argument("--evals", type=Path, nargs="*", help="Eval file(s) or directory")
    p_val.add_argument("--experiment", type=Path, help="Validate every eval in an experiment")
    p_val.add_argument("--repo", type=Path, default=Path.cwd())

    p_list = sub.add_parser("list", help="Inspect evals, configs, and win rule (zero spend)")
    p_list.add_argument("--experiment", type=Path, required=True)

    p_run = sub.add_parser("run", help="Run isolated replicates across evals and configs")
    p_run.add_argument("--experiment", type=Path, required=True)
    p_run.add_argument("--repo", type=Path, default=Path.cwd())
    p_run.add_argument("--out", type=Path, required=True)
    p_run.add_argument("--evals", nargs="*", help="Filter to specific eval IDs")
    p_run.add_argument("--configs", nargs="*", help="Filter to specific config names")
    p_run.add_argument("--replicates", type=int, help="Override replicate count")
    p_run.add_argument("--workers", type=int, default=3)

    p_reprobe = sub.add_parser("reprobe", help="Re-run holdout probes on completed sandboxes")
    p_reprobe.add_argument("--experiment", type=Path, required=True)
    p_reprobe.add_argument("--out", type=Path, required=True)
    p_reprobe.add_argument("--evals", nargs="*")
    p_reprobe.add_argument("--workers", type=int, default=1)

    p_grade = sub.add_parser("grade", help="Run each eval's judge skill on anonymized outputs")
    p_grade.add_argument("--experiment", type=Path, required=True)
    p_grade.add_argument("--out", type=Path, required=True)
    p_grade.add_argument("--workers", type=int, default=3)

    p_rep = sub.add_parser("report", help="Render Markdown scorecard from scorecard.json")
    p_rep.add_argument("--out", type=Path, required=True)

    p_apply = sub.add_parser(
        "apply", help="Install the winning config into --repo and optionally commit/publish a PR"
    )
    p_apply.add_argument("--experiment", type=Path, required=True)
    p_apply.add_argument("--out", type=Path, required=True)
    p_apply.add_argument("--repo", type=Path, default=Path.cwd())
    p_apply.add_argument("--commit", action="store_true", help="Commit the installed config")
    p_apply.add_argument("--publish", action="store_true", help="Commit and run `lf publish`")
    p_apply.add_argument("--lf", default="lf")

    args = parser.parse_args()

    if args.cmd == "report":
        report = json.loads((args.out / "scorecard.json").read_text())
        print(format_markdown_report(report))
        return 0

    if args.cmd == "validate":
        if args.experiment:
            evals = list(load_experiment(args.experiment).evals)
        elif args.evals:
            evals = discover_evals(args.evals)
        else:
            evals = discover_evals([args.repo / ".lf" / "evals"])
        results = [validate_eval(ev, args.repo.resolve()) for ev in evals]
        print(json.dumps(results, indent=2))
        return 0 if all(r["valid"] for r in results) else 1

    experiment = load_experiment(args.experiment)

    if args.cmd == "list":
        print(
            json.dumps(
                {
                    "experiment": experiment.name,
                    "replicates": experiment.replicates,
                    "judge_agent": experiment.judge_agent,
                    "win_rule": experiment.win_rule.__dict__,
                    "evals": [
                        {
                            "id": e.id,
                            "tier": e.tier,
                            "task": e.task,
                            "judge": e.judge,
                            "base_commit": e.base_commit,
                            "reference_commit": e.reference_commit,
                            "checkpoints": len(e.prompts),
                        }
                        for e in experiment.evals
                    ],
                    "configs": [
                        {
                            "name": c.name,
                            "task_override": c.task_override,
                            "settings": c.settings,
                            "soul": bool(c.soul),
                            "overlay_files": sorted(c.overlay_files),
                        }
                        for c in experiment.configs
                    ],
                },
                indent=2,
            )
        )
        return 0

    if args.cmd == "run":
        evals = [e for e in experiment.evals if not args.evals or e.id in args.evals]
        configs = [c for c in experiment.configs if not args.configs or c.name in args.configs]
        reps = args.replicates or experiment.replicates
        args.out.mkdir(parents=True, exist_ok=True)
        jobs = [(e, c, r) for e in evals for c in configs for r in range(1, reps + 1)]
        print(f"Running {len(jobs)} isolated trials (workers={args.workers})...", flush=True)
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
            futs = [
                pool.submit(run_replicate, experiment, args.repo.resolve(), e, c, r, args.out)
                for e, c, r in jobs
            ]
            for fut in concurrent.futures.as_completed(futs):
                fut.result()
        return 0

    if args.cmd == "reprobe":
        reprobe_existing(experiment, args.out, eval_filter=args.evals, workers=args.workers)
        return 0

    if args.cmd == "apply":
        res = apply_winning_config(
            experiment,
            args.out / "scorecard.json",
            args.repo.resolve(),
            commit=args.commit,
            publish=args.publish,
            lf_bin=args.lf,
        )
        print(json.dumps(res, indent=2))
        return 0

    report = grade_and_report(experiment, args.out, workers=args.workers)
    print("\n" + format_markdown_report(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
