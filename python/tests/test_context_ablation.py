import json
from pathlib import Path

import pytest

from scripts import context_ablation
from scripts.context_ablation import ARMS, applicable_arms, census, observe

_PROMPT = """<lf:wave-memory>
{memory}
</lf:wave-memory>

<lf:scratch>
<lf:file path="scratch/questions.md">
open question
</lf:file>
<lf:file path="scratch/add-a-thing.md">
the design
</lf:file>
<lf:file path="scratch/parent/notes.md">
stacked parent notes
</lf:file>
</lf:scratch>

<lf:file path="docs/notes.md">
an explicit reference
</lf:file>

<lf:work kind="task" id="task_1">
directive
<lf:steers>
- earlier direction
</lf:steers>
</lf:work>

Implement it.
"""


def _manifest(memory: str = "remembered") -> dict:
    return {
        "created_at": "2026-10-01T10:00:00Z",
        "skill": "implement",
        "worktree": "/src/repo.add-a-thing",
        "launch": {"task_prompt": _PROMPT.format(memory=memory)},
    }


@pytest.mark.parametrize("scratch", ["scratch", ".lf/scratch"])
def test_each_arm_removes_only_its_source(scratch: str):
    manifest = _manifest()
    prompt = manifest["launch"]["task_prompt"].replace('path="scratch/', f'path="{scratch}/')

    without_memory = ARMS["no-memory"](prompt, manifest)
    assert "remembered" not in without_memory and "the design" in without_memory

    without_scratch = ARMS["no-scratch"](prompt, manifest)
    assert "the design" not in without_scratch and "remembered" in without_scratch

    own = ARMS["own-scratch"](prompt, manifest)
    assert "the design" in own and "open question" in own
    assert "stacked parent notes" not in own
    assert "an explicit reference" in own

    without_steers = ARMS["no-steers"](prompt, manifest)
    assert "earlier direction" not in without_steers and "directive" in without_steers
    assert without_steers.rstrip().endswith("Implement it.")


def test_replay_restores_only_scratch_files_at_their_recorded_paths(tmp_path: Path):
    git = context_ablation._git
    repo = tmp_path / "repo"
    repo.mkdir()
    git(repo, "init", "--quiet")
    (repo / ".gitignore").write_text("/.lf/scratch/\n")
    git(repo, "add", ".gitignore")
    git(
        repo,
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.test",
        "commit",
        "-m",
        "Base",
    )
    commit = git(repo, "rev-parse", "HEAD")

    source = _manifest()
    prompt = source["launch"]["task_prompt"].replace('path="scratch/', 'path=".lf/scratch/')
    source["launch"]["task_prompt"] = prompt
    out = tmp_path / "replay"
    out.mkdir()
    checkout, _, _, start = context_ablation._stage(source, prompt, repo, commit, out)

    assert git(checkout, "show", f"{start}:.lf/scratch/add-a-thing.md") == "the design"
    assert git(checkout, "show", f"{start}:.lf/scratch/parent/notes.md") == "stacked parent notes"
    assert not (checkout / "docs/notes.md").exists()
    assert git(checkout, "status", "--short") == ""


def test_trimmed_memory_keeps_both_ends_and_small_memory_is_not_an_arm():
    long = "first decision\n" + "filler line\n" * 4_000 + "latest decision"
    manifest = _manifest(long)
    trimmed = ARMS["trim-memory"](manifest["launch"]["task_prompt"], manifest)
    assert "first decision" in trimmed and "latest decision" in trimmed
    assert "Excerpt only" in trimmed
    assert len(trimmed) < len(manifest["launch"]["task_prompt"]) / 2

    assert "trim-memory" not in applicable_arms(_manifest())
    assert "trim-memory" in applicable_arms(manifest)


def _shown(transcript_turns: list | None):
    """Stand in for `lf session show`: one Session, its usage and its transcript."""
    command = {"type": "command", "command": ["/bin/zsh -c 'cargo test && lf graph advance'"]}

    def history(_directory: Path, _lf: str, selector: str, *args: str):
        if args == ("--history", "--json"):
            return {"session_id": "ses_1", "usage": {"cost_usd": 1.5}, "providers": [{}]}
        if args == ("--transcript", "--json"):
            turns = [{"items": [command]}] if transcript_turns is None else transcript_turns
            return {"conversations": [{"turns": turns}]}
        return "Done."

    return history


def test_census_weighs_sources_and_keeps_missing_usage_absent(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    monkeypatch.setattr(context_ablation, "_history", _shown(None))
    directory = tmp_path / "runs" / "ab" / "run_ab"
    directory.mkdir(parents=True)
    manifest = _manifest()
    task = manifest["launch"]["task_prompt"]
    (directory / "manifest.json").write_text(json.dumps(manifest))
    (directory / "terminal.json").write_text(
        json.dumps({"outcome": "completed", "ended_at": "2026-10-01T10:06:00Z"})
    )
    assets = [
        {"kind": "memory", "label": "wave memory", "attributed_tokens": 600},
        {"kind": "scratch", "label": "scratch/add-a-thing.md", "attributed_tokens": 100},
        {"kind": "scratch", "label": "scratch/parent/notes.md", "attributed_tokens": 300},
    ]
    context = {"system": None, "task": {"text": task, "tokens": 1_000, "assets": assets}}
    (directory / "context.json").write_text(json.dumps({"context": context}))

    step = census(tmp_path / "runs")["steps"]["implement"]
    assert step["records"] == 1
    assert step["sources"]["memory"]["share_of_submitted"] == 0.6
    assert step["sources"]["scratch_own"]["sum"] == 100
    assert step["sources"]["scratch_older"]["sum"] == 300
    assert step["turns"]["minutes"]["median"] == 6
    assert "peak_input_tokens" not in step["turns"]

    turn = observe(directory)
    assert turn["decision"] == "advance"
    assert len(turn["checks"]) == 1
    assert turn["peak_input_tokens"] is None


def test_expired_transcript_reports_commands_unknown(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    monkeypatch.setattr(context_ablation, "_history", _shown([]))
    directory = tmp_path / "runs" / "ab" / "run_ab"
    directory.mkdir(parents=True)
    (directory / "manifest.json").write_text(json.dumps(_manifest()))

    turn = observe(directory)
    assert turn["commands"] is None and turn["checks"] == []
    assert turn["final_text"] == "Done."
    assert census(tmp_path / "runs")["steps"]["implement"]["transcript_unavailable"] == 1
