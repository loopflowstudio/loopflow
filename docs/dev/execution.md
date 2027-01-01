# Execution

## Runtime and recording

- Capture intent once at launch; Flow topology, Skill bindings, and repository-written Skill text stay frozen at capture time so live checkout or credential changes never rewrite historical intent, while shipped builtin Skill wording follows the installed `lf`.
- `LfProcessRuntime` and `SessionRecorder` stay separate: recording cannot launch or stop processes.
- Completion settles attachment before writing the receipt; headless returns receipt-write errors without restarting the provider; native exit logs recording gaps without altering the provider's exit status.
- Codex terminals talk directly to their private `codex app-server` (`lf` stays out of the byte path), passing `-c` overrides so hooks survive `/new` and `/fork`.
- Silence, terminal visibility, causal ancestry, or stored active labels never authorize killing a process; never kill a shared `AgentProcess` for one thread.
