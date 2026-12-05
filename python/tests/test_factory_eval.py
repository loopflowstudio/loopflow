import json
import subprocess
from pathlib import Path

import pytest
import yaml

from scripts.evals.factory_eval import (
    Config,
    WinRule,
    _parse_judge_json,
    apply_config_to_repo,
    apply_winning_config,
    audit_transcript,
    capture_clean_diff,
    compute_slop_metrics,
    discover_evals,
    evaluate_win_rule,
    format_markdown_report,
    load_eval,
    load_experiment,
    load_memory_bodies,
    merge_configs,
    sanitize_diff,
    validate_eval,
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


def test_load_eval_and_experiment_with_base_configs(tmp_path: Path) -> None:
    eval_dir = tmp_path / "evals" / "hot_scan"
    eval_dir.mkdir(parents=True)
    (eval_dir / "01.md").write_text("step 1")
    (eval_dir / "02.md").write_text("step 2")
    (eval_dir / "eval.yaml").write_text(
        """
id: hot_scan
tier: large
task: implement
judge: eval-judge
checkpoints: [01.md, 02.md]
base_config:
  agent: claude:sonnet
  settings:
    context.budgets.memory_tokens: 4000
"""
    )

    exp_file = tmp_path / "exp.yaml"
    exp_file.write_text(
        """
name: skill-routing
evals: [evals/hot_scan]
replicates: 2
judge_agent: codex
base_config:
  settings:
    context.budgets.memory_tokens: 2000
configs:
  - name: baseline
    settings:
      skills.implement.agent: claude:sonnet
  - name: codex-impl
    settings:
      skills.implement.agent: codex
    soul: "Be brief.\\n"
win_rule:
  baseline: baseline
  min_median_delta: 2.0
"""
    )
    ev = load_eval(eval_dir)
    assert ev.id == "hot_scan"
    assert ev.task == "implement"
    assert ev.judge == "eval-judge"
    assert len(ev.prompts) == 2
    assert ev.base_config is not None
    assert ev.base_config.agent == "claude:sonnet"

    exp = load_experiment(exp_file)
    assert exp.name == "skill-routing"
    assert exp.replicates == 2
    assert len(exp.evals) == 1
    assert len(exp.configs) == 2

    # Precedence: eval.base_config < experiment.base_config < candidate config
    effective = merge_configs(ev.base_config, exp.base_config, exp.configs[1])
    assert effective.agent == "claude:sonnet"
    assert effective.settings["context.budgets.memory_tokens"] == 2000
    assert effective.settings["skills.implement.agent"] == "codex"
    assert effective.soul == "Be brief.\n"


def test_discover_evals_rejects_duplicate_ids(tmp_path: Path) -> None:
    for d in ("a", "b"):
        p = tmp_path / d
        p.mkdir()
        (p / "prompt.md").write_text("do it")
        (p / "eval.yaml").write_text("id: dup\nprompt: prompt.md\n")
    with pytest.raises(ValueError, match="Duplicate eval id"):
        discover_evals([tmp_path])


def test_validate_eval_verifies_base_fails_and_reference_passes(tmp_path: Path) -> None:
    repo = tmp_path / "repo"
    base_sha = _init_repo(repo)
    (repo / "app.py").write_text("def greet(name: str) -> str:\n    return f'hello {name}'\n")
    _git(repo, "add", "app.py")
    _git(repo, "commit", "-m", "fix greeting")
    ref_sha = _git(repo, "rev-parse", "HEAD")

    eval_dir = tmp_path / "ev"
    holdout = eval_dir / "holdout"
    holdout.mkdir(parents=True)
    (eval_dir / "prompt.md").write_text("Say hello instead of hi.")
    (holdout / "probe.py").write_text(
        "import json, pathlib, sys\n"
        "src = (pathlib.Path(sys.argv[1]) / 'app.py').read_text()\n"
        "ok = 'hello ' in src\n"
        "print(json.dumps({'score': 1.0 if ok else 0.0, "
        "'checks': {'compiled': True, 'baseline_ok': True, 'hello': ok}}))\n"
    )
    (eval_dir / "eval.yaml").write_text(
        f"id: greet_fix\nbase_commit: {base_sha}\nreference_commit: {ref_sha}\n"
        'probe_cmd: "python3 {holdout}/probe.py {repo}"\n'
    )

    ev = load_eval(eval_dir)
    res = validate_eval(ev, repo)
    assert res["valid"] is True
    assert res["base_probe"]["score"] == 0.0
    assert res["reference_probe"]["score"] == 1.0


def test_apply_winning_config_installs_only_candidate_delta_and_commits(tmp_path: Path) -> None:
    repo = tmp_path / "repo"
    _init_repo(repo)
    (repo / ".lf").mkdir()
    (repo / ".lf/config.yaml").write_text("agent: claude:opus\n")

    eval_dir = tmp_path / "ev"
    eval_dir.mkdir()
    (eval_dir / "prompt.md").write_text("fix it")
    (eval_dir / "eval.yaml").write_text("id: e1\nprompt: prompt.md\n")

    exp_file = tmp_path / "exp.yaml"
    exp_file.write_text(
        """
name: routing-test
evals: [ev]
base_config:
  settings:
    agent: claude:sonnet
configs:
  - name: baseline
    settings:
      skills.implement.agent: claude:sonnet
  - name: codex-impl
    settings:
      skills.implement.agent: codex
    soul: "Stay concise.\\n"
    overlay_files:
      .lf/skills/custom.md: "Do the thing.\\n"
win_rule:
  baseline: baseline
"""
    )
    exp = load_experiment(exp_file)
    scorecard = tmp_path / "scorecard.json"
    scorecard.write_text(
        json.dumps(
            {
                "experiment": "routing-test",
                "summary": {
                    "by_config": {
                        "baseline": {
                            "n": 3,
                            "median_score": 0.70,
                            "median_probe": 0.71,
                            "median_judge": 0.67,
                            "median_net_loc": 20,
                            "median_seconds": 30,
                            "total_cost_usd": 1.0,
                            "leaks": 0,
                        },
                        "codex-impl": {
                            "n": 3,
                            "median_score": 0.90,
                            "median_probe": 0.93,
                            "median_judge": 0.83,
                            "median_net_loc": 12,
                            "median_seconds": 25,
                            "total_cost_usd": 0.9,
                            "leaks": 0,
                        },
                    }
                },
                "outcome": {
                    "baseline": "baseline",
                    "winner": "codex-impl",
                    "comparisons": [
                        {
                            "config": "codex-impl",
                            "vs_baseline": "baseline",
                            "median_delta": 0.20,
                            "worst_eval_regression": 0.0,
                            "wins": True,
                        }
                    ],
                },
            }
        )
    )

    out = apply_winning_config(exp, scorecard, repo, commit=True)
    assert out["applied"] is True
    assert out["winner"] == "codex-impl"
    assert "commit" in out

    # Installed config keeps existing `agent: claude:opus` (base_config's sonnet NOT leaked!)
    # and adds the winning candidate's `skills.implement.agent: codex`.
    cfg = yaml.safe_load((repo / ".lf/config.yaml").read_text())
    assert cfg["agent"] == "claude:opus"
    assert cfg["skills"]["implement"]["agent"] == "codex"
    assert (repo / ".lf/SOUL.md").read_text() == "Stay concise.\n"
    assert (repo / ".lf/skills/custom.md").read_text() == "Do the thing.\n"


def test_apply_config_to_repo_preserves_siblings(tmp_path: Path) -> None:
    repo = tmp_path / "repo"
    repo.mkdir()
    (repo / ".lf").mkdir()
    (repo / ".lf/config.yaml").write_text("skills:\n  review:\n    agent: claude:opus\n")
    cfg = Config(name="c", root=tmp_path, settings={"skills.implement.agent": "codex"})
    touched = apply_config_to_repo(cfg, repo)
    assert touched == [".lf/config.yaml"]
    loaded = yaml.safe_load((repo / ".lf/config.yaml").read_text())
    assert loaded["skills"]["review"]["agent"] == "claude:opus"
    assert loaded["skills"]["implement"]["agent"] == "codex"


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


def test_sanitize_parse_judge_and_win_rule() -> None:
    raw = "commit fa583ab904123456\n# from domain-only config\n+x = 1\n"
    sanitized = sanitize_diff(raw, ("domain-only",))
    assert "fa583ab904" not in sanitized
    assert "domain-only" not in sanitized

    parsed = _parse_judge_json(
        json.dumps(
            {
                "ownership": 0.9,
                "failure_bounds": 0.8,
                "load_and_deletion": 1.0,
                "score": 0.0,
                "notes": "clean",
            }
        ),
        "cand_01",
    )
    assert parsed["score"] == 0.9
    assert parsed["candidate"] == "cand_01"

    summary = {
        "by_config": {
            "minimal": {
                "n": 6,
                "median_score": 0.80,
                "median_probe": 0.78,
                "median_judge": 0.84,
                "median_net_loc": 40,
                "median_seconds": 30,
                "total_cost_usd": 1.0,
                "leaks": 0,
            },
            "domain": {
                "n": 6,
                "median_score": 0.92,
                "median_probe": 0.94,
                "median_judge": 0.88,
                "median_net_loc": 42,
                "median_seconds": 32,
                "total_cost_usd": 1.1,
                "leaks": 0,
            },
        },
        "by_eval_config": {
            "e1:minimal": {"median_score": 0.80},
            "e1:domain": {"median_score": 0.92},
        },
    }
    outcome = evaluate_win_rule(
        summary,
        WinRule(min_median_delta=0.02, baseline="minimal"),
        ["minimal", "domain"],
    )
    assert outcome["winner"] == "domain"
    md = format_markdown_report({"experiment": "demo", "summary": summary, "outcome": outcome})
    assert "| `domain` |" in md
    assert "**Winner:** `domain`" in md

    # Unbounded [0, inf) score (higher is still better, e.g. throughput or speedup)
    perf_summary = {
        "by_config": {
            "base": {"median_score": 120.0, "total_cost_usd": 1.0},
            "fast": {"median_score": 185.0, "total_cost_usd": 1.0},
        },
        "by_eval_config": {
            "qps:base": {"median_score": 120.0},
            "qps:fast": {"median_score": 185.0},
        },
    }
    perf_out = evaluate_win_rule(
        perf_summary,
        WinRule(min_median_delta=10.0, max_eval_regression=5.0, baseline="base"),
        ["base", "fast"],
    )
    assert perf_out["winner"] == "fast"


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
    cfg = Config(
        name="rt-mem",
        root=tmp_path,
        wave="runtime",
        memory_file="memory.json",
        memory_entries=("inline extra",),
    )
    assert load_memory_bodies(cfg) == ["runtime active", "repo active", "inline extra"]
