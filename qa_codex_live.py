"""Drive the actual debug lf and Codex. No events or database rows are injected."""
import json
import os
import re
import signal
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / ".lf/scratch/qa-evidence"
OUT.mkdir(exist_ok=True)
LF = ROOT / "target/debug/lf"

def ps():
    output = subprocess.check_output(["ps", "-axo", "pid=,ppid=,command="], text=True)
    return [(int(pid), int(ppid), cmd) for pid, ppid, cmd in
            [line.split(None, 2) for line in output.splitlines() if line.strip()]]

def children(parent, listing):
    found = {parent}
    while True:
        more = found | {pid for pid, ppid, _ in listing if ppid in found}
        if more == found:
            return [(pid, cmd) for pid, _, cmd in listing if pid in found and pid != parent]
        found = more

def read_table(path, sql):
    if not path.is_file():
        return []
    try:
        with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=.1) as db:
            return db.execute(sql).fetchall()
    except sqlite3.OperationalError:
        return []

def scenario(case, label):
    base = OUT / label
    base.mkdir()
    repo = base / "repo"
    home = base / "lf-home"
    repo.mkdir()
    home.mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith("LF_")
           and k not in ("CODEX_HOME", "RUST_LOG", "TMPDIR")}
    env.update(LF_HOME=str(home), GIT_CONFIG_GLOBAL="/dev/null",
               GIT_CONFIG_NOSYSTEM="1", PATH=str(LF.parent) + os.pathsep + env["PATH"])
    scratch = Path("/tmp") / f"lf1282-{os.getpid()}"
    scratch.mkdir(exist_ok=True)
    env["TMPDIR"] = str(scratch)
    if case == "signed-out":
        codex_home = base / "codex-home"
        codex_home.mkdir()
        (codex_home / "config.toml").write_text('cli_auth_credentials_store = "file"\n')
        env["CODEX_HOME"] = str(codex_home)
    agents = "codex:gpt-6.2-sol, claude:sonnet" if case == "fallback" else "codex:gpt-6.2-sol"
    if case == "fallback-model":
        agents += ", codex:gpt-6.2-astra"
    (home / "config.yaml").write_text(f"agents: [{agents}]\n")
    (repo / ".lf/graphs").mkdir(parents=True)
    (repo / ".lf/skills").mkdir()
    (repo / ".lf/graphs/check-recovery.yaml").write_text("- answer-qa\n")
    (repo / ".lf/skills/answer-qa.md").write_text(
        "Do not modify any files. Run a single short shell command to read marker.txt. "
        "Reply with just its contents. If recovering after an interrupted turn, "
        "read marker.txt again and reply with just its contents.\n")
    (repo / "marker.txt").write_text("QA_OK\n")
    def git(*args):
        subprocess.run(["git", "-C", str(repo), *args], env=env,
                       stdout=subprocess.DEVNULL, check=True)
    git("init", "-q")
    git("config", "user.name", "Loopflow QA")
    git("config", "user.email", "qa@example.invalid")
    git("add", ".")
    git("commit", "-qm", "Set up disposable QA Graph")
    args = [str(LF), "graph", "check-recovery", "--batch"]
    cut_max = {"recover": 1, "fallback": 5, "interrupt": 1, "recover-prompt": 1, "fallback-model": 5}.get(case, 0)
    if case == "signed-out":
        args = [str(LF), "-b", "-a", "codex:gpt-6.2-sol", ":", "Reply only with QA_OK"]
    if case == "recover-prompt":
        args = [str(LF), "-b", "-a", "codex:gpt-6.2-sol", ":",
                "Reply with this code only: LOOPFLOW_COPPER_91253. Do not run tools."]
    history = home / "history.db"
    turns_sql = ("select provider,provider_thread,provider_turn,status from turns "
                 "where started_at is not null order by started_at,id")
    cuts = []
    seen = {}
    stopped_on_usage_wait = False
    started = time.monotonic()
    with (base / "stdout").open("w") as stdout, (base / "stderr").open("w") as stderr:
        run = subprocess.Popen(args, cwd=repo, env=env, stdin=subprocess.DEVNULL,
                               stdout=stdout, stderr=stderr, start_new_session=True)
        try:
            while run.poll() is None and time.monotonic() - started < 125:
                listing = ps()
                mine = children(run.pid, listing)
                seen.update(mine)
                servers = [(pid, cmd) for pid, cmd in mine
                           if "codex" in cmd and " app-server --listen unix://" in cmd]
                turns = read_table(history, turns_sql)
                active = [row for row in turns if row[0] == "codex" and row[-1] in (None, "running")]
                if cut_max > len(cuts) and active:
                    turn = active[-1][1:3]
                    eligible = [pid for pid, _ in servers if pid not in {cut["pid"] for cut in cuts}]
                    if eligible and turn not in {tuple(cut["thread_turn"]) for cut in cuts}:
                        pid = eligible[-1]
                        if case == "interrupt":
                            run.send_signal(signal.SIGINT)
                        else:
                            os.kill(pid, signal.SIGKILL)
                        cuts.append({"pid": pid, "thread_turn": turn,
                                     "at_s": round(time.monotonic() - started, 2)})
                log = home / "logs/lf.log"
                if (case == "fallback" and log.is_file()
                    and "waiting for the usage limit to clear agent=claude:" in log.read_text()):
                    stopped_on_usage_wait = True
                    run.send_signal(signal.SIGINT)
                    run.wait(timeout=6)
                    break
                time.sleep(.06 if cut_max else .2)
            timed_out = run.poll() is None
        finally:
            if run.poll() is None:
                run.send_signal(signal.SIGINT)
                try:
                    run.wait(timeout=6)
                except subprocess.TimeoutExpired:
                    run.kill()
                    run.wait(timeout=5)
            # Only reap PIDs observed as descendants of this invocation whose
            # command still matches. Report anything left even if removable.
            remains = [pid for pid, _, cmd in ps() if seen.get(pid) == cmd]
            for pid in remains:
                try:
                    os.kill(pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
    logins = subprocess.run([str(LF), "machine", "logins", "--json"], cwd=repo, env=env,
                            text=True, capture_output=True, timeout=30)
    codex_login = None
    if logins.returncode == 0:
        row = next((r for r in json.loads(logins.stdout) if r["provider"] == "codex"), None)
        codex_login = {k: row[k] for k in ("state", "refused")} if row else None
    remaining_pids = [pid for pid, _, cmd in ps() if seen.get(pid) == cmd]
    evidence = {
        "case":case, "seconds":round(time.monotonic() - started, 2),
        "exit":run.returncode, "timed_out":timed_out, "cuts":cuts,
        "stopped_on_usage_wait":stopped_on_usage_wait,
        "turns":read_table(history, turns_sql),
        "codex_login":codex_login, "logins_exit":logins.returncode,
        "rows":read_table(home / "loopflow.db",
                         "select provider,reason from agent_limit_recoveries"),
        "leftover_pids":remaining_pids,
        "repo_clean":not subprocess.check_output(["git","status","--porcelain"], cwd=repo, env=env),
    }
    (base / "evidence.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps(evidence), flush=True)
    try:
        scratch.rmdir()
    except OSError:
        pass

scenario(sys.argv[1], sys.argv[-1])
