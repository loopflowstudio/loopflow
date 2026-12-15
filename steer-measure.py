"""Isolated local replay of the measured/plain sequence in served_reads.rs."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import time

lf = Path("target/debug/lf").resolve()
hello = json.loads(Path("rust/loopflow-execution/tests/fixtures/dto/server/hello.json").read_text())
session = "session_00000000000040008000000000000000"
plain = dict(kind="steer.send", target=dict(kind="session", session_id=session),
             body="Keep it readable", delivery="after_turn", work_id=None, machine=None)
measured = dict(kind="performance.write", change=plain)

with tempfile.TemporaryDirectory() as folder:
    home = Path(folder).resolve()
    env = dict(HOME=str(home), LF_HOME=str(home), PATH="/usr/bin:/bin")
    transport = Path("/tmp") / f"lf-{os.geteuid()}-{hashlib.sha256(bytes(home)).hexdigest()[:16]}"
    assert not transport.exists()
    subprocess.run([lf,"ready"], env=env, cwd=home, check=True, stdout=subprocess.DEVNULL)
    db = sqlite3.connect(home / "loopflow.db")
    with db:
        db.execute("""INSERT INTO agent_sessions
          (id,title,title_source,created_at,interactive,input_published,cwd,skill)
          VALUES (?,'Fixture','human',1,0,1,?,'implement')""", (session,str(home)))
    server = subprocess.Popen([lf,"server","run"],env=env,cwd=home,stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    try:
        def _send(operation, index):
            with socket.socket(socket.AF_UNIX) as connection:
                connection.settimeout(10)
                connection.connect(str(transport / "machine.sock"))
                with connection.makefile("rb") as stream:
                    for frame in (hello, dict(type="request",id=str(index),operation=operation,idempotency_key=first["kind"])):
                        connection.sendall(json.dumps(frame).encode() + b"\n")
                        response = json.loads(stream.readline())
                        if frame is hello:
                            assert response["type"] == "welcome", response["type"]
                    return response
        limit = time.monotonic() + 10
        while not (transport / "machine.sock").exists():
            assert server.poll() is None and time.monotonic() < limit
            time.sleep(0.02)
        for first, retry in [(plain, measured),(measured, plain)]:
            print("First request",first["kind"])
            for index, (label, op) in enumerate([("first",first), ("warm switch",retry),
                        ("expired switch",retry),("original again",first)]):
                if index == 2:
                    with db:
                        db.execute("UPDATE command_answers SET answered_at=answered_at-86400")
                response = _send(op,index)
                if response["type"] == "error":
                    print(label, response["code"], response["message"])
                else:
                    result = response["result"]
                    receipt = result.get("result",result)
                    if index == 0:
                        original = receipt, response["revisions"]
                    print(label,"matches original receipt + revision:",original == (receipt, response["revisions"]))
            print("cumulative steers:", db.execute("SELECT count(*) FROM steers").fetchone()[0])
    finally:
        db.close()
        server.kill()
        server.wait()
        if transport.exists():
            shutil.rmtree(transport)
