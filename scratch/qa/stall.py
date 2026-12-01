import sys, threading, os, statistics
sys.path.insert(0, ".")
from peer import *
SECS = float(sys.argv[1]); label = sys.argv[2]
stop = threading.Event(); res = {"churn_cycles": 0, "churn_timeouts": 0, "reads": [], "read_timeouts": 0, "hello_timeouts": 0, "writes": 0}
holders = []
for i, t in enumerate(TASKS[:4]):   # held Task pages, as Desktop holds them
    p = Peer(f"hold{i}"); p.subscribe("h", get_op(t)); p.subscribe("f", files_op(t)); holders.append(p)
def drain():
    while not stop.is_set():
        for p in holders:
            try: p.recv(0.05)
            except Exception: pass
def churner(k):
    pc = Peer(f"churn{k}"); i = 0
    while not stop.is_set():
        t = TASKS[4 + (i + k) % 4]; i += 1
        pc.subscribe(f"g{i}", get_op(t)); pc.subscribe(f"f{i}", files_op(t)); need = {f"g{i}", f"f{i}"}
        end = time.monotonic() + 10
        while need and time.monotonic() < end:
            m = pc.recv(1)
            if m and m.get("type") in ("reading", "error") and m.get("id") in need: need.discard(m["id"])
        if need: res["churn_timeouts"] += 1; pc = Peer(f"churn{k}")
        else: pc.cancel(f"g{i}"); pc.cancel(f"f{i}"); res["churn_cycles"] += 1
def writer():
    n = 0
    while not stop.is_set():
        for t in TASKS:
            open(f"{WT[t]}/stall-{n % 3}.txt", "w").write(str(n)); res["writes"] += 1
        n += 1; time.sleep(0.02)
def reader():
    j = 0
    while not stop.is_set():
        s = time.monotonic()
        try:
            p = Peer("reader"); p.s.settimeout(10)
        except Exception: res["hello_timeouts"] += 1; continue
        try:
            p.request(f"r{j}", get_op(TASKS[j % 8])); res["reads"].append(time.monotonic() - s)
        except Exception: res["read_timeouts"] += 1
        p.s.close(); j += 1; time.sleep(0.05)
ths = [threading.Thread(target=f, daemon=True) for f in (drain, writer, reader)] + [threading.Thread(target=churner, args=(k,), daemon=True) for k in range(3)]
for th in ths: th.start()
time.sleep(SECS); stop.set(); time.sleep(1)
r = res["reads"]
print(json.dumps({"server": label, "secs": SECS, "churn_cycles": res["churn_cycles"], "churn_timeouts": res["churn_timeouts"], "writes": res["writes"],
  "reads": len(r), "read_p50_ms": r and round(statistics.median(r) * 1000), "read_max_ms": r and round(max(r) * 1000),
  "read_timeouts": res["read_timeouts"], "hello_timeouts": res["hello_timeouts"]}))
for t in TASKS:
    for n in range(3):
        try: os.remove(f"{WT[t]}/stall-{n}.txt")
        except FileNotFoundError: pass
