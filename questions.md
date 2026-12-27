# Reversible choices & passed-over options (`dce167`)

1. **`--scope all` launches one Rex session (`all`) with one tab per active Repository** (passed over: launching N Rex sessions, one per Repository, each filled with Wave tabs). One session per `--scope` invocation avoids spawning dozens of concurrent LLM sessions across every repo × wave at once and preserves exact 1-level-down symmetry with the Work tree (`all` → Repositories, `repo` → Waves, `repo/wave` → Runs/Tasks).
2. **Fresh named Rex session per `--scope` call** (passed over: looking up an existing Rex session by label via `session.list` and reconciling its tabs). Matches `workspace.rs`'s stated invariant ("LF records no host, container, tab, layout or creation state") and never mutates a session rearranged or renamed by hand.
3. **Include the scope's own primary conversation as tab 1** (`--scope <repo>` includes the Repo session + top-level Waves + wave-less started Tasks; `--scope <repo>/<wave>` includes the Wave session + locally started Tasks/Runs). Passed over: omitting the Repo/Wave operator tab, which would leave empty scopes creating nothing even when the operator conversation is the primary entry point.
4. **Remote-owned Tasks under `--scope <repo>/<wave>` are reported in `report.unknown` instead of SSH-fanned to a remote Rex** (passed over: calling `remote_open` over SSH like `--workspace`). Keeps `--scope` strictly "one named local Rex session" and avoids creating broken tabs for remote backlog items whose checkout state isn't observed locally.
5. **Reuse `Native` for `--scope` across Rex, cmux, and Herdr** (passed over: Rex-only special-casing). `--host rex --scope ...` is the primary target, and reusing `Native` gives cmux and Herdr the exact same behavior with zero extra host branching.
6. **Live tab titles keep existing Task/chat formats intact while adding Repo/Wave identity and Run state**:
   - Task/Run: `<id> <purpose>[ · Available][ · Running <step> | Blocked · <Step> | Paused · <Step> | Stopped · <Step> | <Breakpoint> | Ended]`
   - Wave: `<repo>/<wave>[ <purpose>][ · Available]`
   - Repo: `<repo>[ <purpose>][ · Available]`
   - Unbound chat: `<title>` unchanged.
