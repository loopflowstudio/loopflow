"""Measure Desktop server requests and native layout against disposable store copies."""

from __future__ import annotations

import argparse
import asyncio
import hashlib
import html
import json
import math
import os
import platform
import shlex
import shutil
import socket
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import uuid
from builtins import ExceptionGroup
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, asynccontextmanager, closing, contextmanager, suppress
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Literal

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from benchmarks.server_idle import (  # noqa: E402
    BUDGETS_PATH,
    ServerPeer,
    _check_budgets,
    _measure_phase,
    _wait_ready,
)
from desktop_performance import (  # noqa: E402
    BUILD_COMMAND,
    OPTIMIZED_FLAGS,
    REPO,
    _backup_database,
    _native_command,
    _snapshot,
    _transport_directory,
)

WORK_TREE = dict(kind="work.ls", root=None, depth=None, include_ended=False)
MACHINE_STATE = dict(kind="machine.state", status=None)
MACHINES_STATE = dict(kind="machines.state", status=None)
WRITERS = 6
PTY_STREAMS = 6
WRITE_HZ = 4
QUIET_SECONDS = 35
WRITE_SECONDS = 10
PERSONAL_ROOT = "6a270ff8-8482-5c54-9ba6-23d2786d9769"


@dataclass(frozen=True)
class Metric:
    kind: Literal["echo", "draw", "ack", "count", "server"]
    detail: str
    target: float | None = None
    fixture: str | None = None
    unit: str = "ms"


STEER = "synthetic Session on the copied Machine"
CHECKPOINT = "synthetic single-checkpoint Flow"
STREAMS = f"{PTY_STREAMS} sandboxed local PTYs"
TOGGLE = "local PTY and in-memory transcript, fresh surface on return"
WRITER_LOAD = f"{WRITERS} Session-row writers at {WRITE_HZ} Hz each"
NATIVE_METRICS = {
    "cached_tree_draw": Metric("draw", "cache decode through first tree draw", 100),
    "work_page_switch_draw": Metric("draw", "All Work to Work Page without PTY load", 16),
    "outliner_return_draw": Metric("draw", "Work Page to All Work without an attendance write", 16),
    "streaming_work_switch_draw": Metric("draw", "sidebar switch under output", 16, STREAMS),
    "open_echo_draw": Metric("draw", "Attend through optimistic draw", 16),
    "open_echo_action": Metric("echo", "Attend and check optimistic navigation", 16),
    "close_echo_draw": Metric("draw", "Unattend through optimistic draw", 16),
    "close_echo_action": Metric("echo", "Unattend and check optimistic navigation", 16),
    "steer_echo_action": Metric("echo", "Steer to Sending", 16, STEER),
    "steer_echo_draw": Metric("draw", "Steer through Sending draw", 16, STEER),
    "steer_ack": Metric("ack", "Steer through saved receipt", fixture=STEER),
    "checkpoint_echo_action": Metric("echo", "Checkpoint answer to Sending", 16, CHECKPOINT),
    "checkpoint_echo_draw": Metric("draw", "Checkpoint through Sending draw", 16, CHECKPOINT),
    "checkpoint_ack": Metric("ack", "Checkpoint through accepted receipt", fixture=CHECKPOINT),
    "outliner_scroll_draw": Metric("draw", "one viewport scroll", 16.7),
    "outliner_filter_draw": Metric("draw", "focused Outliner filter edit", 16.7),
    "palette_query_draw": Metric("draw", "⌘K palette query", 16.7),
    "chat_to_tui_draw": Metric("draw", "Chat to TUI including surface creation", 16, TOGGLE),
    "tui_to_chat_draw": Metric("draw", "TUI to waiting Chat", 16, TOGGLE),
    "loaded_chat_to_tui_draw": Metric("draw", "loaded Chat to TUI", 16, TOGGLE),
    "loaded_tui_to_chat_draw": Metric("draw", "TUI to loaded Chat", 16, TOGGLE),
    "toggle_pty_resizes": Metric("count", "redundant size calls after mount", 0, TOGGLE, "calls"),
}
NO_CAPTURE = "screen capture disabled to protect private store content"
UNAVAILABLE = {
    "first_compositor_capture": NO_CAPTURE,
    "outliner_compositor_capture": NO_CAPTURE,
    "presented_frame_echo": "AppKit drawing does not establish presentation time",
    "outliner_frame_cadence": "single actions do not measure consecutive frames",
    "outliner_dropped_frames": "no display frame timestamps",
    "launch_to_first_tree": "the test process is already running at cache decode",
    "attached_session_resizes": "the local fixture launches a new process on return to TUI",
}


@dataclass(frozen=True)
class Machine:
    home: Path
    transport: Path
    log: Path

    @property
    def database(self) -> Path:
        return self.home / ".lf" / "loopflow.db"

    @property
    def ssh_control(self) -> Path:
        # The private per-Home directory used by machine_route::bounded_ssh_args.
        digest = hashlib.sha256(os.fsencode(self.database.parent)).hexdigest()[:16]
        return self.transport.parent / f"lf-ssh-{os.geteuid()}-{digest}"


@dataclass(frozen=True)
class Server:
    socket: Path
    revision: int
    pid: int


@dataclass
class Samples:
    metric: Metric
    values: list[float]
    errors: int = 0
    ceiling: float | None = None

    def p95(self) -> float | None:
        ordered = sorted(self.values)
        return ordered[math.ceil(len(ordered) * 0.95) - 1] if ordered else None

    def columns(self) -> list[str]:
        metric = self.metric
        p95 = self.p95()
        inclusive = metric.unit == "%"

        def limit(value: float | None) -> str:
            if value is None:
                return "—"
            op = "≤" if inclusive else "<"
            return f"{op}{value:g} {metric.unit}"

        latency = ["unavailable"] * 3
        verdict = "unavailable"
        if p95 is not None:
            latency = [
                f"{value:.2f} {metric.unit}"
                for value in (statistics.median(self.values), p95, max(self.values))
            ]
            if self.exceeds_ceiling():
                verdict = "exceeds ceiling"
            elif self.errors:
                verdict = "unavailable"
            elif metric.target is None:
                verdict = "—"
            elif metric.kind == "count":
                verdict = "misses target" if any(self.values) else "meets target"
            elif p95 < metric.target or (inclusive and p95 == metric.target):
                verdict = "meets target"
            else:
                verdict = (
                    "within ceiling, misses target" if self.ceiling is not None else "misses target"
                )
        target = "0 calls" if metric.kind == "count" else limit(metric.target)
        detail = metric.detail
        if metric.fixture:
            detail += f" (synthetic: {metric.fixture})"
        return [
            *latency,
            limit(self.ceiling),
            target,
            str(len(self.values)),
            str(self.errors),
            verdict,
            detail,
        ]

    def exceeds_ceiling(self) -> bool:
        p95 = self.p95()
        if self.ceiling is None or p95 is None:
            return False
        return p95 > self.ceiling if self.metric.unit == "%" else p95 >= self.ceiling


def _copy(source: Path, home: Path, owned: ExitStack) -> Machine:
    store = home / ".lf"
    _snapshot(source, store)
    history = source.with_name("history.db")
    if history.is_file():
        _backup_database(history, store / history.name)
    transport = _transport_directory(store)
    owned.callback(shutil.rmtree, transport, ignore_errors=True)
    machine = Machine(home, transport, home / "server.log")
    machine.ssh_control.mkdir(mode=0o700)
    owned.callback(machine.ssh_control.rmdir)
    return machine


@contextmanager
def _server(binary: Path, machine: Machine, scratch: Path, peer_bin: Path | None = None):
    # The copy can contain recoverable work, absolute paths and recorded PIDs.
    # Deny writes to the source Machine, Git checkouts and external services.
    env = {
        "PATH": f"{peer_bin}:/usr/bin:/bin" if peer_bin else "/usr/bin:/bin",
        "HOME": str(machine.home),
        "TMPDIR": str(machine.home),
        "LF_HOME": str(machine.database.parent),
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_TERMINAL_PROMPT": "0",
        "GIT_ALLOW_PROTOCOL": "file",
    }
    profile = (
        "(version 1)(allow default)(deny signal)(deny file-write*)"
        f"(allow file-write* (subpath {json.dumps(str(scratch))})"
        f" (subpath {json.dumps(str(machine.transport))}))"
        '(allow file-write-data (literal "/dev/null"))'
        "(deny network*)(allow network-bind)"
        '(allow network-inbound (local ip "localhost:*") (local unix-socket))'
        f"(allow network-outbound (remote unix-socket (subpath {json.dumps(str(scratch))}))"
        f" (remote unix-socket (subpath {json.dumps(str(machine.transport))})))"
    )
    with machine.log.open("wb") as log:
        process = subprocess.Popen(
            ["/usr/bin/sandbox-exec", "-p", profile, binary, "server", "run"],
            cwd=machine.home,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=subprocess.STDOUT,
        )
        try:
            socket, revision = _wait_ready(binary, env, process)
            if socket.resolve().parent != machine.transport:
                raise RuntimeError("private server returned an unexpected socket")
            yield Server(socket, revision, process.pid)
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


@contextmanager
def _connect(endpoint: Path, revision: int):
    with closing(ServerPeer(endpoint)) as peer:
        peer.send(
            {
                "type": "hello",
                "revision": revision,
                "min_revision": revision,
                "client": {
                    "kind": "benchmark",
                    "platform": platform.system().lower(),
                    "name": "desktop_latency",
                    "version": "1",
                },
            }
        )
        welcome = peer.receive()
        if welcome["type"] != "welcome":
            raise RuntimeError("Desktop server refused the benchmark handshake")
        yield peer, welcome


@asynccontextmanager
async def _relay(path: Path, destination: Path, rtt_ms: float):
    """Delay each direction by half the RTT, pipelining chunks within a frame."""
    loop = asyncio.get_running_loop()
    delay = rtt_ms / 2000
    connections: set[asyncio.Task] = set()

    async def pump(reader, writer):
        # A bounded time-ordered queue keeps large bodies moving without
        # charging the simulated propagation delay for every read().
        pending: asyncio.Queue = asyncio.Queue(128)

        async def acquire():
            while data := await reader.read(64 * 1024):
                await pending.put((loop.time() + delay, data))
            await pending.put((loop.time() + delay, b""))

        async def transmit():
            while True:
                due, data = await pending.get()
                await asyncio.sleep(max(0, due - loop.time()))
                if not data:
                    writer.write_eof()
                    return
                writer.write(data)
                await writer.drain()

        async with asyncio.TaskGroup() as group:
            group.create_task(acquire())
            group.create_task(transmit())

    async def forward(reader, writer):
        task = asyncio.current_task()
        connections.add(task)
        upstream = None
        try:
            source, upstream = await asyncio.open_unix_connection(destination)
            async with asyncio.TaskGroup() as group:
                group.create_task(pump(reader, upstream))
                group.create_task(pump(source, writer))
        except OSError:
            # Either endpoint may disappear while its partner is still reading.
            pass
        except ExceptionGroup as errors:
            _, unexpected = errors.split(OSError)
            if unexpected:
                raise unexpected
        finally:
            writer.close()
            if upstream:
                upstream.close()
            connections.discard(task)

    relay = await asyncio.start_unix_server(forward, path)
    path.chmod(0o600)
    try:
        yield path
    finally:
        relay.close()
        await relay.wait_closed()
        active = list(connections)
        for connection in active:
            connection.cancel()
        await asyncio.gather(*active, return_exceptions=True)
        path.unlink(missing_ok=True)


def _configure_peer(machine: Machine, machine_id: str, endpoint: Path) -> Path:
    # JSON is valid YAML. The only route available to the copied server goes
    # through this per-run shim into the peer's private socket.
    (machine.database.parent / "config.yaml").write_text(
        json.dumps(
            {
                "machines": {"benchmark-peer": {"id": machine_id}},
                "connections": {machine_id: "benchmark-peer"},
            }
        )
    )
    directory = machine.home / "bin"
    directory.mkdir()
    shim = directory / "ssh"
    shim.write_text(
        "#!/bin/sh\n"
        "for arg do previous=${last:-}; last=$arg; done\n"
        '[ "$previous" = benchmark-peer ] || exit 255\n'
        f"exec /usr/bin/nc -U {shlex.quote(str(endpoint))}\n"
    )
    shim.chmod(0o700)
    return directory


def _subscribe(peer: ServerPeer, operation: dict, name: str) -> dict:
    peer.send(dict(type="subscribe", id=name, operation=operation, resume=None))
    while True:
        message = peer.receive()
        if message.get("type") == "error":
            raise RuntimeError("Desktop subscription failed")
        if message.get("type") == "reading" and message.get("id") == name:
            frame = message["frame"]
            if frame["body"] is None or frame["unavailable"] is not None:
                raise RuntimeError("Desktop subscription unavailable")
            return frame


@contextmanager
def _follow_feed(peer: ServerPeer):
    # Read continuously like ServerLink. Diagnostics travel on a separate
    # connection so timing a counter cannot interrupt subscription delivery.
    count = 0
    stopping = threading.Event()

    def follow():
        nonlocal count
        peer.socket.settimeout(None)
        try:
            while not stopping.is_set():
                message = peer.receive()
                if message["type"] in ("error", "ended"):
                    raise RuntimeError("Desktop feed ended during measurement")
                if message["type"] == "reading":
                    if message["frame"]["unavailable"] is not None:
                        raise RuntimeError("Desktop feed went unavailable during measurement")
                    count += 1
        except (RuntimeError, OSError):
            if not stopping.is_set():
                raise

    with ThreadPoolExecutor(max_workers=1) as executor:
        reader = executor.submit(follow)

        def reading_count() -> int:
            if reader.done():
                reader.result()
            return count

        try:
            yield reading_count
        finally:
            stopping.set()
            with suppress(OSError):
                peer.socket.shutdown(socket.SHUT_RDWR)
            reader.result()


def _prepare_workload(machine: Machine, minimum: int, works: list[dict]) -> str:
    # Pad only the copy. One owned Work receives the reversible Attend/Unattend and
    # serves as the stable parent for the six synthetic writer Session rows.
    work = str(uuid.uuid4())
    now = int(time.time())
    with closing(sqlite3.connect(machine.database, timeout=15)) as db, db:
        added = max(1, minimum - len(works))
        ids = [work, *(str(uuid.uuid4()) for _ in range(added - 1))]
        db.executemany(
            "INSERT INTO tasks(id, parent_task_id, issue_identifier, issue_title, created_at) "
            "VALUES (?, ?, ?, 'Desktop benchmark Work', ?)",
            [(id, PERSONAL_ROOT, f"DESKTOP-BENCH-{i}", now) for i, id in enumerate(ids)],
        )
    return work


def _prepare_native_inputs(machine: Machine, runs: int) -> tuple[str, list[str]]:
    # Park a one-step ephemeral Flow per trial. Answering it exercises the real
    # compare-and-set and advances to the end without starting a worker.
    stop = "Desktop benchmark checkpoint"
    graph = json.dumps(
        {
            "name": "desktop-benchmark",
            "ephemeral": True,
            "steps": [{"Breakpoint": {"name": stop, "sources": [], "returns": None}}],
        }
    )
    checkpoints = [str(uuid.uuid4()) for _ in range(runs)]
    repository = f"repo_{uuid.uuid4().hex}"
    session = f"session_{uuid.uuid4().hex}"
    now = int(time.time())
    with closing(sqlite3.connect(machine.database, timeout=15)) as db, db:
        db.execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES (?,?,1)",
            (repository, str(machine.home)),
        )
        db.execute(
            "INSERT INTO agent_sessions(id,title,title_source,created_at,cwd,input_published) "
            "VALUES (?,'Desktop benchmark Session','human',?,?,0)",
            (session, now, str(machine.home)),
        )
        for work in checkpoints:
            db.execute(
                "INSERT INTO tasks(id,parent_task_id,repository_id,issue_identifier,"
                "issue_title,created_at,updated_at) "
                "VALUES (?,?,?,?,'Desktop benchmark checkpoint',?,?)",
                (work, repository, repository, f"DESKTOP-{work}", now, now),
            )
            run = db.execute(
                "INSERT INTO runs(task_id,graph,step,updated_at) VALUES (?,?,?,?) RETURNING run_id",
                (work, graph, stop, now),
            ).fetchone()[0]
            arrival = json.dumps({"id": str(uuid.uuid4()), "cursor": {"index": 0}})
            db.execute(
                "INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload) "
                "VALUES (?,?,'checkpoint',1,?)",
                (run, now, arrival),
            )
    return session, checkpoints


def _server_log(machine: Machine) -> Path:
    journal = machine.database.parent / "logs" / "lf.log"
    return journal if journal.is_file() else machine.log


def _slow_write_counts(log: Path, steady_start: int) -> tuple[int, int]:
    """Split lock-hold warnings at the byte where the server became ready.

    A pre-migration copy holds the lock once at startup; only holds after that
    point belong to the quiet and writer phases.
    """
    data = log.read_bytes()
    marker = b"held the store write lock"
    return data[:steady_start].count(marker), data[steady_start:].count(marker)


@contextmanager
def _writers(machine: Machine, work: str, facts: dict[str, int]):
    sessions = [f"session_{uuid.uuid4().hex}" for _ in range(WRITERS)]
    with closing(sqlite3.connect(machine.database, timeout=15)) as db, db:
        db.executemany(
            "INSERT INTO agent_sessions(id, title, title_source, created_at, cwd, input_published,"
            " task_id, work_source) VALUES (?, '', 'human', ?, ?, 0, ?, 'declared')",
            [(session, int(time.time()), str(machine.home), work) for session in sessions],
        )

    stop = threading.Event()
    start = threading.Barrier(WRITERS + 1)

    def write(session: str) -> tuple[list[float], int, int]:
        wait_ms = []
        busy = errors = sequence = 0
        with closing(sqlite3.connect(machine.database, timeout=2, isolation_level=None)) as db:
            start.wait(timeout=5)
            while not stop.is_set():
                t0 = time.monotonic()
                try:
                    db.execute("BEGIN IMMEDIATE")
                    wait_ms.append((time.monotonic() - t0) * 1000)
                    sequence += 1
                    db.execute(
                        "UPDATE agent_sessions SET title = ? WHERE id = ?",
                        (f"Desktop benchmark write {sequence}", session),
                    )
                    db.commit()
                except sqlite3.Error as error:
                    db.rollback()
                    if (getattr(error, "sqlite_errorcode", 0) & 0xFF) in (
                        sqlite3.SQLITE_BUSY,
                        sqlite3.SQLITE_LOCKED,
                    ):
                        busy += 1
                    else:
                        errors += 1
                stop.wait(max(0, 1 / WRITE_HZ - (time.monotonic() - t0)))
        return wait_ms, busy, errors

    result = Samples(Metric("server", "BEGIN IMMEDIATE", fixture=WRITER_LOAD), [])
    facts["sqlite_lock_timeouts"] = 0
    with ThreadPoolExecutor(max_workers=WRITERS) as executor:
        futures = [executor.submit(write, session) for session in sessions]
        try:
            start.wait(timeout=5)
            yield result
        finally:
            stop.set()
            for future in futures:
                values, busy, errors = future.result()
                result.values.extend(values)
                result.errors += busy + errors
                facts["sqlite_lock_timeouts"] += busy
            # WorkPage gives Chat the composer when a bound Session exists.
            # Restore the empty benchmark Work before testing its Steer composer.
            with closing(sqlite3.connect(machine.database, timeout=15)) as db, db:
                db.executemany(
                    "DELETE FROM agent_sessions WHERE id = ?", [(id,) for id in sessions]
                )


def _request_samples(
    endpoints: dict[str, Path],
    revision: int,
    work: str,
    detail_work: str,
    runs: int,
    samples: dict[str, Samples],
) -> None:
    requests = [
        ("work_detail", dict(kind="work.show", work_id=detail_work)),
        ("machine_state", MACHINE_STATE),
        ("open_ack", dict(kind="work.attend", work_id=work, attended=True, machine=None)),
        ("close_ack", dict(kind="work.attend", work_id=work, attended=False, machine=None)),
    ]
    with ExitStack() as owned:
        peers = {
            label: owned.enter_context(_connect(path, revision))[0]
            for label, path in endpoints.items()
        }
        for run in range(runs):
            routes = list(peers) if run % 2 == 0 else list(reversed(peers))
            for label in routes:
                for name, operation in requests:
                    detail = {"open_ack": "Attend", "close_ack": "Unattend"}.get(
                        name, operation["kind"]
                    )
                    row = samples.setdefault(
                        f"{name}_{label}",
                        Samples(Metric("server", detail, fixture=WRITER_LOAD), []),
                    )
                    since = time.monotonic()
                    try:
                        write_id = str(uuid.uuid4()) if "attended" in operation else None
                        result = peers[label].request(
                            f"{run}-{name}",
                            operation,
                            idempotency_key=write_id,
                        )
                        if (
                            "attended" in operation
                            and result["execution"]["attended"] != operation["attended"]
                        ):
                            raise RuntimeError("Work did not reach requested state")
                    except (OSError, RuntimeError, KeyError):
                        row.errors += 1
                    else:
                        row.values.append((time.monotonic() - since) * 1000)


def _foundation_temporary_items() -> Path:
    # Foundation ignores TMPDIR when it stages an atomic replacement.
    temp = subprocess.check_output(["getconf", "DARWIN_USER_TEMP_DIR"], text=True).strip()
    items = Path(temp).resolve() / "TemporaryItems"
    items.mkdir(mode=0o700, exist_ok=True)
    return items


def _measure_native(
    root: Path,
    machine: Machine,
    machine_id: str,
    endpoints: dict[str, Path],
    work: str,
    tree: dict,
    fleet: list[dict],
    runs: int,
    samples: dict[str, Samples],
) -> list[str]:
    temporary_items = _foundation_temporary_items()
    session, checkpoints = _prepare_native_inputs(machine, runs * len(endpoints))
    checkpoint_for = iter(checkpoints)
    snapshot = json.dumps(
        {
            "work": tree,
            "machines": {
                row["machine"]: {"label": row["label"], "state": row["reading"]["value"]}
                for row in fleet
                if row["reading"]["kind"] in ("live", "cached")
            },
        },
        ensure_ascii=False,
        separators=(",", ":"),
    )
    limits = json.loads(BUDGETS_PATH.read_text())["desktop_native"]
    rows = {
        route: {
            name: Samples(metric, [], ceiling=limits.get(name))
            for name, metric in NATIVE_METRICS.items()
        }
        for route in endpoints
    }
    for route, metrics in rows.items():
        samples.update({f"{name}_{route}": row for name, row in metrics.items()})

    failures = [
        f"No native measurement for {key}." for key in limits.keys() - NATIVE_METRICS.keys()
    ]
    display = True
    for trial in range(runs):
        routes = list(endpoints) if trial % 2 == 0 else list(reversed(endpoints))
        if not display:
            break
        for route in routes:
            endpoint = endpoints[route]
            directory = root / "native" / route / str(trial)
            directory.mkdir(parents=True)
            process_name = f"lf-desktop-{uuid.uuid4().hex}"
            atomic_temp_prefix = temporary_items / f"NSIRD_{process_name}_"
            (directory / "desktop-snapshot.json").write_text(snapshot)
            (directory / "trial.json").write_text(
                json.dumps(
                    {
                        "socket": str(endpoint),
                        "machine": machine_id,
                        "work": work,
                        "session": session,
                        "checkpointWork": next(checkpoint_for),
                        "terminalCount": PTY_STREAMS,
                        "cachedWorks": len(tree["works"]),
                        "processName": process_name,
                    }
                )
            )
            env = {
                "PATH": "/usr/bin:/bin",
                "LF_HOME": str(directory / "app-home"),
                "LF_BIN": "/bin/false",
                "LF_DESKTOP_MEASUREMENT": str(directory),
                "LOOPFLOW_NATIVE_TESTS": "1",
            }
            try:
                command = _native_command(
                    "DesktopLatencyMeasurement",
                    env,
                    directory,
                    optimized=True,
                    transport=endpoint.parent,
                    atomic_temp_prefix=atomic_temp_prefix,
                )
                process = subprocess.run(
                    command,
                    env=env,
                    cwd=REPO,
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    timeout=75,
                )
                output = json.loads((directory / "result.json").read_text())
                if output["display"] is False:
                    display = False
                    failures.append("Native Desktop measurements unavailable on this display host.")
                    break
                values = output["measurements"]
                if output["display"] is not True or not isinstance(values, dict):
                    raise ValueError("invalid native result")
                if process.returncode:
                    failures.append(f"Native Desktop trial {trial + 1} failed ({route}).")
            except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
                values = {}
                failures.append(
                    f"Native Desktop trial {trial + 1} incomplete "
                    f"({route}, {type(error).__name__})."
                )
            finally:
                for staging in temporary_items.glob(f"{atomic_temp_prefix.name}*"):
                    shutil.rmtree(staging)
            # Keep only known metrics and numeric receipts from the helper.
            for name, row in rows[route].items():
                value = values.get(name)
                if type(value) in (int, float) and math.isfinite(value) and value >= 0:
                    row.values.append(value)

    for route, metrics in rows.items():
        for name, row in metrics.items():
            row.errors = runs - len(row.values)
            if row.errors:
                failures.append(f"{name}_{route} has {len(row.values)} of {runs} samples.")
            if row.exceeds_ceiling():
                failures.append(
                    f"{name}_{route} p95 {row.p95():.2f} ms exceeds <{row.ceiling:g} ms."
                )
            if row.metric.kind == "count" and any(row.values):
                failures.append(f"{name}_{route} observed redundant size calls.")
    return failures


def _measure(
    machine: Machine,
    server: Server,
    root: Path,
    relay: Path | None,
    args: argparse.Namespace,
    samples: dict[str, Samples],
    facts: dict[str, int],
) -> list[str]:
    with _connect(server.socket, server.revision) as (probe, _):
        start = time.monotonic()
        state = _subscribe(probe, MACHINE_STATE, "machine")
        samples["machine_state_first_reading"] = Samples(
            Metric("server", _sql_work(state)),
            [(time.monotonic() - start) * 1000],
        )
    with _connect(server.socket, server.revision) as (feed, _):
        start = time.monotonic()
        tree = _subscribe(feed, WORK_TREE, "tree")
        works = tree["body"]["works"]
        facts["source_active_works"] = len(works)
        samples["work_tree_first_reading"] = Samples(
            Metric("server", _sql_work(tree)),
            [(time.monotonic() - start) * 1000],
        )
        work = _prepare_workload(machine, args.min_works, works)
        facts["active_works"] = len(works) + max(1, args.min_works - len(works))
        detail_work = works[-1]["id"] if works else work
        start = time.monotonic()
        frame = _subscribe(feed, MACHINES_STATE, "fleet")
        samples["fleet_first_reading"] = Samples(
            Metric("server", _sql_work(frame)),
            [(time.monotonic() - start) * 1000],
        )
        live = [
            item["reading"]["value"] for item in frame["body"] if item["reading"]["kind"] == "live"
        ]
        facts["live_machines"] = len(live)
        facts["unreachable_machines"] = len(frame["body"]) - len(live)
        if len(live) != (2 if args.peer_db else 1):
            raise RuntimeError("copied fleet did not produce the expected live Machine readings")
        facts["machine_execution_works"] = sum(len(machine["works"]) for machine in live)
        endpoints = {"local": server.socket}
        if relay is not None:
            endpoints[f"rtt_{args.rtt_ms:g}ms"] = relay

        phases = {}
        violations = []
        steady_log_start = _server_log(machine).stat().st_size
        # Keep the feeds mounted across the fallback period and writer load.
        # A stopped subscription invalidates that phase. Native trials can
        # still mount independently on fresh connections to the same copy.
        try:
            with (
                _follow_feed(feed) as reading_count,
                _connect(server.socket, server.revision) as (diagnostics, _),
            ):
                time.sleep(2)
                phases["quiet"] = _measure_phase(
                    "quiet",
                    server.pid,
                    diagnostics,
                    QUIET_SECONDS,
                    lambda *_: None,
                    reading_count=reading_count,
                )
                with _writers(machine, work, facts) as waits:
                    samples["sqlite_write_lock_wait"] = waits
                    phases["db_writes"] = _measure_phase(
                        "db_writes",
                        server.pid,
                        diagnostics,
                        WRITE_SECONDS,
                        lambda *_: None,
                        reading_count=reading_count,
                    )
                    _request_samples(
                        endpoints, server.revision, work, detail_work, args.runs, samples
                    )
        except (OSError, RuntimeError) as error:
            site = traceback.extract_tb(error.__traceback__)[-1].name
            violations.append(f"Server phases incomplete in {site} ({type(error).__name__}).")
        budgets = json.loads(BUDGETS_PATH.read_text())
        for phase, limits in budgets["desktop_server"].items():
            reading = phases.get(phase)
            detail = (
                ""
                if reading is None
                else (
                    f"{reading['elapsed_s']:.1f}s, {reading['threads']} threads, "
                    f"{reading['spawns']} spawns, {reading['store_opens']} opens, "
                    f"{reading['frames']} subscription frames"
                )
            )
            metric = Metric(
                "server",
                detail,
                budgets["server_idle"][phase]["max_cpu_percent"],
                WRITER_LOAD if phase == "db_writes" else None,
                "%",
            )
            samples[f"server_cpu_{phase}"] = Samples(
                metric,
                [reading["cpu_percent"]] if reading else [],
                errors=int(reading is None),
                ceiling=limits["max_cpu_percent"],
            )
        # Count warnings from both stderr and the resident Machine journal when
        # present, using the latter as the source of truth for server logs.
        facts["startup_slow_write_warnings"], facts["slow_write_warnings"] = _slow_write_counts(
            _server_log(machine), steady_log_start
        )
    violations += _check_budgets(phases, WRITE_SECONDS, "desktop_server")
    if args.native:
        with _connect(server.socket, server.revision) as (seed, welcome):
            # The measured requests above have already made the server read itself.
            machine_id = welcome["machine"]["id"]
            native_tree = _subscribe(seed, WORK_TREE, "native-tree")["body"]
        facts["native_cached_works"] = len(native_tree["works"])
        violations += _measure_native(
            root,
            machine,
            machine_id,
            endpoints,
            work,
            native_tree,
            frame["body"],
            args.runs,
            samples,
        )
    return violations


def _sql_work(frame: dict) -> str:
    work = frame.get("work")
    if not work:
        return "SQL receipt unavailable"
    return f"{work['statements']} SQL statements, {work['rows']} SQL rows"


async def _run(binary: Path, args: argparse.Namespace, samples, facts) -> list[str]:
    with tempfile.TemporaryDirectory(prefix="lf-desktop-", dir="/tmp") as scratch:
        root = Path(scratch).resolve()
        with ExitStack() as servers:
            machine = await asyncio.to_thread(_copy, args.db, root / "primary", servers)
            peer_bin = None
            if args.peer_db:
                peer = await asyncio.to_thread(_copy, args.peer_db, root / "peer", servers)
                peer_server = servers.enter_context(_server(binary, peer, root))
                with _connect(peer_server.socket, peer_server.revision) as (_, welcome):
                    identity = welcome["machine"]
                with closing(sqlite3.connect(machine.database)) as database:
                    local_id = database.execute(
                        "SELECT id FROM machines WHERE is_local = 1"
                    ).fetchone()
                if local_id and local_id[0] == identity["id"]:
                    raise RuntimeError("peer store must have a different Machine identity")
                async with _relay(root / "peer.sock", peer_server.socket, args.rtt_ms) as endpoint:
                    peer_bin = _configure_peer(machine, identity["id"], endpoint)
                    return await _measure_server(
                        binary, machine, root, peer_bin, args, samples, facts
                    )
            return await _measure_server(binary, machine, root, peer_bin, args, samples, facts)


async def _measure_server(binary, machine, root, peer_bin, args, samples, facts) -> list[str]:
    with _server(binary, machine, root, peer_bin) as server:
        facts["wire_revision"] = server.revision
        if not args.rtt_ms:
            return await asyncio.to_thread(
                _measure, machine, server, root, None, args, samples, facts
            )
        async with _relay(root / "desktop.sock", server.socket, args.rtt_ms) as endpoint:
            return await asyncio.to_thread(
                _measure, machine, server, root, endpoint, args, samples, facts
            )


def _report(path: Path, context: str, samples: dict[str, Samples], notes: list[str]) -> None:
    headings = [
        "metric",
        "p50",
        "p95",
        "max",
        "#2164 ceiling",
        "fb32aa target",
        "ok",
        "err",
        "verdict",
        "detail",
    ]
    tables = {
        "UI echo": [],
        "Drawn frames": [],
        "Server & SQLite phases": [],
        "Synthetic fixtures & unavailable observations": [],
    }
    echo, draws, server, other = tables.values()
    fixtures = {}
    for name, row in samples.items():
        section = {"echo": echo, "draw": draws, "server": server}.get(row.metric.kind, other)
        section.append([name, *row.columns()])
        if row.metric.fixture and section is not other:
            fixtures.setdefault(row.metric.fixture, []).append(name)
    for fixture, names in fixtures.items():
        other.append([fixture, "—", "—", "—", "—", "—", "—", "—", "synthetic", ", ".join(names)])
    for name, reason in UNAVAILABLE.items():
        other.append([name, "—", "—", "—", "—", "—", "—", "—", "unavailable", reason])

    print(context)
    fmt = "{:<36} {:>12} {:>12} {:>12} {:>14} {:>14} {:>4} {:>4}  {:<29} {}"
    for title, rows in tables.items():
        print(f"\n{title}")
        print(fmt.format(*headings))
        for row in rows:
            print(fmt.format(*row))
    for note in notes:
        print(note)

    def table_row(row: list[str], tag: str) -> str:
        return "<tr>" + "".join(f"<{tag}>{html.escape(cell)}</{tag}>" for cell in row) + "</tr>"

    path.parent.mkdir(parents=True, exist_ok=True)
    # Each run contributes its own table so different populations and binary
    # versions remain visible in the same report.
    header = "<!doctype html><meta charset='utf-8'><title>Desktop latency</title>\n"
    with path.open("a+", encoding="utf-8", errors="replace") as report:
        report.seek(0)
        first = report.readline(len(header))
        if not first:
            report.write(header)
        elif first != header:
            raise ValueError("report path already contains a different file")
        report.write(f"<section><h2>{html.escape(context)}</h2>\n")
        for title, rows in tables.items():
            report.write(f"<h3>{html.escape(title)}</h3><table>\n")
            report.write(table_row(headings, "th") + "\n")
            for row in rows:
                report.write(table_row(row, "td") + "\n")
            report.write("</table>\n")
        report.write("<ul>\n")
        for note in notes:
            report.write(f"<li>{html.escape(note)}</li>\n")
        report.write("</ul></section>\n")


def _native_protocol_mismatch(binary: Path) -> str | None:
    desktop = json.loads((REPO / "tests/fixtures/dto/server_schema.json").read_text())
    server = json.loads(
        subprocess.check_output([binary, "server", "describe", "--json"], timeout=10)
    )
    desktop_min, desktop_max = desktop["x-min-revision"], desktop["x-revision"]
    server_min, server_max = server["x-min-revision"], server["x-revision"]
    if max(desktop_min, server_min) <= min(desktop_max, server_max):
        return None
    return (
        f"Native Desktop requires Desktop wire revisions {desktop_min}–{desktop_max}; "
        f"selected lf serves {server_min}–{server_max}. Use a matching lf with LOOPFLOW_TEST_LF."
    )


def _version(*command: str) -> str:
    try:
        text = subprocess.check_output(
            command, cwd=REPO, text=True, timeout=10, stderr=subprocess.DEVNULL
        )
        return text.splitlines()[0]
    except (OSError, subprocess.SubprocessError, IndexError):
        return "unavailable"


def _command(args: argparse.Namespace) -> str:
    # Store and output paths can identify private Machines. Retain the flags
    # and numeric parameters necessary to repeat the measurement.
    command = ["uv", "run", "python", "scripts/benchmarks/desktop_latency.py", "--db", "$DB"]
    if args.peer_db:
        command.extend(["--peer-db", "$PEER_DB"])
    command.extend(
        [
            "--runs",
            str(args.runs),
            "--rtt-ms",
            f"{args.rtt_ms:g}",
            "--min-works",
            str(args.min_works),
        ]
    )
    if args.native:
        command.append("--native")
    return " ".join(command + ["--report", "$REPORT"])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", type=Path, default=Path.home() / ".lf" / "loopflow.db")
    parser.add_argument("--peer-db", type=Path)
    parser.add_argument("--rtt-ms", type=float, default=0)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--min-works", type=int, default=0)
    parser.add_argument(
        "--native", action="store_true", help="also build and measure the mounted Desktop window"
    )
    parser.add_argument("--report", type=Path, default=REPO / ".lf/scratch/measure.html")
    args = parser.parse_args()
    if args.runs < 1 or args.min_works < 0 or not math.isfinite(args.rtt_ms) or args.rtt_ms < 0:
        parser.error("--runs must be positive and --min-works and --rtt-ms nonnegative")
    if platform.system() != "Darwin":
        parser.error("the copied Machine runner requires macOS process isolation")
    if any(not path.expanduser().is_file() for path in (args.db, args.peer_db) if path):
        parser.error("a source store is missing")
    override = os.environ.get("LOOPFLOW_TEST_LF")
    candidates = (
        [Path(override).expanduser()]
        if override
        else [
            REPO / "target/release/lf",
            REPO / "target/debug/lf",
        ]
    )
    binary = next((path.resolve() for path in candidates if os.access(path, os.X_OK)), None)
    if binary is None:
        parser.error("build a branch lf or set LOOPFLOW_TEST_LF to its executable")

    samples: dict[str, Samples] = {}
    facts: dict[str, int] = {}
    build = "unavailable"
    try:
        build = subprocess.check_output([binary, "--version"], text=True, timeout=10).strip()
        with binary.open("rb") as stream:
            build += f" (sha256 {hashlib.file_digest(stream, 'sha256').hexdigest()})"
        mismatch = _native_protocol_mismatch(binary) if args.native else None
        if mismatch:
            violations = [mismatch]
        else:
            if args.native:
                subprocess.run(
                    BUILD_COMMAND + OPTIMIZED_FLAGS, cwd=REPO, check=True, stdin=subprocess.DEVNULL
                )
            violations = asyncio.run(_run(binary, args, samples, facts))
    except (
        OSError,
        RuntimeError,
        sqlite3.Error,
        ValueError,
        KeyError,
        subprocess.SubprocessError,
    ) as error:
        # Error payloads, the copied DB and the server logs can contain private
        # paths and prompts. The published measurement records counts only.
        site = traceback.extract_tb(error.__traceback__)[-1].name
        violations = [f"Desktop measurement incomplete in {site} ({type(error).__name__})."]
    context = (
        f"Desktop latency · {datetime.now(timezone.utc).isoformat(timespec='seconds')} · "
        f"head {_version('git', 'rev-parse', 'HEAD')} · {build} · macOS {platform.mac_ver()[0]} · "
        f"{_version('swift', '--version')} · {args.runs} trials · {args.rtt_ms:g} ms RTT"
    )
    if args.native:
        context += " · Swift release"
    notes = [_command(args)]
    if not args.native:
        notes.append(
            "Native responsiveness not measured. This run supports no Desktop responsiveness claim."
        )
    elif not any(row.metric.kind != "server" for row in samples.values()):
        violations.append("Native trial did not start.")
    notes.extend(violations)
    notes.extend(f"{name}: {value}" for name, value in facts.items())
    if args.min_works:
        notes.append("The copied store may include synthetic Works to reach --min-works.")
    try:
        _report(args.report.expanduser(), context, samples, notes)
    except (OSError, ValueError) as error:
        print(f"Could not append the Desktop report ({type(error).__name__}).", file=sys.stderr)
        return 1
    return int(
        bool(violations)
        or any(row.errors for row in samples.values())
        or bool(facts.get("slow_write_warnings"))
    )


if __name__ == "__main__":
    raise SystemExit(main())
