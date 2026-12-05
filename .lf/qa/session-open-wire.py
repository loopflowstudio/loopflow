"""Send one Session open request and print the server's replies with timings."""

import json
import socket
import sys
import time
from pathlib import Path


def _hello() -> dict:
    schema_path = Path(__file__).resolve().parents[2] / "tests/fixtures/dto/server_schema.json"
    schema = json.loads(schema_path.read_text(encoding="utf-8"))
    return {
        "type": "hello",
        "revision": schema["x-revision"],
        "min_revision": schema["x-min-revision"],
        "client": {"kind": "desktop", "platform": "macos", "name": "Session QA", "version": "0"},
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
        connection.sendall(f"{json.dumps(_hello())}\n{json.dumps(request)}\n".encode())
        with connection.makefile(encoding="utf-8") as replies:
            for line in replies:
                print(f"{time.monotonic() - start:.2f} {line.rstrip()[:300]}", flush=True)
                message = json.loads(line)
                if message.get("id") == request_id and message["type"] in ("response", "error"):
                    return
    sys.exit(f"connection closed before the reply to {request_id}")


if __name__ == "__main__":
    main()
