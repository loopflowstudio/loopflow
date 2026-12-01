import sys, threading, os, subprocess, statistics
sys.path.insert(0, ".")
from peer import *
PID = int(open("/tmp/lf-qa-1136/server.pid").read())
def threads(): return len(subprocess.check_output(["ps", "-M", "-p", str(PID)], text=True).strip().splitlines()) - 1
A = TASKS[0]; others = TASKS[1:7]
log = []
def note(**k): k["t"] = round(time.monotonic() - T0, 3); log.append(k); print(json.dumps(k), flush=True)
T0 = time.monotonic()
dirty = lambda m: m.get("type") == "reading" and m.get("id") == "a" and m["frame"]["body"]
pa = Peer("holder-a")
pa.subscribe("a", get_op(A), ["row.condition.local_progress.dirty"])
m, _ = pa.until(lambda m: m.get("type") == "reading", 20); note(step="a-first", body=m["frame"]["body"])
time.sleep(5)
note(step="threads-idle", threads=threads())
# S1: parked edit
f = f"{WT[A]}/qa-edit.txt"
t = time.monotonic(); open(f, "w").write("x\n")
m, _ = pa.until(lambda m: m.get("type") == "reading", 15); note(step="s1-dirty-after-write", secs=round(time.monotonic()-t, 2), body=m and m["frame"]["body"])
time.sleep(4)
t = time.monotonic(); os.remove(f)
m, _ = pa.until(lambda m: m.get("type") == "reading", 15); note(step="s1-clean-after-remove", secs=round(time.monotonic()-t, 2), body=m and m["frame"]["body"])
time.sleep(4)
# S2: churn on other checkouts while A writes once and readers measure
stop = threading.Event(); lat = {"hello": [], "task.get req": []}; churn = {"cycles": 0, "open_secs": []}; maxthreads = [0]
def churner():
    pc = Peer("churn"); i = 0
    while not stop.is_set():
        t = others[i % len(others)]; i += 1; s = time.monotonic()
        pc.subscribe(f"g{i}", get_op(t)); pc.subscribe(f"f{i}", files_op(t))
        need = {f"g{i}", f"f{i}"}
        while need:
            m = pc.recv(20)
            if m is None: raise TimeoutError("churn open")
            if m.get("type") in ("reading", "error") and m.get("id") in need: need.discard(m["id"])
        churn["open_secs"].append(time.monotonic() - s)
        pc.cancel(f"g{i}"); pc.cancel(f"f{i}"); churn["cycles"] += 1
def reader():
    j = 0
    while not stop.is_set():
        s = time.monotonic(); p = Peer("reader"); lat["hello"].append(time.monotonic() - s)
        s = time.monotonic(); r = p.request(f"r{j}", get_op(TASKS[7])); lat["task.get req"].append(time.monotonic() - s); j += 1
        assert r["type"] == "response", r
        p.s.close(); maxthreads[0] = max(maxthreads[0], threads()); time.sleep(0.1)
ths = [threading.Thread(target=churner, daemon=True), threading.Thread(target=reader, daemon=True)]
for th in ths: th.start()
time.sleep(5)
t = time.monotonic(); open(f, "w").write("during churn\n")
m, seen = pa.until(lambda m: m.get("type") == "reading", 15); note(step="s2-dirty-during-churn", secs=round(time.monotonic()-t, 2), body=m and m["frame"]["body"])
time.sleep(6); stop.set()
for th in ths: th.join(30)
q = lambda xs: {"n": len(xs), "median_ms": round(statistics.median(xs)*1000), "max_ms": round(max(xs)*1000)}
note(step="s2-churn", cycles=churn["cycles"], open=q(churn["open_secs"]), hello=q(lat["hello"]), task_get_request=q(lat["task.get req"]), max_threads=maxthreads[0])
os.remove(f)
m, _ = pa.until(lambda m: m.get("type") == "reading", 15); note(step="s2-clean-after-churn", body=m and m["frame"]["body"])
time.sleep(5); note(step="threads-after", threads=threads())
json.dump(log, open("churn.json", "w"), indent=1)
