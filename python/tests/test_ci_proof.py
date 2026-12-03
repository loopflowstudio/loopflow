import json
import os
import subprocess
from pathlib import Path

import pytest
import yaml

from scripts.check_ci_proof import find_merge_proof

CI_WORKFLOW = Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml"


@pytest.fixture(scope="module")
def _ci_jobs() -> dict[str, dict]:
    return yaml.safe_load(CI_WORKFLOW.read_text())["jobs"]


def _run(**changes: object) -> dict[str, object]:
    return dict(
        {
            "id": 42,
            "head_sha": "exact-commit",
            "event": "merge_group",
            "path": ".github/workflows/ci.yml",
            "status": "completed",
            "conclusion": "success",
        },
        **changes,
    )


def _respond(monkeypatch: pytest.MonkeyPatch, payload: object) -> None:
    monkeypatch.setattr(
        subprocess,
        "run",
        lambda *args, **kwargs: subprocess.CompletedProcess([], 0, json.dumps(payload)),
    )


def test_exact_queue_success_supplies_proof_url(monkeypatch: pytest.MonkeyPatch) -> None:
    _respond(monkeypatch, {"workflow_runs": [_run()]})
    assert find_merge_proof("owner/repo", "exact-commit") == (
        "https://github.com/owner/repo/actions/runs/42"
    )


@pytest.mark.parametrize(
    "change",
    [
        {"head_sha": "earlier-commit"},
        {"event": "pull_request"},
        {"event": "push"},
        {"path": ".github/workflows/release.yml"},
        {"status": "in_progress"},
        {"conclusion": "failure"},
        {"conclusion": "cancelled"},
        {"id": None},
    ],
)
def test_other_or_incomplete_proof_keeps_full_matrix(
    monkeypatch: pytest.MonkeyPatch, change: dict[str, object]
) -> None:
    _respond(monkeypatch, {"workflow_runs": [_run(**change)]})
    assert find_merge_proof("owner/repo", "exact-commit") is None


@pytest.mark.parametrize("payload", [{"workflow_runs": []}, {}, {"workflow_runs": [None]}])
def test_missing_evidence_keeps_full_matrix(
    monkeypatch: pytest.MonkeyPatch, payload: object
) -> None:
    _respond(monkeypatch, payload)
    assert find_merge_proof("owner/repo", "exact-commit") is None


@pytest.mark.parametrize(
    "error", [subprocess.TimeoutExpired("gh", 20), subprocess.CalledProcessError(1, "gh")]
)
def test_unavailable_github_keeps_full_matrix(
    monkeypatch: pytest.MonkeyPatch, error: subprocess.SubprocessError
) -> None:
    def fail(*args, **kwargs) -> None:
        raise error

    monkeypatch.setattr(subprocess, "run", fail)
    assert find_merge_proof("owner/repo", "exact-commit") is None


@pytest.mark.parametrize(
    "proof,changes,expected",
    [
        ("", {}, 0),
        ("", {"PYTHON_TEST": "skipped"}, 1),
        ("", {"SCRATCH_CLEAR": "failure"}, 1),
        ("", {"SCRATCH_CLEAR": "cancelled"}, 1),
        ("https://github.com/owner/repo/actions/runs/42", {"PYTHON_TEST": "skipped"}, 0),
        ("https://github.com/owner/repo/actions/runs/42", {"SCRATCH_CLEAR": "failure"}, 1),
        ("https://github.com/owner/repo/actions/runs/42", {"RUST_TEST": "failure"}, 1),
        ("https://github.com/owner/repo/actions/runs/42", {"MACOS": "cancelled"}, 1),
        ("", {"MACOS": "skipped", "MACOS_INPUTS": "false"}, 0),
        ("", {"MACOS": "skipped", "MACOS_INPUTS": "true"}, 1),
        ("", {"MACOS": "skipped", "MACOS_INPUTS": ""}, 1),
        ("", {"MACOS": "skipped", "MACOS_INPUTS": "false", "MACOS_INPUTS_RESULT": "failure"}, 1),
        ("", {"PYTHON_TEST": "skipped", "MACOS_INPUTS": "false"}, 1),
        ("", {"MACOS": "skipped", "EVENT_NAME": "merge_group"}, 0),
        ("", {"MACOS": "failure", "EVENT_NAME": "merge_group"}, 1),
        ("", {"PYTHON_TEST": "skipped", "EVENT_NAME": "merge_group"}, 1),
    ],
)
def test_actual_workflow_gate_requires_proof_and_successful_warming(
    _ci_jobs: dict[str, dict], proof: str, changes: dict[str, str], expected: int
) -> None:
    gate = _ci_jobs["tests-result"]["steps"][0]
    env = {**os.environ, **dict.fromkeys(gate["env"], "success")}
    env.update({"REUSED_PROOF": proof, "EVENT_NAME": "pull_request", **changes})
    result = subprocess.run(["bash", "-c", gate["run"]], env=env, capture_output=True, text=True)
    assert result.returncode == expected, result.stdout


@pytest.mark.parametrize("event", ["pull_request", "merge_group", "push"])
@pytest.mark.parametrize("scratch", ["clear", "notes", "nested", "missing"])
@pytest.mark.parametrize("draft", ["true", "false"])
def test_drafts_defer_proof_but_candidates_require_clear_scratch(
    _ci_jobs: dict[str, dict], tmp_path: Path, event: str, scratch: str, draft: str
) -> None:
    if scratch != "missing":
        (tmp_path / "scratch").mkdir()
        (tmp_path / "scratch/.gitkeep").touch()
    if scratch == "notes":
        (tmp_path / "scratch/design.md").write_text("Work in progress")
    if scratch == "nested":
        (tmp_path / "scratch/proofs").mkdir()
        (tmp_path / "scratch/proofs/.hidden").touch()
    step = _ci_jobs["scratch-clear"]["steps"][1]
    output = tmp_path / "output"
    summary = tmp_path / "summary"
    result = subprocess.run(
        ["bash", "-e", "-o", "pipefail", "-c", step["run"]],
        cwd=tmp_path,
        env={
            **os.environ,
            "EVENT_NAME": event,
            "DRAFT": draft,
            "GITHUB_OUTPUT": str(output),
            "GITHUB_STEP_SUMMARY": str(summary),
        },
        capture_output=True,
        text=True,
    )
    if event == "pull_request" and draft == "true":
        assert result.returncode == 0, result.stdout
        assert output.read_text() == "candidate=false\n"
        assert "hosted proof is deferred" in summary.read_text()
    elif scratch == "clear":
        assert result.returncode == 0, result.stdout
        assert output.read_text() == "candidate=true\n"
    else:
        assert result.returncode == 1, result.stdout
        assert not output.exists()


def test_matrix_only_runs_for_candidates_and_queue_cannot_skip_aggregate(
    _ci_jobs: dict[str, dict],
) -> None:
    jobs = _ci_jobs
    classifiers = {"merge-proof", "scratch-clear", "macos-inputs"}
    matrix = set(jobs) - classifiers - {"tests-result", "cancel-superseded"}
    assert set(jobs["tests-result"]["needs"]) == matrix | classifiers
    for name in matrix - {"macos"}:
        assert {"merge-proof", "scratch-clear"} <= set(jobs[name]["needs"])
    for name in matrix:
        assert "needs.scratch-clear.outputs.candidate == 'true'" in jobs[name]["if"]
    # macOS runs once, before the queue. Only an explicit "false" skips a macOS
    # job; a failed classifier still runs them.
    macos = jobs["macos"]
    assert macos["uses"] == "./.github/workflows/macos.yml"
    assert "github.event_name == 'pull_request'" in macos["if"]
    assert "needs.macos-inputs.outputs.any != 'false'" in macos["if"]
    for name, value in macos["with"].items():
        assert value == f"${{{{ needs.macos-inputs.outputs.{name} != 'false' }}}}"
    assert jobs["tests-result"]["if"] == (
        "${{ always() && (github.event_name != 'pull_request' || "
        "needs.scratch-clear.result != 'success' || "
        "needs.scratch-clear.outputs.candidate != 'false') }}"
    )


def test_ready_for_review_starts_ci_for_an_unchanged_head() -> None:
    workflow = yaml.load(CI_WORKFLOW.read_text(), Loader=yaml.BaseLoader)
    assert "ready_for_review" in workflow["on"]["pull_request"]["types"]
