import json, select, socket, time
SOCK = "/private/tmp/lf-501-fb4006fcdba45b62/machine.sock"
HOME = "/tmp/lf-qa-1136/home"
TASKS = open(f"{HOME}/tasks.txt").read().split()
WT = {t: f"{HOME}/wt-{c}" for t, c in zip(TASKS, "abcdefgh")}

class Peer:
    def __init__(self, name="qa"):
        self.s = socket.socket(socket.AF_UNIX); self.s.settimeout(30); self.s.connect(SOCK); self.buf = b""
        self.send({"type": "hello", "revision": 11, "min_revision": 10,
                   "client": {"kind": "desktop", "platform": "macos", "name": name, "version": "0.16.0"}})
        m = self.recv(); assert m["type"] == "welcome", m
    def send(self, m): self.s.sendall(json.dumps(m).encode() + b"\n")
    def recv(self, timeout=30):
        end = time.monotonic() + timeout
        while b"\n" not in self.buf:
            left = end - time.monotonic()
            if left <= 0: return None
            r, _, _ = select.select([self.s], [], [], left)
            if not r: return None
            d = self.s.recv(1 << 20)
            if not d: raise RuntimeError("closed")
            self.buf += d
        line, self.buf = self.buf.split(b"\n", 1)
        return json.loads(line)
    def subscribe(self, sid, op, select_=None):
        self.send({"type": "subscribe", "id": sid, "operation": op, "select": select_, "resume": None, "sender": None})
    def cancel(self, sid): self.send({"type": "cancel", "id": sid})
    def request(self, rid, op):
        self.send({"type": "request", "id": rid, "operation": op, "select": None, "sender": None, "request_id": None})
        while True:
            m = self.recv()
            if m is None: raise TimeoutError(rid)
            if m.get("id") == rid and m["type"] in ("response", "error"): return m
    def until(self, pred, timeout):
        end = time.monotonic() + timeout; seen = []
        while time.monotonic() < end:
            m = self.recv(end - time.monotonic())
            if m is None: break
            seen.append((time.monotonic(), m))
            if pred(m): return m, seen
        return None, seen
def get_op(t): return {"kind": "task.get", "directory": WT[t], "issue": t}
def files_op(t): return {"kind": "task.files.watch", "issue": t}
