import sys, os
sys.path.insert(0, ".")
from peer import *
C = TASKS[2]; p2 = Peer("live-delete")
p2.subscribe("c", files_op(C)); m, _ = p2.until(lambda m: m.get("type") == "reading", 20)
def collect(sec):
    fr = []; end = time.monotonic() + sec
    while time.monotonic() < end:
        m = p2.recv(end - time.monotonic())
        if m: fr.append(m)
    return [(m["type"], (m.get("frame") or {}).get("body", {}).get("checkout") if m["type"] == "reading" else m) for m in fr]
os.rename(WT[C], WT[C] + ".aside"); print("aside:", collect(5))
os.rename(WT[C] + ".aside", WT[C]); print("back:", collect(5))
s = time.monotonic(); open(f"{WT[C]}/back.txt", "w").write("x")
m, _ = p2.until(lambda m: m.get("type") == "reading", 10); print("edit after move back:", round(time.monotonic() - s, 2), m is not None)
os.remove(f"{WT[C]}/back.txt")
