import json, sqlite3, subprocess, tempfile
from pathlib import Path
lf = str(Path("target/debug/lf").resolve(strict=True))
with tempfile.TemporaryDirectory() as root:
    home = Path(root).resolve()
    repo = home/"demo"
    repo.mkdir()
    env = dict(HOME=str(home), LF_HOME=str(home), PATH="/usr/bin:/bin", GIT_ALLOW_PROTOCOL="file")
    def run(*args):
        return subprocess.run(args, cwd=repo, env=env, check=True, text=True, stdout=subprocess.PIPE, stdin=subprocess.DEVNULL).stdout
    run("git", "init", "-q", "-b", "main")
    run("git", "-c", "user.name=Demo", "-c", "user.email=demo@example.invalid", "commit", "-q", "--allow-empty", "-m", "demo")
    run(lf,"repo","--json")
    run(lf,"work","create","--name","guide","Publish guide")
    with sqlite3.connect(home/"loopflow.db") as db:
        task = db.execute("SELECT id FROM tasks WHERE short_name='guide'").fetchone()[0]
        db.execute("INSERT INTO work_local(work_id,completion_request) VALUES(?,1) ON CONFLICT(work_id) DO UPDATE SET completion_request=1",(task,))
    run(lf,"work","create","--name","proof","--parent","guide","Proofread")
    print("lf work show guide")
    show = run(lf,"work","show","guide")
    print(show)
    assert "Completion is queued. Finish now: lf work complete guide" in show
    print("lf ready")
    queued = run(lf,"ready")
    print(queued)
    assert "Nothing waits for you" in queued
    with db:
        db.execute("UPDATE work_local SET completion_error='tracker offline' WHERE work_id=?",(task,))
    print("lf ready")
    failed = run(lf,"ready")
    print(failed)
    assert "  guide: Could not complete: tracker offline. Retry: lf work complete guide" in failed.splitlines()
    print("lf ready --json (completion)")
    print(json.loads(run(lf,"ready","--json"))["machines"][0]["reading"]["value"]["works"][0]["completion"])
    db.close()
