"""Native clients that expose the exact opening input and report its acceptance."""

import json
import os
import subprocess
import sys
from pathlib import Path


provider = Path(sys.argv[1]).name
args = sys.argv[2:]
home = Path(os.environ["LF_HOME"])
if args == ["--version"]:
    print("2.1.302")
    sys.exit()


def option(flag):
    return args[args.index(flag) + 1]


with (home / "launches").open("a") as launches:
    print(f"{os.getpid()}:{os.environ['LF_CAPTURE_KEY']}:", file=launches)

if os.environ.get("LF_LAUNCH_STEERS"):
    hook = [os.environ["LF_BIN"], "__context-block"]
    if provider == "claude":
        text = sys.stdin.read()
        thread = option("--session-id")
        subprocess.run(
            hook + ["--moment", "start"],
            text=True,
            check=True,
            input=json.dumps({
                "session_id": thread, "hook_event_name": "SessionStart", "source": "startup",
            }),
        )
        event = "UserPromptSubmit"
        hook += ["--moment", "tool"]
    elif provider == "pi":
        text = args[-1]
        thread = str(home / "new-pi.jsonl")
        event = "PiSteer"
        hook += ["--moment", "steer"]
    else:
        text = option("--prompt")
        thread = option("--session")
        event = "OpenCodeMessagesTransform"
        url = json.loads(os.environ["OPENCODE_CONFIG_CONTENT"])["plugins"][-1]
        plugin = Path(url.removeprefix("file://")) / "index.js"
        line = plugin.read_text().splitlines()[1]
        delivery = json.loads(line.removeprefix("const delivery = ").removesuffix(";"))
        hook += ["--moment", "steer", "--delivery", delivery]
    (home / "opening-input").write_text(text)
    subprocess.run(
        hook,
        text=True,
        check=True,
        input=json.dumps({"session_id": thread, "hook_event_name": event}),
    )
    print("accepted rollover", flush=True)
else:
    print("original client ready", flush=True)

with open("/dev/tty") as terminal:
    for line in terminal:
        if line.strip() == "/exit":
            break
