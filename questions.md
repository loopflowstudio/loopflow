# Questions

## 1. Should interactive `agy` attach to the shared server by default?

Probed on `agy 1.6.7` during concept review: under `agy --server`, every command the agent runs gets the shared daemon's environment, not the terminal's that launched the Session. The plan restores what lf itself sets (caller Session, holder terminal, capture key) from a per-Session env file. It cannot restore what the terminal had: secrets injected by `doppler run`, an activated venv, direnv variables.

What a person sees under each option:

- **Default on (assumed; the brief asks for it).** `lf steer` reaches an open `agy` TUI at once, drafts and timers untouched. A command the agent runs that needs a variable from the launching shell fails as if the variable were unset. Stopping the daemon does not opt out. The next interactive launch tries to start it again.
- **Opt-in through harness config.** Nothing changes for anyone until they ask. Steers to `agy` keep waiting behind drafts and timers, which is the problem this Task exists to fix.

Reversible either way: the mode is one launch argument. Taken: default on, with the loss stated in `release/unreleased/` and `docs/sessions.md`.

## 2. Pass 1 choices

Keep automatic startup without adding a config flag. The brief requires startup. Limit the daemon environment to shell basics, locale and platform directories so later conversations cannot inherit arbitrary credentials from the first shell. Tool caller lookup uses the selected Machine store. For a custom `LF_HOME` absent from a daemon tool shell, set it on agent-run `lf` commands. Do not store a global directory of other Machines or discover authority from a checkout.

Keep the hook folder stable by Session and name the private env file by AgentProcess. A late exit cannot delete a successor's file. Move the Reach variant and its idle predicate to Pass 2 with the actual transient delivery consumer so the interim build cannot choose an unimplemented transport.

## 3. Pass 2 choices

A timer can append a SYSTEM_MESSAGE while the wake client is still starting. Look for this prompt in new USER_INPUT rows, or a quick Stop before any rows arrive. Use the same bounded prompt and complete source files as terminal restarts. An inactive status keeps input queued. Failure after reserving the turn restores the same AgentProcess's yielded state without resetting open_tools.

## 4. Pass 3 choices

A Wave or repository receipt should keep the Session title. Widen ADDRESSES_SESSION because TASK_CONVERSATION prints “Task conversation” in engine/steer.rs. Match the live primary by its own repository or named Work key, including named Work stored in task_id as well as released Waves in wave_id. Keep the stopped-Session start rules unchanged.

LaunchContext::current always starts with steers=None. Antigravity::open claims a WorkSession's pending opening steers itself. Only an in-terminal replacement sets next_context.steers, reusing the listener. Exercise an actual pending WorkSession steer in Pass 4 separately from a typed initial prompt.

## 5. Pass 4 choices

The proposed caller demo used `lf session steers --json` with no ID. Clap requires an ID. Keep the CLI intact and verify sender exclusion instead. A fixture tool runs `lf steer <task> FROM_TOOL` with just the custom Machine home and Antigravity root ID. The saved sender must be the calling Session, and this direction must not wake it. Use detached::spawn to reopen a Task directly because an ordinary resume asks the Machine for a holder.

## 6. Pass 5 choices

The hook does not name the client that submitted a prompt. Treat a shared turn that was already active at hook receipt as reserved. For any other shared prompt, clear the draft only if the viewer's last editing key was Enter, outside a bracketed paste. This covers an unreserved timer turn without keeping draft text. Unknown keyboard encodings may conservatively delay rollover until the next recognized submit. Standalone keeps its existing turn and Stop resets.

## Compress

Use the existing AgentProcess command for replay only when a wake is pending. The process_agent_from_session_update trigger mirrors the launch argv for that exact AgentProcess. Keep the idle scan and receipt checks on the Session row. Let the watcher discover child notices once before signaling the standalone parent, which still checks authority and claims the current input. Keep the early Stop fallback and transcript matching because the two can arrive in either order.
