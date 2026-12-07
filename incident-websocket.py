"""Exercise page session.steer against an older live agy launcher in a private Machine."""
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit

from websockets.sync.client import connect

old, new, mode = sys.argv[1:]
root = Path(tempfile.mkdtemp(prefix="lf-incident-", dir="/tmp"))
home, machine, repo = (root / name for name in ("home", "machine", "repo"))
for directory in (home / "bin", machine, repo / ".lf"):
    directory.mkdir(parents=True)
provider = home / "bin/agy"
shutil.copy("rust/loopflow-execution/tests/support/agy_cli.py", provider)
provider.chmod(0o755)
(home / "tui-hold").touch()
(repo / ".lf/config.yaml").write_text("agent: agy\ndiff: false\ndiff_files: false\npaste: false\n")
(repo / "incident.html").write_text("<h1>Fixture</h1>")
subprocess.run(["git", "init", "-q", repo], check=True)
stable = root / "lf"
first = new if mode == "current" else old
stable.symlink_to(first)
env = {
    "LF_HOME": str(machine),
    "LF_BIN": str(stable),
    "HOME": str(home),
    "PATH": f"{home}/bin:/opt/homebrew/bin:/usr/bin:/bin",
    "LF_USER_NAME": "Fixture",
    "TERM": "xterm-256color",
}
server = chat = None
db_path = machine / "loopflow.db"
session = None

def until(check, name, seconds=30):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.05)
    raise RuntimeError(f"timed out waiting for {name}")

def command(binary, *args):
    return subprocess.run([binary, *args], env=env, cwd=repo, capture_output=True, timeout=8)

def start(binary, logname):
    with (root / logname).open("wb") as log:
        child = subprocess.Popen([binary, "server", "run"], env=env, cwd=repo,
                                 stdin=subprocess.DEVNULL, stdout=log, stderr=log)
    try:
        def ready():
            if child.poll() is not None:
                raise RuntimeError((root / logname).read_text())
            try:
                return json.loads(command(binary, "server", "status").stdout).get("ready")
            except (ValueError, subprocess.TimeoutExpired):
                return False
        until(ready, "Machine server")
    except BaseException:
        stop(child)
        raise
    return child

def stop(child):
    if child is not None and child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=5)

def row(query, params=()):
    try:
        with sqlite3.connect(f"file:{db_path}?mode=ro", uri=True, timeout=2) as db:
            return db.execute(query, params).fetchone()
    except sqlite3.OperationalError:
        return None

def idle():
    return row("""SELECT s.id,s.agent_pid,s.provider_thread,s.current_capture,s.agent_socket
                  FROM agent_sessions s JOIN session_activity a ON a.session_id=s.id
                  AND a.agent_process_id=s.agent_process_id
                  WHERE s.agent_ended_at IS NULL AND a.yielded=1 AND s.agent_socket IS NOT NULL""")

try:
    server = start(first, "first-server.log")
    with (root / "chat.log").open("wb") as log:
        chat = subprocess.Popen([first, "-i", ":", "first fixture turn"], cwd=repo, env=env,
                                stdin=subprocess.PIPE, stdout=log, stderr=log)
    session, pid, thread, seq, endpoint = until(idle, "original chat idle")
    assert thread and seq, (session, pid, thread, seq)
    print(f"original provider {pid}, capture {seq}, socket {Path(endpoint).name}", flush=True)
    if mode != "current":
        assert row("SELECT kind FROM session_events WHERE seq=?", (seq,)) == ("captured",)
        stop(server)
        stable.unlink()
        stable.symlink_to(new)
        server = start(new, "new-server.log")
    assert row("SELECT session_id FROM session_inputs WHERE seq=?", (seq,)) == (session,)
    assert row("SELECT count(*) FROM session_events WHERE seq=? AND kind='captured'", (seq,)) == (0,)
    target = command(new, "page", "open", "incident.html", "--print")
    if target.returncode:
        raise RuntimeError(target.stderr.decode())
    page = urlsplit(target.stdout.strip().decode())
    origin = f"http://{page.netloc}"
    token = page.path.split("/")[1]
    with connect(f"ws://{page.netloc}/{token}/machine", origin=origin) as ws:
        def send(message):
            ws.send(json.dumps(message))
            return json.loads(ws.recv(timeout=10))
        assert send({"type": "hello", "revision": 22, "min_revision": 22,
                     "client": {"kind": "page", "name": "fixture", "platform": "browser", "version": "1"}}
                    )["type"] == "welcome"
        result = send({"type": "request", "id": "steer", "request_id": "fixture-steer",
                       "operation": {"kind": "session.steer", "directory": str(repo),
                                     "session": session, "message": "Wake with PELICAN", "delivery": "immediate",
                                     "task": None, "wave": None},
                       "select": None, "sender": None})
        assert result["type"] == "response", result
        print("page receipt:", result["result"]["delivery"]["sentence"], flush=True)
    if mode == "before":
        failure = until(lambda: (row("SELECT start_failure FROM agent_sessions WHERE id=?", (session,)) or [None])[0],
                        "failed replacement")
        assert "capture does not belong" in failure, failure
        assert chat.wait(timeout=5) != 0
        print("replacement failed:", failure, flush=True)
    elif mode == "current":
        assert "set to wake in its terminal" in result["result"]["delivery"]["sentence"], result
        def replaced():
            current = idle()
            if current and current[1] != pid:
                return current
        current = until(replaced, "replacement provider ready")
        assert current[0] == session and current[2:4] == (thread, seq), current
        assert row("SELECT delivered_at FROM steer_delivered WHERE session_id=? AND steer_id=?",
                   (session, result["result"]["steer_id"]))[0]
        print(f"replacement provider {current[1]} on the same Session, thread and capture; steer delivered", flush=True)
    else:
        assert "needs to be reopened" in result["result"]["delivery"]["sentence"], result
        assert idle()[:4] == (session, pid, thread, seq), idle()
        chat.stdin.write(b"continue on the keyboard\n")
        chat.stdin.flush()
        delivered = until(lambda: (row("SELECT delivered_at FROM steer_delivered WHERE session_id=? AND steer_id=?",
                                       (session, result["result"]["steer_id"])) or [None])[0],
                          "steer delivered at the keyboard turn")
        assert until(idle, "same provider idle")[:4] == (session, pid, thread, seq)
        print(f"same provider and capture; steer delivered at {delivered}", flush=True)
finally:
    if chat is not None and chat.poll() is None:
        try:
            chat.stdin.write(b"/exit\n")
            chat.stdin.flush()
            chat.wait(timeout=5)
        except (BrokenPipeError, subprocess.TimeoutExpired):
            stop(chat)
    stop(server)
    print("private Machine evidence:", root, flush=True)
