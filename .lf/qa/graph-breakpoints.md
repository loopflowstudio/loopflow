Read when the change touches Graph breakpoints: the review a Task conversation receives, `--generation`/`--decision` continuation, worker verdicts or `lf run ls` / `lf run show` states.

# Graph breakpoints on a private Machine

Use the private Machine in [server.md](server.md) with a git-planning repository
(`planning: {provider: git, personal: true}`, `graph: qa`, `default_agent: claude`),
pushed to a local bare origin. Command-only Graphs exercise every state without
a provider: `- cmd: help work`, `- breakpoint: review`, `- cmd: help flow`.
Add a `LF_BIN` wrapper that fails one argv (`help doctor`, exit 3, when a flag
file exists) to stop a run after a breakpoint and check the retry reruns that step.

Read the review a Task conversation gets with `lf session steers <session> --json`
(`.items[].steer.text`); it names `lf run <target> --generation <n>` (matching
`lf work show <id>`). Inside the Task checkout you can also omit `<target>`
(`lf run --generation <n>`). Answering prints `Answered <value>.` while the
server starts the next step; replaying an answered generation prints
`Already answered <value>.` without advancing a later visit.
`lf task status <id> --json` shows `.graph.control` (`continue`/`pause`/`done`
and its label), which the Mac and iPhone workflow bars render as-is. `lf run ls` and `lf run show <run>` show each
Run and the steps it took or stopped at.

To drive a worker verdict, give the stand-in `claude` a `-p` branch that reads the
stream-json input line, echoes it with a `session_id`, prints a `system/init` line
and a `result` line carrying `structured_output` (the decision JSON from a file,
`{"decision":"blocked","summary":null,"reason":"…"}`), then drains stdin. It must
also write the transcript lf reads the answer from:
`$CLAUDE_CONFIG_DIR/projects/<cwd with / and . as ->/<session_id>.jsonl` for both
`/tmp/…` and `/private/tmp/…`, holding a `user` row whose `uuid` is the input
line's `uuid` and an `assistant` row with a `StructuredOutput` `tool_use` whose
`input` is the decision. Without the file the step fails "transcript … is gone"
and `lf task run` retries it three times. A builtin skill step such as `research`
then parks at its own `after-research` review. The worker's prompt, with any
`--reason` under "Previous step feedback or iteration direction", is in the
checkout's `.lf/journal/traces/*/events.jsonl`.

Stop the private server and every `lf holder run` with that `LF_HOME` (check
`ps eww <pid>`), plus the stand-in `sleep` children the holders leave.
