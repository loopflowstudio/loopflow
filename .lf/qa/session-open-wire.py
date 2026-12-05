"""Send one Session open request and print the server's replies with timings."""

import json
import socket
import sys
import time

HELLO = {
    "type": "hello",
    "revision": 15,
    "min_revision": 10,
    "client": {"kind": "desktop", "platform": "macos", "name": "Loopflow", "version": "0.15.1"},
}


def main() -> None:
    if len(sys.argv) != 3:
        sys.exit(f"usage: {sys.argv[0]} <socket> <request-json>")
    socket_path, payload = sys.argv[1:]
    request = json.loads(payload)
    request_id = request["id"]
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(30)
        connection.connect(socket_path)
        start = time.monotonic()
        connection.sendall(f"{json.dumps(HELLO)}\n{json.dumps(request)}\n".encode())
        with connection.makefile(encoding="utf-8") as replies:
            for line in replies:
                print(f"{time.monotonic() - start:.2f} {line.rstrip()[:300]}", flush=True)
                message = json.loads(line)
                if message.get("id") == request_id and message["type"] in ("response", "error"):
                    return
    sys.exit(f"connection closed before the reply to {request_id}")


if __name__ == "__main__":
    main()
