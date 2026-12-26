import json
import os
import sqlite3
from pathlib import Path
import subprocess
import tempfile

binary = Path("target/debug/lf").resolve(strict=True)
with tempfile.TemporaryDirectory(dir=binary.parent) as temp:
    home = Path(temp).resolve()
    lf_home = home / ".lf"
    lf_home.mkdir()
    root = home / "src"
    old = root / "payments"
    new = root / "payments-api"
    old.mkdir(parents=True)
    (lf_home / "config.yaml").write_text(f"repo_root: {root}\n")
    env = {key: value for key, value in os.environ.items() if not key.startswith(("LF_", "LOOPFLOW_", "GIT_"))}
    env.update(HOME=str(home), LF_HOME=str(lf_home), GIT_CONFIG_NOSYSTEM="1")
    def run(cwd, *args):
        return subprocess.check_output(args, cwd=cwd, env=env, text=True, timeout=45)
    run(old, "git", "init", "-q")
    run(old, "git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit", "--allow-empty", "-qm", "init")
    repo_id = json.loads(run(old, binary, "repo", "--json"))["id"]
    db = sqlite3.connect((lf_home / "loopflow.db").as_uri() + "?mode=ro", uri=True)
    for query in [
        "SELECT id FROM machines WHERE is_local=1",
        "SELECT is_local,created_at,observed_at FROM machines WHERE id='example'",
        "SELECT repo FROM repository_plans WHERE id='example'",
        """SELECT p.id,p.repo,s.id,p.removed_at FROM repository_plans p
        LEFT JOIN repository_plans s ON p.selected=0 AND s.repo=p.repo AND s.selected=1
        ORDER BY p.id""",
    ]:
        print([step[-1] for step in db.execute("EXPLAIN QUERY PLAN " + query)])
    db.close()
    def read():
        state = json.loads(run(home, binary, "machine", "state", "--json"))
        [machine] = state["machines"]
        assert machine["reading"]["kind"] == "live"
        [row] = machine["reading"]["value"]["repositories"]
        assert row["repository_id"] == repo_id
        print(row["standing"], row["sentence"].replace(str(root), "~/src"))
        return row
    assert read()["standing"] == "current"
    old.rename(new)
    row = read()
    assert row["standing"] == "checkout_missing" and row["found_at"] == [str(new)]
    assert row["sentence"] == f"Checkout missing at {old}. Found at {new}."
    assert json.loads(run(new, binary, "repo", "--relocate", repo_id, "--json"))["id"] == repo_id
    row = read()
    assert row["standing"] == "current" and row["path"] == str(new) and row["found_at"] == []
