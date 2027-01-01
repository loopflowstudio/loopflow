# Core Models & APIs

## Core models and APIs

- Owner rows (`lf_processes`, `graph_processes`, `agent_processes`, `agent_sessions`) hold their own pid, start, and exit fields directly (`processes` is leaving).
- `LfSession` (durable conversation), `AgentProcess` (live provider OS process), `AgentSession` (provider thread), and attached `LfProcess` are distinct; unknown liveness never ages into replacement or cleanup authority.
- Attachment uses compare-and-swap opaque tokens plus Session-scoped OS locks (release SQLite before provider I/O; never unlink live lock files).
- Resume never adopts an existing `AgentProcess` or kills a shared Codex server.
- Headless vs interactive retirement: completed means idle (not non-continuable); unbound non-primary interactive exits retire while Task/Wave/primary/review sessions stay open.
- Cleanup, abandon, restore, and repair share one liveness gate with a boot-time cutoff; a stopped Graph is history.

## Planning and Machine-local state

- During the schema transition, `tasks` stores shared Work, including repository roots and named Work.
- `task_checkouts` holds this Machine's checkout path, workspace slug, branch, base commit, and parent PR.
- `work_local` holds attendance, pause state, and any queued completion and error on this Machine. A request can wait for a merge without a checkout here. When a Task finishes or is deleted, `end_finished_work_execution` deletes its row, including on sync. Local completion and abandonment fail while `stopping_sessions` is set. Reopening clears any pause and queued completion.

## Attribution, binding and ownership

- Binding a Session to Work is write-once and applies prospectively (preserving earlier owners; unknown mid-turn splits stay unknown).
- Activity reports the recorded Work ID in `work` and its current address in `subject`. Memory reads use Work ID strings for `selected` and each note’s `owner`.
- Closed or headless sessions cannot become primary.
