import sys, os, shutil, subprocess
sys.path.insert(0, ".")
from peer import *
T0 = time.monotonic(); log = []
def note(**k): k["t"] = round(time.monotonic() - T0, 3); log.append(k); print(json.dumps(k)[:600], flush=True)
B = TASKS[1]; root = WT[B]
p = Peer("files")
p.subscribe("f", files_op(B))
first, _ = p.until(lambda m: m.get("type") in ("reading", "error"), 20); note(step="first", msg=first)
def frames(window):
    out = []; end = time.monotonic() + window
    while True:
        m = p.recv(max(0, end - time.monotonic()))
        if m is None: return out
        out.append((round(time.monotonic() - T0, 2), m))
def act(name, fn, window=3):
    s = time.monotonic(); fn(); fr = frames(window)
    note(step=name, frames=len(fr), first_after=fr and round(fr[0][0] - (s - T0), 2), kinds=[m["type"] for _, m in fr],
         revisions=[m["frame"]["body"]["revision"][:8] if m["type"] == "reading" else m for _, m in fr])
act("create file", lambda: open(f"{root}/new.txt", "w").write("a"))
act("edit tracked file", lambda: open(f"{root}/README.md", "a").write("more\n"))
act("write scratch page", lambda: (os.makedirs(f"{root}/scratch", exist_ok=True), open(f"{root}/scratch/x.page.html", "w").write("<p>x</p>")))
act("git commit", lambda: subprocess.run(["git", "-C", root, "commit", "-qam", "edit"], check=True))
def burst():
    d = f"{root}/burst"; os.makedirs(d)
    for i in range(6000): open(f"{d}/f{i}.txt", "w").write(str(i))
act("burst 6000 files", burst, 5)
act("single edit after burst", lambda: open(f"{root}/new.txt", "a").write("b"))
act("remove burst", lambda: shutil.rmtree(f"{root}/burst"), 5)
note(step="scratch pages now", body=None)
p.cancel("f")
# S4 missing checkout at open, then restored
H = TASKS[7]; hroot = WT[H]
os.rename(hroot, hroot + ".aside")
q = Peer("missing")
q.subscribe("h", files_op(H)); m, _ = q.until(lambda m: m.get("type") in ("reading", "error", "ended"), 20); note(step="files.watch on missing checkout", msg=m)
q.subscribe("hg", get_op(H)); m, _ = q.until(lambda m: m.get("type") in ("reading", "error") and m.get("id") == "hg", 20)
note(step="task.get on missing checkout", msg=m and (m["type"], m.get("frame", {}).get("body", {}).get("row", {}).get("condition", {}).get("local_progress") if m["type"] == "reading" else m))
os.rename(hroot + ".aside", hroot)
r = q.recv(5); note(step="after restore, pending frames", msg=r and (r["type"], r.get("id")))
q.subscribe("h2", files_op(H)); m, _ = q.until(lambda m: m.get("type") in ("reading", "error") and m.get("id") == "h2", 20); note(step="files.watch after restore", msg=m)
s = time.monotonic(); open(f"{hroot}/after.txt", "w").write("x")
m, _ = q.until(lambda m: m.get("type") == "reading" and m.get("id") == "h2", 10); note(step="edit after restore", secs=round(time.monotonic() - s, 2), ok=m is not None)
os.remove(f"{hroot}/after.txt")
# delete checkout under a live watch
p2 = Peer("live-delete"); C = TASKS[2]
p2.subscribe("c", files_op(C)); m, _ = p2.until(lambda m: m.get("type") == "reading", 20)
os.rename(WT[C], WT[C] + ".aside")
fr = []; end = time.monotonic() + 6
while time.monotonic() < end:
    m = p2.recv(end - time.monotonic())
    if m: fr.append(m)
note(step="checkout moved aside under live watch", frames=[(m["type"], m.get("frame", {}).get("unavailable") if m["type"] == "reading" else m) for m in fr][:6], count=len(fr))
os.rename(WT[C] + ".aside", WT[C])
fr = []; end = time.monotonic() + 6
while time.monotonic() < end:
    m = p2.recv(end - time.monotonic())
    if m: fr.append(m)
note(step="moved back", frames=[(m["type"], (m.get("frame") or {}).get("body", {}).get("revision", "")[:8] if m["type"] == "reading" else m) for m in fr][:6], count=len(fr))
s = time.monotonic(); open(f"{WT[C]}/back.txt", "w").write("x")
m, _ = p2.until(lambda m: m.get("type") == "reading", 10); note(step="edit after move back", secs=round(time.monotonic() - s, 2), ok=m is not None)
os.remove(f"{WT[C]}/back.txt")
json.dump(log, open("files.json", "w"), indent=1)
