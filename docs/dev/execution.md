# Execution

## Runtime and recording

- Capture Flow topology, Skill bindings, and custom Skill text at launch. Builtin instructions and frontmatter follow the installed `lf`, including beneath a saved addendum.
- `LfProcessRuntime` and `SessionRecorder` stay separate: recording cannot launch or stop processes.
- Completion settles attachment before writing the receipt; headless returns receipt-write errors without restarting the provider; native exit logs recording gaps without altering the provider's exit status.
- Codex terminals talk directly to their private `codex app-server` (`lf` stays out of the byte path), passing `-c` overrides so hooks survive `/new` and `/fork`.
- Silence, terminal visibility, causal ancestry, or stored active labels never authorize killing a process; never kill a shared `AgentProcess` for one thread.
