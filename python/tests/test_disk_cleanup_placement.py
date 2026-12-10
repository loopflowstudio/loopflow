import json
import os
import subprocess
from pathlib import Path

import disk_cleanup as cleanup
import pytest


def _git(repo: Path, *args: str) -> None:
    subprocess.run(["git", "-C", str(repo), *args], capture_output=True, check=True)


def test_lf_placed_workspace_is_in_the_cleaners_inventory(tmp_path: Path, monkeypatch) -> None:
    # lf's placement root and the cleaner's scan root are separate facts; this
    # pins them together by placing a real Workspace and looking for it.
    lf = Path(os.environ.get("LOOPFLOW_TEST_LF", "target/debug/lf")).resolve()
    if not lf.is_file():
        pytest.skip("needs a built lf: set LOOPFLOW_TEST_LF")
    home = tmp_path / "home"
    repo = tmp_path / "elsewhere/repo"
    for path in (home, repo):
        path.mkdir(parents=True)
    _git(repo, "init", "-q", "-b", "main")
    _git(
        repo,
        "-c",
        "user.email=a@b",
        "-c",
        "user.name=n",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "i",
    )
    env = {
        **{k: v for k, v in os.environ.items() if not k.startswith("LF_")},
        "HOME": str(home),
        "LF_HOME": str(home / ".lf"),
    }
    placed = subprocess.run(
        [lf, "worktree", "create", "probe", "--json"],
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
        check=True,
        stdin=subprocess.DEVNULL,
    )
    workspace = Path(json.loads(placed.stdout)["path"]).resolve()
    (workspace / ".gitignore").write_text("target/\n")
    (workspace / "target/debug").mkdir(parents=True)
    (workspace / "target/debug/output").write_bytes(b"x" * 4096)
    for name, value in env.items():
        monkeypatch.setenv(name, value)
    monkeypatch.setenv("LOOPFLOW_SRC", str(tmp_path / "empty"))
    monkeypatch.setattr(cleanup, "_temporary_roots", lambda: {tmp_path / "temp"})
    # Only the scan root can lead here: the repository is outside LOOPFLOW_SRC.
    candidates = cleanup.Cleaner(True, 600)._builds()
    assert workspace / "target" in {candidate.path for candidate in candidates}
