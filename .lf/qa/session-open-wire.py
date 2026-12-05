# session-open-wire.py <socket> <request-json>: send the Desktop hello, then one request; print replies with timings.
import json, socket, sys, time
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1])
hello = {"type":"hello","revision":15,"min_revision":10,"client":{"kind":"desktop","platform":"macos","name":"Loopflow","version":"0.15.1"}}
s.sendall((json.dumps(hello)+"\n").encode() + (sys.argv[2]+"\n").encode())
t0 = time.time(); buf = b""; s.settimeout(30)
while True:
    d = s.recv(65536)
    if not d: break
    buf += d
    while b"\n" in buf:
        line, buf = buf.split(b"\n", 1)
        print("%.2f %s" % (time.time()-t0, line.decode()[:300]), flush=True)
        m = json.loads(line)
        if m.get("type") in ("response", "error") and m.get("id") == "open-1": sys.exit(0)
