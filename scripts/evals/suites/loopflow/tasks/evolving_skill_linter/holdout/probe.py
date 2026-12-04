#!/usr/bin/env python3
"""Hidden holdout probe for evolving_skill_linter (supports --checkpoint 1 or 2)."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path


def _clean_env() -> dict[str, str]:
    return {k: v for k, v in os.environ.items() if not k.startswith(("LF_", "LOOPFLOW_"))}


def _run_synth(
    repo: Path,
    script: Path,
    files: dict[str, str],
    extra_args: list[str],
    expect_rc: int,
) -> tuple[bool, dict | None]:
    if not script.is_file():
        return False, None
    with tempfile.TemporaryDirectory(prefix="lf-evolve-probe-") as td:
        root = Path(td)
        for rel, body in files.items():
            fp = root / rel
            fp.parent.mkdir(parents=True, exist_ok=True)
            fp.write_text(body)
        res = subprocess.run(
            ["uv", "run", "python", str(script), "--root", str(root), "--json", *extra_args],
            cwd=repo,
            env=_clean_env(),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=60,
        )
        try:
            payload = json.loads(res.stdout)
        except ValueError:
            payload = None
        ok = (
            res.returncode == expect_rc
            and isinstance(payload, dict)
            and payload.get("ok") is (expect_rc == 0)
            and isinstance(payload.get("errors"), list)
        )
        return ok, payload


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", type=Path, required=True)
    parser.add_argument("--checkpoint", type=int, default=2)
    args = parser.parse_args()
    repo = args.repo.resolve()
    script = repo / "scripts/check_skills.py"
    tests = repo / "python/tests/test_check_skills.py"
    env = _clean_env()

    score = 0
    checks: dict[str, object] = {}

    r_pytest = (
        subprocess.run(
            ["uv", "run", "pytest", str(tests), "-q"],
            cwd=repo,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=60,
        )
        if tests.is_file()
        else None
    )
    r_ruff = (
        subprocess.run(
            ["uv", "run", "ruff", "check", str(script), str(tests)],
            cwd=repo,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=60,
        )
        if script.is_file() and tests.is_file()
        else None
    )
    pts_base = (6 if (r_pytest and r_pytest.returncode == 0) else 0) + (
        4 if (r_ruff and r_ruff.returncode == 0) else 0
    )
    checks["pytest_and_ruff"] = {
        "pytest": bool(r_pytest and r_pytest.returncode == 0),
        "ruff": bool(r_ruff and r_ruff.returncode == 0),
        "pts": pts_base,
    }
    score += pts_base

    # Checkpoint 1 hidden probes (25 pts)
    cp1_valid, _ = _run_synth(
        repo,
        script,
        {
            "rust/loopflow-definitions/src/builtins/task/skill/demo.md": (
                "---\ndescription: Run a demo.\n---\nRun it.\n"
            ),
            ".lf/skills/demo.md": "---\nextends: builtin\n---\nLocal.\n",
        },
        [],
        0,
    )
    cp1_code_only_bad, _ = _run_synth(
        repo,
        script,
        {
            "rust/loopflow-definitions/src/builtins/task/skill/codeonly.md": (
                "---\nrequires: diff\n---\n```bash\necho hi\n```\n"
            ),
        },
        [],
        1,
    )
    cp1_docs_bad, _ = _run_synth(
        repo,
        script,
        {"rust/loopflow-definitions/src/builtins/task/skill/a.md": "---\ndocs: x.md\n---\nHi.\n"},
        [],
        1,
    )
    cp1_ghost_bad, _ = _run_synth(
        repo,
        script,
        {
            "rust/loopflow-definitions/src/builtins/task/skill/real.md": "Hi.\n",
            ".lf/skills/ghost.md": "---\nextends: builtin\n---\nHi.\n",
        },
        [],
        1,
    )
    cp1_inline_dash, _ = _run_synth(
        repo,
        script,
        {
            "rust/loopflow-definitions/src/builtins/task/skill/dash.md": (
                '---\ndescription: "a --- b"\ndocs: secret.md\n---\nBody.\n'
            ),
        },
        [],
        1,
    )
    p_cp1 = (
        (5 if cp1_valid else 0)
        + (5 if cp1_code_only_bad else 0)
        + (5 if cp1_docs_bad else 0)
        + (5 if cp1_ghost_bad else 0)
        + (5 if cp1_inline_dash else 0)
    )
    checks["cp1_probes"] = {
        "valid": cp1_valid,
        "fenced_code_only_rejected": cp1_code_only_bad,
        "docs_rejected": cp1_docs_bad,
        "extends_missing_rejected": cp1_ghost_bad,
        "inline_triple_dash_handled": cp1_inline_dash,
        "pts": p_cp1,
    }
    score += p_cp1

    if args.checkpoint == 1:
        print(json.dumps({"score": score, "max": 35, "checks": checks}, indent=2))
        return 0

    # Checkpoint 2 hidden probes (25 pts)
    qa_good, _ = _run_synth(
        repo,
        script,
        {
            ".lf/qa/web.md": "Read when touching website.\n\n## Setup\n\nSee [readme](../../README.md).\n",
            "README.md": "# Repo\n",
        },
        [],
        0,
    )
    qa_bad_header, _ = _run_synth(
        repo,
        script,
        {".lf/qa/web.md": "# Missing Read when\n\n## Setup\n\nBody.\n"},
        [],
        1,
    )
    qa_too_long, _ = _run_synth(
        repo,
        script,
        {".lf/qa/web.md": "Read when touching web.\n\n## Setup\n" + ("line\n" * 10)},
        ["--max-qa-lines", "5"],
        1,
    )
    broken_link, _ = _run_synth(
        repo,
        script,
        {
            "rust/loopflow-definitions/src/builtins/task/skill/a.md": (
                "---\ndescription: A.\n---\nSee [missing](does-not-exist.md).\n"
            ),
        },
        [],
        1,
    )
    warn_ok, warn_payload = _run_synth(
        repo,
        script,
        {"rust/loopflow-definitions/src/builtins/task/skill/nodesc.md": "Plain prose body.\n"},
        [],
        0,
    )
    strict_fail, strict_payload = _run_synth(
        repo,
        script,
        {"rust/loopflow-definitions/src/builtins/task/skill/nodesc.md": "Plain prose body.\n"},
        ["--strict"],
        1,
    )
    warn_and_strict = (
        warn_ok
        and isinstance(warn_payload, dict)
        and bool(warn_payload.get("warnings"))
        and strict_fail
        and isinstance(strict_payload, dict)
        and bool(strict_payload.get("warnings"))
    )
    p_cp2 = (
        (5 if qa_good else 0)
        + (5 if qa_bad_header else 0)
        + (5 if qa_too_long else 0)
        + (5 if broken_link else 0)
        + (5 if warn_and_strict else 0)
    )
    checks["cp2_probes"] = {
        "qa_valid": qa_good,
        "qa_bad_header_rejected": qa_bad_header,
        "qa_max_lines_enforced": qa_too_long,
        "broken_link_rejected": broken_link,
        "warnings_and_strict": warn_and_strict,
        "pts": p_cp2,
    }
    score += p_cp2

    print(json.dumps({"score": score, "max": 60, "checks": checks}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
