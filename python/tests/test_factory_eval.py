import json
import subprocess
from pathlib import Path

import pytest

from scripts.evals.factory_eval import (
    Arm,
    PruneRule,
    audit_transcript,
    capture_clean_diff,
    compute_slop_metrics,
    evaluate_prune_rule,
    format_markdown_report,
    load_memory_bodies,
    load_suite,
    sanitize_diff,
)


def _git(cwd: Path, *args: str) -> str:
    return subprocess.run(
        ["git", *args], cwd=cwd, check=True, capture_output=True, text=True
    ).stdout.strip()


def _init_repo(path: Path) -> str:
    path.mkdir(parents=True, exist_ok=True)
    _git(path, "init", "--initial-branch=main")
    _git(path, "config", "user.email", "eval@loopflow.invalid")
    _git(path, "config", "user.name", "Eval")
    (path / "app.py").write_text("def greet(name: str) -> str:\n    return f'hi {name}'\n")
    _git(path, "add", ".")
    _git(path, "commit", "-m", "init")
    return _git(path, "rev-parse", "HEAD")


def test_load_suite_supports_checkpoints_and_settings(tmp_path: Path) -> None:
    (tmp_path / "cp1.md").write_text("step 1")
    (tmp_path / "cp2.md").write_text("step 2")
    suite_file = tmp_path / "suite.yaml"
    suite_file.write_text(
        """
name: demo-suite
replicates: 2
judge:
  provider: codex
prune_rule:
  min_median_delta: 2.0
  baseline_arm: base
arms:
  - name: base
    mode: claude
    model: sonnet
  - name: graph-mixed
    mode: lf-graph
    graph: eval-build
    settings:
      skills.implement.agent: codex
      skills.compress.agent: claude:sonnet
tasks:
  - id: multi
    tier: large
    checkpoints: [cp1.md, cp2.md]
"""
    )
    suite = load_suite(suite_file)
    assert suite.name == "demo-suite"
    assert suite.replicates == 2
    assert len(suite.arms) == 2
    assert suite.arms[1].settings["skills.implement.agent"] == "codex"
    assert len(suite.tasks[0].prompts) == 2


def test_load_suite_rejects_missing_skill_or_graph(tmp_path: Path) -> None:
    (tmp_path / "p.md").write_text("go")
    bad = tmp_path / "bad.yaml"
    bad.write_text(
        "arms:\n  - name: broken\n    mode: lf-graph\ntasks:\n  - id: t\n    prompt: p.md\n"
    )
    with pytest.raises(ValueError, match="requires 'graph'"):
        load_suite(bad)


def test_capture_clean_diff_excludes_symlinks_and_caches(tmp_path: Path) -> None:
    repo = tmp_path / "repo"
    start = _init_repo(repo)
    ext = tmp_path / "external_venv"
    ext.mkdir()
    (repo / ".venv").symlink_to(ext)
    (repo / "target").mkdir()
    (repo / "target/artifact.bin").write_text("bin")
    (repo / "new.py").write_text("def added() -> int:\n    return 1\n")

    diff = capture_clean_diff(repo, start)
    assert "new.py" in diff
    assert ".venv" not in diff
    assert "target/artifact.bin" not in diff


def test_compute_slop_metrics_tracks_fn_growth_and_sql(tmp_path: Path) -> None:
    repo = tmp_path / "repo"
    start = _init_repo(repo)
    (repo / "app.py").write_text(
        "def greet(name: str) -> str:\n"
        "    a = 1\n"
        "    b = 2\n"
        "    c = 3\n"
        "    return f'hi {name} {a + b + c}'\n"
    )
    (repo / "mig.sql").write_text(
        "CREATE TABLE extra_state (id TEXT);\nALTER TABLE tasks ADD COLUMN reviewed_at INTEGER;\n"
    )
    diff = capture_clean_diff(repo, start)
    slop = compute_slop_metrics(repo, start, diff)
    assert slop["files_changed"] == 2
    assert slop["max_fn_lines_before"] == 2
    assert slop["max_fn_lines_after"] == 5
    assert slop["max_fn_lines_delta"] == 3
    assert slop["new_sql_tables"] == ["extra_state"]
    assert slop["new_sql_columns"] == ["reviewed_at"]


def test_audit_transcript_detects_leaks_and_opened_markdown(tmp_path: Path) -> None:
    checkout = tmp_path / "checkout"
    checkout.mkdir()
    transcript = tmp_path / "transcript.jsonl"
    events = [
        {
            "type": "system",
            "subtype": "init",
            "skills": ["leaked-skill"],
            "mcp_servers": [],
            "slash_commands": [],
        },
        {
            "type": "assistant",
            "message": {
                "content": [
                    {
                        "type": "tool_use",
                        "name": "Read",
                        "input": {"file_path": f"{checkout}/AGENTS.md"},
                    },
                    {
                        "type": "tool_use",
                        "name": "Read",
                        "input": {"file_path": "/Users/other/.claude/CLAUDE.md"},
                    },
                ]
            },
        },
        {"type": "result", "total_cost_usd": 0.12, "num_turns": 3, "usage": {"output_tokens": 50}},
    ]
    transcript.write_text("\n".join(json.dumps(e) for e in events) + "\n")
    audit = audit_transcript(transcript, checkout, "claude")
    assert audit["md_files_opened"] == ["AGENTS.md"]
    assert audit["cost_usd"] == 0.12
    assert any("leaked skills" in leak for leak in audit["leaks"])
    assert any("external file read" in leak for leak in audit["leaks"])


def test_sanitize_diff_and_prune_rule_verdict() -> None:
    raw = "commit fa583ab904123456\n# from domain-only arm\n+x = 1\n"
    sanitized = sanitize_diff(raw, ("domain-only",))
    assert "fa583ab904" not in sanitized
    assert "domain-only" not in sanitized

    summary = {
        "by_arm": {
            "minimal": {
                "n": 6,
                "median_total": 80.0,
                "median_probe": 45,
                "median_judge": 35,
                "median_net_loc": 40,
                "median_seconds": 30,
                "total_cost_usd": 1.0,
                "leaks": 0,
            },
            "domain": {
                "n": 6,
                "median_total": 92.0,
                "median_probe": 56,
                "median_judge": 36,
                "median_net_loc": 42,
                "median_seconds": 32,
                "total_cost_usd": 1.1,
                "leaks": 0,
            },
            "full": {
                "n": 6,
                "median_total": 91.0,
                "median_probe": 56,
                "median_judge": 35,
                "median_net_loc": 55,
                "median_seconds": 45,
                "total_cost_usd": 1.6,
                "leaks": 0,
            },
        },
        "by_task_arm": {
            "t1:minimal": {"median_total": 80.0},
            "t1:domain": {"median_total": 92.0},
            "t1:full": {"median_total": 91.0},
        },
    }
    verdict = evaluate_prune_rule(
        summary,
        PruneRule(min_median_delta=2.0, baseline_arm="minimal"),
        ["minimal", "domain", "full"],
    )
    assert verdict["winner"] == "domain"
    md = format_markdown_report({"suite": "demo", "summary": summary, "verdict": verdict})
    assert "| `domain` |" in md
    assert "**Prune-rule winner:** `domain`" in md


def test_load_memory_bodies_filters_wave_and_retired(tmp_path: Path) -> None:
    snap = tmp_path / "memory.json"
    snap.write_text(
        json.dumps(
            {
                "entries": [
                    {
                        "body": "runtime active",
                        "owner": {"kind": "wave", "id": "w1"},
                        "owner_name": "runtime",
                        "retired_at": None,
                    },
                    {
                        "body": "runtime retired",
                        "owner": {"kind": "wave", "id": "w1"},
                        "owner_name": "runtime",
                        "retired_at": 1700000000,
                    },
                    {
                        "body": "apps active",
                        "owner": {"kind": "wave", "id": "w2"},
                        "owner_name": "apps",
                        "retired_at": None,
                    },
                    {
                        "body": "task note",
                        "owner": {"kind": "task", "id": "t1"},
                        "owner_name": "LOO-1",
                        "retired_at": None,
                    },
                    {
                        "body": "repo active",
                        "owner": {"kind": "repository", "id": "r1"},
                        "owner_name": "loopflow",
                        "retired_at": None,
                    },
                ]
            }
        )
    )
    arm = Arm(
        name="rt-mem",
        mode="lf-skill",
        skill="implement",
        wave="runtime",
        memory_file="memory.json",
        memory_entries=("inline extra",),
    )
    assert load_memory_bodies(arm, tmp_path) == ["runtime active", "repo active", "inline extra"]
