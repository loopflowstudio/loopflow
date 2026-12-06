#!/usr/bin/env python3
"""Drive real lf processes over loopback SSH, with two isolated stores."""
from concurrent.futures import ThreadPoolExecutor
import getpass
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import signal
import socket
import subprocess as sp
import tempfile
import time

scratch = Path(__file__).resolve().parent
build = scratch.parent.parent / "target/debug/lf"
env_outside = {"PATH": "/usr/bin:/bin:/opt/homebrew/bin", "LANG": "en_US.UTF-8"}
root = Path(tempfile.mkdtemp(prefix="lf-pool-qa-", dir="/private/tmp"))
laptop = root / "laptop"
mini = root / "mini"
local_repo = laptop / "repos/sample"
remote_repo = mini / "repos/sample"
origin = root / "sample.git"
bin_dir = root / "bin"
binary = bin_dir / "lf"
old_binary = Path("/Applications/Loopflow.app/Contents/MacOS/lf")
processes = {}
ssh = None
logs = []
user = getpass.getuser()


def say(message):
    print(message, flush=True)


def run(argv, cwd=root, env=env_outside, expect=0, show=True, timeout=35):
    if show:
        say(f"$ {shlex.join([str(arg) for arg in argv])}")
    result = sp.run(argv, cwd=cwd, env=env, text=True, stdin=sp.DEVNULL,
                    capture_output=True, timeout=timeout)
    if show:
        say(f"[exit {result.returncode}]")
    for value in [result.stdout, result.stderr]:
        if value.strip() and (show or (expect is not None and result.returncode != expect)):
            say(value.rstrip())
    if expect is not None:
        assert result.returncode == expect, result
    return result


def git(cwd, *args, show=False):
    return run(["git", *args], cwd, show=show).stdout.strip()


def home_env(machine):
    return {**env_outside, "HOME": str(machine), "LF_HOME": str(machine / "lf"),
            "LF_BIN": str(binary), "PATH": str(bin_dir) + ":" + env_outside["PATH"],
            "USER": user, "LF_USER_NAME": "Pool QA", "GIT_CONFIG_NOSYSTEM": "1"}


def lf(*args, machine=laptop, expect=0, show=True):
    repo = local_repo if machine == laptop else remote_repo
    return run([binary, *args], repo, home_env(machine), expect=expect, show=show)


def start(name, argv, cwd=root, env=env_outside):
    log = (root / f"{name}.log").open("w")
    logs.append(log)
    child = sp.Popen(argv, cwd=cwd, env=env, stdin=sp.DEVNULL, stdout=log,
                     stderr=log, start_new_session=True)
    processes[name] = child
    return child


def stop(child):
    if child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=4)
        except sp.TimeoutExpired:
            child.kill()
            child.wait(timeout=4)


def eventually(f, seconds=8):
    deadline = time.monotonic() + seconds
    while True:
        result = f()
        if result:
            return result
        if time.monotonic() >= deadline:
            raise AssertionError("condition did not settle")
        time.sleep(0.08)


def init():
    global ssh, port
    for machine in [laptop, mini]:
        (machine / "lf").mkdir(parents=True)
        (machine / "repos").mkdir()
        (machine / "lf/config.yaml").write_text(f"repo_root: {machine}/repos\n")
    bin_dir.mkdir()
    shutil.copy2(build, binary)
    git(root, "init", "--bare", "--initial-branch=main", origin)
    git(root, "clone", origin, local_repo)
    for key, value in [("user.name", "Pool QA"), ("user.email", "qa@example.invalid")]:
        git(local_repo, "config", key, value)
    (local_repo / ".lf/graphs").mkdir(parents=True)
    (local_repo / ".lf/config.yaml").write_text("planning: {provider: git, personal: true}\ngraph: stale\n")
    (local_repo / ".lf/graphs/coverage.yaml").write_text("- loop: plan\n")
    git(local_repo, "add", ".")
    git(local_repo, "commit", "-qm", "Outdated Machine graph")
    git(local_repo, "push", "-q", "origin", "main")
    git(root, "clone", origin, remote_repo)
    for key, value in [("user.name", "Pool QA"), ("user.email", "qa@example.invalid")]:
        git(remote_repo, "config", key, value)
    stale = git(remote_repo, "rev-parse", "HEAD")
    (local_repo / ".lf/config.yaml").write_text("planning: {provider: git, personal: true}\ngraph: coverage\n")
    for name, graph in {
        "coverage": "- cmd: graph show coverage\n- breakpoint: review\n- cmd: graph show coverage\n",
        "fails": "- cmd: graph show no-such-graph\n",
        "park": "- cmd: graph show coverage\n- breakpoint: review\n- cmd: graph show coverage\n",
    }.items():
        (local_repo / f".lf/graphs/{name}.yaml").write_text(graph)
    git(local_repo, "add", ".")
    git(local_repo, "commit", "-qm", "Valid Task graphs")
    git(local_repo, "push", "-q", "origin", "main")
    current = git(local_repo, "rev-parse", "HEAD")

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    for key in ["host", "client"]:
        run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", root / key], show=False)
    (root / "known").write_text(f"[127.0.0.1]:{port} " + (root / "host.pub").read_text())
    config = root / "sshd.conf"
    wrapper = root / "remote"
    wrapper.write_text("#!/bin/sh\ncd " + shlex.quote(str(mini)) + " || exit 1\nexec env -i " +
                       shlex.join([f"{k}={v}" for k, v in home_env(mini).items()]) +
                       ' /bin/bash -c "$SSH_ORIGINAL_COMMAND"\n')
    wrapper.chmod(0o700)
    config.write_text(
        f"Port {port}\nListenAddress 127.0.0.1\nHostKey {root}/host\n"
        f"AuthorizedKeysFile {root}/client.pub\nStrictModes no\n"
        f"PasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\n"
        f"PidFile {root}/sshd.pid\nDisableForwarding yes\n"
        f"ForceCommand {wrapper}\n")
    ssh_client = bin_dir / "ssh"
    ssh_client.write_text(
        "#!/bin/sh\nexec " + shlex.join(["/usr/bin/ssh", "-F", "/dev/null",
        "-o", "ControlPath=none", "-o", "IdentitiesOnly=yes", "-o",
        "StrictHostKeyChecking=yes", "-o", f"UserKnownHostsFile={root}/known",
        "-i", str(root / "client")]) + ' "$@"\n')
    ssh_client.chmod(0o700)
    ssh = start("sshd", ["/usr/sbin/sshd", "-D", "-e", "-f", config])
    route = f"ssh://{user}@127.0.0.1:{port}"
    eventually(lambda: run([ssh_client, route, "true"], expect=None,
                           show=False, timeout=5).returncode == 0)
    def serve(machine):
        start(machine.name, [binary, "server", "run"], machine, home_env(machine))
        eventually(lambda: json.loads(lf("server", "status", machine=machine, show=False).stdout)["ready"])

    serve(mini)
    old_home = {**home_env(laptop), "LF_BIN": str(old_binary)}
    run([old_binary, "--version"], local_repo, old_home)
    run([old_binary, "machine", "self"], local_repo, old_home)
    run([old_binary, "pool", "add", "minis"], local_repo, old_home)
    run([old_binary, "machine", "add", route, "--label", "mini", "--pool", "minis",
         "--cost-usd", "2"], local_repo, old_home)
    run([old_binary, "pool", "list", "--json"], local_repo, old_home)
    serve(laptop)
    lf("pool", "list", "--json")
    assert pool()["ownership"]["slots"] == 1
    assert pool()["ownership"]["cost_usd"] == "2.00"
    lf("pool", "add", "overflow")
    lf("pool", "list")
    return route, stale, current


def task(title):
    out = lf("task", "create", title, "--json", show=False)
    item = json.loads(out.stdout)["task"]
    say(f"$ lf task create {shlex.quote(title)} --json → {item['id']}")
    return item["id"]


def status(task_id, machine=laptop, show=False):
    out = lf("task", "status", task_id, "--json", machine=machine, show=show)
    return json.loads(out.stdout)


def pool():
    return json.loads(lf("pool", "list", "--json", show=False).stdout)[0]["machines"][0]


def restart_ssh(route):
    global ssh
    ssh = start("sshd", ["/usr/sbin/sshd", "-D", "-e", "-f", root / "sshd.conf"])
    eventually(lambda: run([bin_dir / "ssh", route, "true"], expect=None,
                           show=False, timeout=5).returncode == 0)


def acceptance():
    route, stale, current = init()
    lf("--version")
    lf("config", "repo")
    lf("machine", "add", route, "--label", "mini", "--pool", "minis", "--slots", "2",
       "--expires-at", "2099-01-01T00:00:00Z")
    lf("machine", "add", route, "--label", "mini", "--cost-usd", "5")
    lf("machine", "hub", "mini")
    lf("work", "sync")
    lf("pool", "list", "--json")
    assert pool()["ownership"] == {"pool": "minis", "slots": 2, "cost_usd": "5.00",
                                    "expires_at": "2099-01-01T00:00:00Z"}
    first = task("Retry after an invalid graph")
    second = task("Use the default graph from origin")
    third = task("Run after increasing capacity")
    empty = lf("task", "run", first, "coverage", "--pool", "overflow", "--quote", expect=1)
    assert "overflow" in empty.stderr
    assert status(first)["runtime"]["owner"] is None
    failed = lf("task", "run", first, "nonexistent", "--pool", "minis", expect=1)
    assert "now unowned" in failed.stderr, failed
    assert status(first)["runs_on"] is None, status(first)
    assert status(first, mini)["runs_on"] is None, status(first, mini)
    assert pool()["tasks"] == [], pool()
    assert git(remote_repo, "worktree", "list", "--porcelain").count("worktree ") == 1
    lf("pool", "list")
    lf("task", "run", first, "coverage", "--pool", "minis")
    lf("pool", "list")
    lf("task", "run", second, "--pool", "minis")
    lf("pool", "list")
    denied = lf("task", "run", third, "coverage", "--pool", "minis", expect=1)
    assert "no free machine" in denied.stderr and "(2/2)" in denied.stderr
    lf("pool", "slots", "mini", "0", expect=2)
    assert pool()["ownership"]["slots"] == 2
    lf("pool", "slots", "mini", "4294967296", expect=2)
    assert pool()["ownership"]["slots"] == 2
    global ssh
    stop(ssh)
    lf("pool", "slots", "mini", "3")
    assert pool()["ownership"]["slots"] == 3
    restart_ssh(route)
    lf("task", "run", third, "coverage", "--pool", "minis")
    assert set(pool()["tasks"]) == {first, second, third}
    for item in [first, second, third]:
        def at_review():
            info = status(item, mini)
            graph = info["graph"]
            return info if (graph and graph["position"]["kind"] == "breakpoint"
                            and graph["position"]["step"] == "review") else None
        info = eventually(at_review)
        assert info["graph"]["name"] == "coverage", info
        assert git(Path(info["worktree"]), "rev-parse", "HEAD") == current
        say(f"Verified {item} waits at coverage review on origin/main at {current[:10]}")
    assert git(remote_repo, "rev-parse", "HEAD") == stale
    assert (remote_repo / ".lf/graphs/coverage.yaml").read_text() == "- loop: plan\n"
    say(f"Mini default clone still at {stale[:10]} with retired graph")
    lf("pool", "list")
    lf("pool", "slots", "mini", "2")
    assert set(pool()["tasks"]) == {first, second, third}
    lf("pool", "list")
    waitlisted = task("Cannot enter after a capacity shrink")
    denied = lf("task", "run", waitlisted, "coverage", "--pool", "minis", expect=1)
    assert "(3/2)" in denied.stderr

    lf("-b", "task", "run", first)
    lf("work", "sync")
    assert first not in pool()["tasks"]
    assert status(first, mini)["task"]["status"] == "completed"
    lf("pool", "list")

    lf("pool", "slots", "mini", "3")
    broken = task("Keep the slot when a Graph step fails")
    failure = lf("-b", "task", "run", broken, "fails", "--pool", "minis", expect=1)
    assert "no-such-graph" in failure.stderr and "now unowned" not in failure.stderr
    info = status(broken, mini)
    assert info["graph"]["name"] == "fails" and not info["graph"]["position"]["running"]
    assert broken in pool()["tasks"]
    lf("task", "unassign", broken)
    lf("work", "sync")
    assert broken not in pool()["tasks"]

    previous = task("Restore a prior local claim")
    lf("task", "claim", previous)
    local_owner = status(previous)["runtime"]["owner"]["machine"]["id"]
    restored = lf("task", "run", previous, "nonexistent", "--pool", "minis", expect=1)
    assert "ownership restored here" in restored.stderr
    assert status(previous)["runtime"]["owner"]["machine"]["id"] == local_owner
    assert status(previous, mini)["runs_on"]["machine"]["id"] == local_owner
    assert previous not in pool()["tasks"]

    offline = task("Retry a lost launch on the same owner")
    lf("work", "sync")
    stop(ssh)
    failed = lf("task", "run", offline, "coverage", "--pool", "minis", expect=1)
    assert "unreachable" in failed.stderr and "now unowned" not in failed.stderr
    assert f"ssh -o ControlPath=none -- '{route}'" in failed.stderr
    assert offline in pool()["tasks"]
    restart_ssh(route)
    lf("task", "run", offline, "coverage", "--pool", "minis")
    assert offline in pool()["tasks"]

    lf("pool", "slots", "mini", "4")
    racing = [task("Race for the last slot A"), task("Race for the last slot B")]
    with ThreadPoolExecutor(max_workers=2) as both:
        def race(t):
            out = lf("task", "run", t, "coverage", "--pool", "minis", expect=None, show=False)
            say(f"$ lf task run {t} coverage --pool minis [concurrent, exit {out.returncode}]\n"
                + (out.stdout + out.stderr).strip())
            return out
        results = list(both.map(race, racing))
    assert sorted(r.returncode for r in results) == [0, 1], results
    assert any("no free machine" in r.stderr for r in results)
    accepted = {t for (t, r) in zip(racing, results) if r.returncode == 0}
    assert set(pool()["tasks"]) == {second, third, offline} | accepted
    lf("pool", "list")


def cleanup():
    for child in reversed(list(processes.values())):
        stop(child)
    listed = sp.run(["ps", "-axo", "pid=,command="], capture_output=True, text=True,
                    check=True).stdout.splitlines()
    leftovers = []
    for row in listed:
        pid, _, command = row.strip().partition(" ")
        if command.startswith(str(binary) + " "):
            leftovers.append(int(pid))
    for pid in leftovers:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
    for log in logs:
        log.close()
    for machine in [laptop, mini]:
        store = machine / "lf"
        for data in [os.fsencode(store), os.fsencode(store) + b"agent"]:
            path = Path(f"/tmp/lf-ssh-{os.getuid()}-{hashlib.sha256(data).hexdigest()[:16]}")
            if path.is_dir() and not any(path.iterdir()):
                path.rmdir()
    say(f"Stopped QA services and {len(leftovers)} detached lf processes.")


try:
    acceptance()
except BaseException:
    for candidate in sorted(root.glob("*.log")):
        say(f"{candidate.name} (tail):\n" + "\n".join(candidate.read_text().splitlines()[-20:]))
    raise
finally:
    cleanup()
    shutil.rmtree(root)
