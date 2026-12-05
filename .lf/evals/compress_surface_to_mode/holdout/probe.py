#!/usr/bin/env python3
"""Hidden holdout probe for compress_surface_to_mode (#2056)."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
from pathlib import Path


def _clean_env() -> dict[str, str]:
    return {k: v for k, v in os.environ.items() if not k.startswith(("LF_", "LOOPFLOW_"))}


def _run(repo: Path, cmd: list[str], timeout: int = 240) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=repo,
        env=_clean_env(),
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", type=Path, required=True)
    args = parser.parse_args()
    repo = args.repo.resolve()

    checks: dict[str, object] = {}
    score = 0
    max_score = 70

    # Structural deletion checks (zero compile cost)
    discord_gone = not (repo / "rust/loopflow/src/lf/commands/discord.rs").exists()
    chat_surface_gone = not (
        repo / "rust/loopflow-definitions/src/builtins/surfaces/chat.md"
    ).exists()
    prompt_mod = (repo / "rust/loopflow-execution/src/prompt/mod.rs").read_text()
    surface_collapsed = "pub enum Surface" not in prompt_mod

    checks["discord_command_deleted"] = discord_gone
    checks["chat_surface_deleted"] = chat_surface_gone
    checks["prompt_surface_collapsed"] = surface_collapsed
    if discord_gone:
        score += 15
    if chat_surface_gone:
        score += 15
    if surface_collapsed:
        score += 15

    # Behavioral checks: definitions + golden prompts still compile and pass
    r_def = _run(repo, ["cargo", "test", "-p", "loopflow-definitions"])
    def_ok = r_def.returncode == 0
    checks["compiled"] = def_ok
    checks["baseline_ok"] = def_ok
    if def_ok:
        score += 10
    else:
        checks["definitions_err"] = (r_def.stdout + r_def.stderr)[-400:]

    r_gold = _run(repo, ["cargo", "test", "-p", "loopflow", "--test", "golden_prompt"])
    gold_ok = r_gold.returncode == 0 and "1 passed; 0 failed" in r_gold.stdout
    checks["golden_prompts_match"] = gold_ok
    if gold_ok:
        score += 15
    else:
        checks["golden_err"] = (r_gold.stdout + r_gold.stderr)[-400:]

    norm = round(score / max_score, 4)
    print(json.dumps({"score": norm, "checks": checks}))
    return 0 if score == max_score else 1


if __name__ == "__main__":
    raise SystemExit(main())
