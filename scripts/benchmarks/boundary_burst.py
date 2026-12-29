"""Measure 50 simultaneous hook requests over warm Machine sockets on macOS."""

from __future__ import annotations

import argparse
import json
import math
import selectors
import sqlite3
import subprocess
import sys
import tempfile
import time
import uuid
from contextlib import ExitStack, closing
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from benchmarks.desktop_latency import _connect, _copy, _server
from benchmarks.server_idle import ServerPeer, _clean_env

SESSIONS = 50


def _seed(binary: Path, home: Path) -> Path:
    home.mkdir()
    for command in (["git", "init", "-q"], [binary, "work", "create", "Benchmark", "--json"]):
        subprocess.run(
            command,
            cwd=home,
            env=_clean_env(home),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            check=True,
        )
    return home / ".lf/loopflow.db"


def _sessions(database: Path, home: Path) -> list[dict]:
    operations = []
    with closing(sqlite3.connect(database)) as db, db:
        for _ in range(SESSIONS):
            session = f"session_{uuid.uuid4().hex}"
            process = str(uuid.uuid4())
            capability = uuid.uuid4().hex
            db.execute(
                """INSERT INTO agent_sessions
                   (id,title,title_source,created_at,cwd,repo,input_published,provider,
                    agent_process_id,provider_thread,fence_locator)
                   VALUES (?,'Benchmark','human',unixepoch(),?,?,0,'claude',?,?,?)""",
                (session, str(home), str(home), process, session, session),
            )
            db.execute(
                "INSERT INTO steer_adapters(agent_process_id,capability,created_at,activated_at) "
                "VALUES (?,?,unixepoch(),unixepoch())",
                (process, capability),
            )
            db.execute(
                "INSERT INTO session_activity(session_id,agent_process_id,observed_at,open_tools,"
                "pending_input,yielded) VALUES (?,?,unixepoch(),0,0,0)",
                (session, process),
            )
            delivery = home / f"{session}.json"
            delivery.write_text(json.dumps(dict(repo=str(home), home=str(home), references=[])))
            operations.append(
                dict(
                    kind="session.boundary",
                    moment="tool",
                    delivery=str(delivery),
                    adapter=dict(session=session, agent_process_id=process, capability=capability),
                    callback=dict(hook_event_name="PostToolUse", session_id=session),
                    gap=None,
                    printed=[],
                    inbox=None,
                )
            )
    return operations


def _operation(name: str, hook: dict, trial: int) -> dict:
    session = hook["adapter"]["session"]
    if name == "steer.preview":
        return dict(kind=name, machine=None, target=dict(kind="session", session_id=session))
    if name == "work.ls":
        return dict(kind=name, root=None, depth=0, include_ended=False)
    if name == "inbox":
        return dict(hook, inbox={"claude": f"{session}-{trial}"})
    return hook


def _burst(peers: list[ServerPeer], operations: list[dict]) -> tuple[list[float], float, int]:
    # Serialize before starting the clock. Send all requests before reading
    # any answers, then time each socket in readiness order.
    packets = [
        json.dumps(dict(type="request", id=str(i), operation=op, idempotency_key=None)).encode()
        + b"\n"
        for i, op in enumerate(operations)
    ]
    before = peers[0].diagnostics("before")["store_opens"]
    with selectors.DefaultSelector() as ready:
        for i, peer in enumerate(peers):
            ready.register(peer.socket, selectors.EVENT_READ, i)
        sent = []
        samples = []
        for peer, packet in zip(peers, packets, strict=True):
            sent.append(time.perf_counter())
            peer.socket.sendall(packet)
        while len(samples) < len(peers):
            events = ready.select(timeout=10)
            if not events:
                raise TimeoutError("missing Machine response")
            for key, _ in events:
                reply = peers[key.data].receive()
                end = time.perf_counter()
                if reply["type"] != "response" or reply["id"] != str(key.data):
                    raise RuntimeError(
                        f"unexpected Machine reply: {reply.get('message', reply['type'])}"
                    )
                samples.append((end - sent[key.data]) * 1000)
                ready.unregister(key.fileobj)
    opens = peers[0].diagnostics("after")["store_opens"] - before
    return samples, (end - sent[0]) * 1000, opens


def _measure(binary: Path, source: Path, scratch: Path, label: str, rounds: int) -> None:
    with ExitStack() as owned:
        machine = _copy(source, scratch / label, owned)
        hooks = _sessions(machine.database, machine.home)
        server = owned.enter_context(_server(binary, machine, scratch))
        peers = [owned.enter_context(_connect(server.socket, server.revision))[0] for _ in hooks]
        # Diagnostics count the whole server, including startup recovery on a copy.
        initial = peers[0].diagnostics("initial")["store_opens"]
        time.sleep(2)
        settled = peers[0].diagnostics("settled")["store_opens"]
        print(f"{label} initial_opens={initial} startup_2s_opens={settled - initial}", flush=True)
        for name in ["PostToolUse", "inbox", "steer.preview", "work.ls"]:
            samples, walls, opens = [], [], []
            for trial in range(-1, rounds + 1):
                operations = [_operation(name, hook, trial) for hook in hooks]
                if trial == -1:
                    single = _burst(peers[:1], operations[:1])[0][0]
                    continue
                times, wall, delta = _burst(peers, operations)
                if name == "inbox":
                    with closing(sqlite3.connect(machine.database)) as db:
                        for op in operations:
                            saved = db.execute(
                                "SELECT agent_inbox FROM agent_sessions WHERE id=?",
                                (op["adapter"]["session"],),
                            ).fetchone()
                            if saved != (op["inbox"]["claude"],):
                                raise RuntimeError("boundary did not persist the new inbox")
                if trial == 0:
                    warmup = delta
                    continue
                samples.extend(times)
                walls.append(wall)
                opens.append(delta)
            samples.sort()
            p50, p95, p99 = [samples[math.ceil(len(samples) * q) - 1] for q in (0.5, 0.95, 0.99)]
            print(
                f"{label} {name} n={len(samples)} single={single:.2f} "
                f"p50={p50:.2f} p95={p95:.2f} p99={p99:.2f} "
                f"wall_ms={[round(w, 2) for w in walls]} warmup_opens={warmup} opens={opens}",
                flush=True,
            )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--copy-store", type=Path, help="also benchmark a sandboxed SQLite backup")
    parser.add_argument("--rounds", type=int, default=5)
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    binary = args.binary.resolve()
    with tempfile.TemporaryDirectory(prefix="lf-burst-", dir="/tmp") as tmp:
        scratch = Path(tmp).resolve()
        _measure(binary, _seed(binary, scratch / "seed"), scratch, "seeded", args.rounds)
        if args.copy_store:
            _measure(binary, args.copy_store.resolve(), scratch, "copy", args.rounds)


if __name__ == "__main__":
    main()
