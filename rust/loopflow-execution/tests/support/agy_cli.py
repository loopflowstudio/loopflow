#!/usr/bin/env python3
"""Disposable `agy` for fixtures: one headless stream-json turn per process,
or, with no `--output-format`, a terminal whose person sends `-i` and leaves.

It prints what `agy` 1.5.13 prints and runs the hooks in its `--add-dir`
folder's `.agents/hooks.json` as that version does. The model `no-such-model`
is refused as an unknown model is. Each turn is appended to the conversation's
`transcript_full.jsonl` under the home, where lf reads final answers and usage.

A file `hold-turn` beside `bin/` keeps a headless turn running, with `holding`
written once it is under way, until the file is removed.

With `agy-server-mode`, the held TUI also plays the shared server. Once
`agy-check-wake` is set, a second client hands it a turn over a file. The
server admits the input but withholds the answer until that client is gone.

A fixture that leaves `tool_turn.py` beside `bin/` gets a turn that runs one
tool and a subagent, and reads, in order: `hook-context` (what the first
model call's hook put in front of the model), `holding` (the tool is running)
and, once it writes `tool-done`, `hook-steer` (what the next model call's hook
put there).
"""

import json
import os
import select
import signal
import subprocess
import sys
import time
import uuid
from pathlib import Path

HOME = Path(__file__).resolve().parent.parent
STEPS = HOME / "agy-steps.json"


def _write_atomic(path: Path, text: str) -> None:
    partial = path.with_name(f"{path.name}.{os.getpid()}")
    partial.write_text(text)
    partial.replace(path)


def _emit(event, **body):
    print(json.dumps({"event": event, **body}), flush=True)


def _option(name):
    args = sys.argv[1:]
    return args[args.index(name) + 1] if name in args else None


def _hook(event, conversation, *, inline=None, **more):
    """Run the hooks declared for `event`; the text they put in front of the model."""
    folder = _option("--add-dir")
    declared = Path(folder or "", ".agents", "hooks.json")
    if not folder or not declared.exists():
        return ""
    payload = {
        "conversationId": conversation,
        "hookEventName": event,
        "cwd": str(Path.cwd()),
        "workspacePaths": [str(Path.cwd()), folder],
        "modelName": _option("--model") or "fixture",
        # A person's text, escaped in the payload; a subagent's is empty.
        "lastUserInput": 'say "invocationNum":3',
        **more,
    }
    texts = []
    for hooks in json.loads(declared.read_text()).values():
        for hook in hooks.get(event, []):
            output = subprocess.run(
                hook["command"],
                shell=True,
                input=json.dumps(payload, separators=(",", ":")),
                env=os.environ | {"ANTIGRAVITY_CONVERSATION_ID": conversation},
                cwd=declared.parent,
                text=True,
                capture_output=True,
                timeout=60,
                check=True,
            ).stdout
            for step in json.loads(output).get("injectSteps", []):
                if text := step.get("userMessage"):
                    if inline is not None:
                        inline.append(text)
                    else:
                        texts.append(text)
                elif message := step.get("systemMessage"):
                    texts.append(message["systemMessage"])
    return "\n".join(texts)


def _transcript(conversation):
    return (
        Path.home() / ".gemini/antigravity-cli/brain" / conversation
        / ".system_generated/logs/transcript_full.jsonl"
    )


def _keep(conversation, rows):
    """Append a turn's rows to the transcript `agy` keeps for the conversation."""
    transcript_path = _transcript(conversation)
    transcript_path.parent.mkdir(parents=True, exist_ok=True)
    stamp = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    with transcript_path.open("a") as transcript:
        for index, kind, more in rows:
            row = {"step_index": index, "type": kind, "status": "DONE", "created_at": stamp}
            transcript.write(json.dumps(row | more) + "\n")


def _call(input_tokens, output_tokens, **more):
    return {
        "source": "MODEL",
        "model": _option("--model") or "fixture",
        "input_tokens": input_tokens,
        "cache_read_tokens": 0,
        "output_tokens": output_tokens,
        **more,
    }


def _refuse(error):
    _emit(
        "result",
        result={
            "conversation_id": "",
            "status": "ERROR",
            "response": "",
            "error": error,
            "num_turns": 0,
            "finished_reason": "error",
        },
    )
    print(f"error: {error}", file=sys.stderr)
    sys.exit(1)


def _receive(prompt):
    (HOME / "received.json").write_text(
        json.dumps({"args": sys.argv[1:], "input": prompt, "cwd": str(Path.cwd())})
    )


def _wait(released, what):
    deadline = time.monotonic() + 120
    while not released():
        if time.monotonic() >= deadline:
            raise TimeoutError(f"the fixture's {what} was not released")
        time.sleep(0.02)


def _gone(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return True
    return False


def _terminal():
    """Handle the opening prompt and, while held, any typed turns."""
    opening = _option("-i") or ""
    _receive(opening)
    resumed = _option("--conversation")
    conversation = resumed or str(uuid.uuid4())
    heard = []
    server = "--server" in sys.argv
    inbox = HOME / "agy-inbox"
    if server and resumed and (HOME / "agy-check-wake").exists() and (HOME / "tui-ready").exists():
        _write_atomic(inbox, json.dumps([os.getpid(), resumed, opening]))
        _wait(lambda: False, "disposable client's detachment")

    def turn(conversation, prompt, client=None):
        transcript = _transcript(conversation)
        previous = transcript.read_text().splitlines() if transcript.exists() else []
        step = len(previous)
        request = {
            "source": "USER_EXPLICIT",
            "content": f"<USER_REQUEST>\n{prompt}\n</USER_REQUEST>",
        }
        _keep(conversation, [(step, "USER_INPUT", request)])
        if client:
            _wait(lambda: _gone(client), "disposable client's exit")
        inline = []
        context = _hook(
            "PreInvocation", conversation, inline=inline, lastUserInput=prompt,
            invocationNum=0, initialNumSteps=step + 1,
        )
        heard.append({
            "conversation": conversation, "prompt": prompt, "context": context, "inline": inline,
        })
        if client and (script := HOME / "tool.sh").exists():
            subprocess.run(
                ["/bin/sh", str(script)], check=True,
                env=os.environ | {"ANTIGRAVITY_ROOT_CONVERSATION_ID": conversation},
            )
        rows = [("USER_INPUT", {"source": "SYSTEM_SDK", "content": text}) for text in inline]
        rows.append(("PLANNER_RESPONSE", _call(20, 5, content=f"answer to: {prompt}\n")))
        _keep(conversation, [(step + i, kind, value) for i, (kind, value) in enumerate(rows, 1)])
        _hook(
            "Stop", conversation, executionNum=0, terminationReason="NO_TOOL_CALL",
            fullyIdle=not (HOME / "agy-timer").exists(),
        )
        if server and (HOME / "agy-check-wake").exists():
            print(f"answer to: {prompt}", flush=True)

    if opening:
        turn(conversation, opening)
    if (HOME / "tui-new").exists():
        conversation = str(uuid.uuid4())
        turn(conversation, (HOME / "tui-new").read_text())
    _write_atomic(HOME / "tui-heard.json", json.dumps(heard))
    if (HOME / "tui-hold").exists():
        term = HOME / "tui-term-once"
        if term.exists():
            action = term.read_text()
            term.unlink()
            if action == "ignore":
                signal.signal(signal.SIGTERM, signal.SIG_IGN)
                subprocess.Popen(["/bin/sleep", "60"], stdin=subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            elif action == "exit-143":
                signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
            elif action == "wait-for-release":
                def _finish_wake(*_):
                    signal.signal(signal.SIGTERM, signal.SIG_IGN)
                    _write_atomic(HOME / "term-received", str(os.getpid()))
                    _wait((HOME / "release").exists, "wake")
                    sys.exit(0)

                signal.signal(signal.SIGTERM, _finish_wake)
            elif action == "wait-for-interrupt":
                signal.signal(signal.SIGINT, signal.SIG_DFL)
                signal.signal(signal.SIGTERM, lambda *_: (HOME / "tui-term-seen").touch())
        _write_atomic(HOME / "tui-ready", str(os.getpid()))
        while True:
            if server and not select.select([sys.stdin], [], [], 0.02)[0]:
                if not inbox.exists():
                    continue
                client, thread, prompt = json.loads(inbox.read_text())
                inbox.unlink()
                assert thread == conversation
                turn(conversation, prompt, client)
            else:
                line = sys.stdin.readline()
                if not line or line.strip() == "/exit":
                    break
                if not line.strip():
                    continue
                turn(conversation, line.rstrip())
            _write_atomic(HOME / "tui-heard.json", json.dumps(heard))


def main():
    if sys.argv[1:3] == ["server", "status"]:
        active = (HOME / "agy-server-mode").exists()
        print("Status: running" if active else "Status: inactive")
        return
    if sys.argv[1:3] == ["server", "start"]:
        if not (HOME / "agy-server-mode").exists():
            sys.exit(1)
        _write_atomic(HOME / "agy-server-env.json", json.dumps(sorted(os.environ)))
        sys.exit(0)
    if "--server" in sys.argv:
        # The shared server runs hooks and commands without client bindings.
        for name in list(os.environ):
            if name.startswith("LF_") or name == "LOOPFLOW_DIRECTIVE_FILE":
                del os.environ[name]
        if _option("--conversation") and (HOME / "agy-check-wake").exists():
            assert all(os.isatty(fd) for fd in range(3))
            assert os.tcgetpgrp(0) == os.getpgrp() == os.getpid()
            _write_atomic(HOME / "wake-pid", str(os.getpid()))
            # A client must drain the PTY while waiting for admission.
            print("x" * 131072, flush=True)
            if (HOME / "agy-refuse").exists():
                _keep(_option("--conversation"), [(0, "SYSTEM_MESSAGE", {"content": "timer"})])
                sys.exit(1)
    if "--output-format" not in sys.argv:
        return _terminal()
    line = sys.stdin.readline()
    prompt = json.loads(line)["message"]["content"] if line.strip() else ""
    _receive(prompt)
    model = _option("--model")
    if model == "no-such-model":
        _refuse(
            f'invalid model selection (--model "{model}" --effort ""): model {model} is not'
            " recognized as a known model or custom model in settings\n"
            "Available models:\n  Gemini 3.8 Flash (High)"
        )

    steps = json.loads(STEPS.read_text()) if STEPS.exists() else {}
    conversation = _option("--conversation") or str(uuid.uuid4())
    step = steps.get(conversation, 0)
    answer = f"answer to: {prompt}"

    def update(index, state, kind, **more):
        _emit(
            "step_update",
            step_update={
                "conversation_id": conversation,
                "step_index": index,
                "state": state,
                "step_type": kind,
                **more,
            },
        )

    _emit(
        "init",
        conversation_id=conversation,
        init={"cwd": str(Path.cwd()), "tools": ["run_command"], "model": model},
    )
    update(step, "DONE", "user_input")
    request = f"<USER_REQUEST>\n{prompt}\n</USER_REQUEST>"
    kept = [(step, "USER_INPUT", {"source": "USER_EXPLICIT", "content": request})]
    tokens = (20, 5)
    context = _hook("PreInvocation", conversation, invocationNum=0, initialNumSteps=step + 1)
    # A fixture's `hold-turn` keeps the model call running until it is removed.
    if (HOME / "hold-turn").exists():
        (HOME / "holding").write_text(conversation)
    _wait(lambda: not (HOME / "hold-turn").exists(), "turn")
    if (HOME / "ask-question").exists():
        tool = {"name": "ask_question", "parameters": {"Question": "Use the fixture?"}}
        step += 1
        for state in ("ACTIVE", "DONE"):
            update(step, state, "tool", tool_name="ask_question", tool_info=tool)
    if (HOME / "tool_turn.py").exists():
        (HOME / "hook-context").write_text(context)
        tool = {"name": "run_command", "parameters": {"CommandLine": "echo hi"}}
        # A model call that only calls a tool prints `DONE` with no text.
        update(step + 1, "DONE", "agent_response")
        calls = [{"name": tool["name"], "args": tool["parameters"]}]
        kept.append((step + 1, "PLANNER_RESPONSE", _call(12, 2, tool_calls=calls)))
        step += 1
        update(step + 1, "ACTIVE", "tool", tool_name="run_command", tool_info=tool)
        (HOME / "holding").write_text(conversation)
        _wait((HOME / "tool-done").exists, "tool")
        if (script := HOME / "tool.sh").exists():
            subprocess.run(["/bin/sh", str(script)], check=True)
        update(step + 1, "DONE", "tool", tool_name="run_command", tool_info=tool)
        kept.append((step + 1, "GENERIC", {"source": "MODEL", "content": "hi\n"}))
        tokens = (8, 3)
        # A subagent runs the same hooks under its own conversation.
        heard = _hook(
            "PreInvocation", str(uuid.uuid4()), invocationNum=0, initialNumSteps=0, lastUserInput=""
        )
        if heard:
            raise AssertionError(f"a subagent heard the launch's news: {heard}")
        steer = _hook("PreInvocation", conversation, invocationNum=1, initialNumSteps=step + 2)
        (HOME / "hook-steer").write_text(steer)
        step += 1
    update(step + 1, "ACTIVE", "agent_response", text_delta=answer)
    update(step + 1, "DONE", "agent_response", text_delta="\n")
    kept.append((step + 1, "PLANNER_RESPONSE", _call(*tokens, content=answer + "\n")))
    _keep(conversation, kept)
    _hook("Stop", conversation, executionNum=0, terminationReason="NO_TOOL_CALL")
    _emit(
        "result",
        result={
            "conversation_id": conversation,
            "status": "SUCCESS",
            "response": answer + "\n",
            "num_turns": 1,
        },
    )
    steps[conversation] = step + 2
    # Whole or not at all: a Task's conversation and its worker launch at once.
    _write_atomic(STEPS, json.dumps(steps))


if __name__ == "__main__":
    main()
