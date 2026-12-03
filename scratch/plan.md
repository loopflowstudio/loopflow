# LOO-1230: Strip terminal-host context from detached, headless, and held launches

## Outcome

Background work has no terminal. Detached processes (`lf task auto on`, detached `lf task run`), `lf server run`, `lf holder run`, headless agents (`lf -b`, worker steps) for every member of `HarnessKind::ALL`, and held terminals never inherit the launching shell's terminal-host variables. A process that really runs in the pane (direct `lf` / `lf -i` chat) keeps them.

Observed failure this fixes: `lf task auto on` from a Rex pane → detached Graph → `lf --batch` → `claude -p` inherited `REX_BLOCK`/`REX_SERVER`; Rex's Claude `SessionStart` hook told the headless agent it was in that pane, and it ran `rex session rename` on an unrelated session.

A held conversation is viewed from somewhere, and that changes. Whoever is viewing it records where they are when the view attaches; the held child never claims a pane.

## Done when

- A process started through `os_process::detached::spawn` (`run`, `start_lf`), `installation/server/detached.rs::start`, or `terminal_holder/client.rs::spawn` sees none of the `HOST_CONTEXT` variables.
- Every harness in `HarnessKind::ALL` strips them on headless launches (`launch_matrix`), while direct interactive launches keep them.
- Held children carry no `HOST_CONTEXT` and have `TERM_PROGRAM=ghostty`.
- Opening a held Session from Rex, cmux, Herdr, tmux or Desktop records that viewer's placement as `attached_terminal_id` on first launch and on every reattach, through one function; `lf open --focus` and agent `lf open` (`viewed_placement()`) resolve the current viewer.
- `cargo fmt`, the focused Rust tests below, and Swift `LocalWaveAgentLauncherTests` pass.

Demo (from any shell):

```bash
REX_BLOCK=block:caller REX_SERVER=unix:///tmp/caller.sock REX_SESSION=session:caller \
  REX_BIN_DIR=/tmp/rex-bin REX_CLIENT=cli:1 \
  CMUX_WORKSPACE_ID=ws:1 CMUX_SOCKET_PATH=/tmp/cmux.sock CMUX_SURFACE_ID=surf:1 \
  HERDR_ENV=1 HERDR_SOCKET_PATH=/tmp/herdr.sock HERDR_WORKSPACE_ID=hw:1 HERDR_PANE_ID=hp:1 \
  TMUX=/tmp/tmux,1,0 TMUX_PANE=%1 LF_DESKTOP=com.loopflow.mac \
  TERM_PROGRAM=rex TERM_PROGRAM_VERSION=1.0 \
  lf -b : 'printenv | grep -E "^(REX_|CMUX_|HERDR_|TMUX|LF_DESKTOP|TERM_PROGRAM)" || echo clean'
```

Expected: `clean`.

## Design

### One list (`rust/loopflow-execution/src/terminal_host.rs`)

`HOST_CONTEXT` is the single exact list every consumer uses, including the link receiver's `env -u`. Add to the existing entries: `REX_CLIENT` (documented by `rex __internal skill`), `CMUX_SURFACE_ID` (read by `terminal_title.rs`), `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`. Final list: `REX_BIN_DIR REX_SERVER REX_SESSION REX_BLOCK REX_CLIENT CMUX_WORKSPACE_ID CMUX_SOCKET_PATH CMUX_SURFACE_ID HERDR_ENV HERDR_SOCKET_PATH HERDR_WORKSPACE_ID HERDR_PANE_ID TMUX TMUX_PANE LF_DESKTOP TERM_PROGRAM TERM_PROGRAM_VERSION`.

Add `pub(crate) fn remove_host_context(command: &mut Command)` (`env_remove` for each entry). No prefix matching, no `HOST_PREFIXES`, no `is_host_context` unless `held_launch` needs a membership test (`HOST_CONTEXT.contains(&name)` is enough).

**Choice for review (concept-review Q1, plan previously chose prefixes):** exact names only. Prefixes would also strip `TMUX_TMPDIR` and anything a person exports under `CMUX_`/`HERDR_`/`REX_`; a headless agent that runs tmux wants `TMUX_TMPDIR`. Passed over: prefix matching for `REX_`/`CMUX_`/`HERDR_`, which would catch a variable a host adds later. Reversible by adding a prefix set to the same function.

### Five strip sites

| Site | Change |
|---|---|
| `os_process/detached.rs::spawn` | `remove_host_context` before `inherit(&mut command)` (an explicit override still wins). Covers `run`, `start_lf`, `transport::detach_current()`. |
| `installation/server/detached.rs::start` | `remove_host_context` beside its existing `vars_os()` scrub. |
| `terminal_holder/client.rs::spawn` | `remove_host_context` when starting `lf holder run`. |
| `harness/mod.rs::configure_agent_env` | `remove_host_context(command.as_std_mut())` after `command.envs(&config.env)`, unconditionally. This tokio-command path is the headless one (claude/opencode/pi drivers, `claude --version`, Codex `app-server` and its `read_inherited_config` probe, which replays `get_envs()`). Direct interactive clients build their process in `native_session.rs:41` (`NativeClient::new`) and Codex's TUI at `codex.rs:624`, neither of which strips, so they keep host context. |
| `transport/registry.rs::held_launch` | Drop every `HOST_CONTEXT` name (replaces the hard-coded `TERM_PROGRAM`/`TERM_PROGRAM_VERSION` at `registry.rs:841`), keep `("TERM_PROGRAM", "ghostty")`. |

Not strip sites (downstream of the five): `detached.rs::shell_command`'s `unset` (its shell runs through `spawn`), `installation/server.rs::refresh_after_promotion` / `readiness_command` (short `lf install server` whose lasting child goes through `detached::start`). Check during implementation whether `agent/mod.rs::run_admitted_agent`'s `launch.env` can hold inherited variables (`agent/mod.rs:692` removes `caller_session_env()` from it); add a filter there only if it can.

**Choice for review (concept-review finding 4):** Codex `app-server` strips unconditionally even under `ApprovalPolicy::NativeClient`; its TUI client (`NativeClient::new`) keeps host context on direct launches.

### Viewer placement

Initial delegation and reattachment share the relay. Every native-ready event follows the Session bind and is replayed to new viewers. After acknowledging readiness, the relay starts a separate thread to look up the Session by held terminal ID and record its placement under the current attachment fence. That also restores the placement when a new agent's attach write puts the held terminal ID in the column. Placement failures log at `debug`. Remote SSH viewers skip the write. Direct native clients record their own pane.

A Desktop placement carries the bundle ID and validated pane marker. Agent commands use the recorded placement for routing. Desktop resolves the marker against its retained panes and sends the full stored placement back when reporting Program Status for a direct Session. Older bare markers still match in Swift. The last recorded placement stays when the last viewer leaves.

### Desktop (Swift)

Add `"REX_"` to `launcherTerminalPrefixes` in `swift/LoopflowMac/Services/ProcessEnvironment.swift` and cover `REX_*` in `swift/LoopflowTests/LocalWaveAgentLauncherTests.swift`. Swift's list stays separate: it is wider on purpose (color, pager, `WARP_`) because Desktop panes are new terminals.

### Exclusions

- Server/holder wire shapes (`ServerOperation::SessionStart`, `terminal_holder::wire::Launch`) and Swift `ServerProtocol.swift` unchanged.
- No security review needed: only local terminal routing variables change.

### Docs

Updated: `docs/sessions.md`, `docs/surfaces.md`, `docs/dev/environment.md`, `rust/loopflow-execution/src/transport/README.md`. `environment.md` owns the variable table; `surfaces.md` and the transport README now link to it instead of restating the list (realign after review 2; `surfaces.md` had omitted `TERM_PROGRAM`). `sessions.md` keeps its one-line promise and example.

## Review 2 (concept-review of `debe726757`, `scratch/concept-review.html`)

Met: one `HOST_CONTEXT` list read by all six consumers; strips only at the five sites; `launch_matrix` checks every harness both ways; `held_session_placement_follows_the_new_viewer` (tmux then cmux, same provider PID).

Not met, taken by pass 2:

- **Desktop work Sessions lose Desktop.** `held_launch` now strips `LF_DESKTOP`, and the Desktop viewer records its bare pane marker, which `open::placement_host` cannot parse. So `lf page open` from an interactive agent viewed in Desktop goes to the browser, and `desktop_bundle()` falls back to the installed app from a Dev build's pane. Breaks the Done-when line "`viewed_placement()` resolves the current viewer". Traced from code, not run.
  **Choice for review (Q1, took 1a):** the Desktop viewer's record names the host and its bundle, so `viewed_placement()` answers Desktop; `lf page open` and `desktop_bundle()` use that answer for an agent caller and the environment only for a direct process. Passed over 1b (leave `LF_DESKTOP` in held children): one line, but it is the held child claiming a host again and wrong once the Session is reopened elsewhere. A `desktop:{json}` placement shape already exists (`rust/loopflow/src/lf/commands/open.rs:1031`). Desktop matches Sessions to panes by the bare marker (`GhosttyTerminalView.swift:362`, `ProgramStatusObservation.associate`), so that reader must keep matching after the shape changes.
- **The relay blocks on the store and Rex before acknowledging readiness.** `record_viewer_placement` runs inline in `transport.rs::view` before the readiness ack, `lf open --tab`'s "attached" answer and Desktop's input-ready marker: store open, Session fence lock, SQLite write lock, and `rex whoami` (2 s) in Rex. Contradicts the AGENTS.md rule that transport keeps passing bytes when lf's state is slow. Record after the ack, on a thread the relay does not join; failures stay `debug`.
- **The held child still overwrites the viewer's record.** `attach_in` (`rust/loopflow-storage/src/sqlite/processes.rs:565`) writes the held terminal ID whenever a new agent attaches; the relay records only once (`placement_attempted`). Record on every native-ready event instead (each new agent sends one) and delete `placement_attempted`. Delete the second `terminal_session` read and "held terminal changed Sessions" check in `record_viewer_placement`: `with_session_attachment` already fences the write.

## Passes

1. **Built end to end** in `debe726757`. Reviewed in review 2.
2. **Built end to end** in `123901663f`. Desktop bundle and pane route through the stored placement. Readiness precedes each placement write.
3. **Review and land.**

## Pass 2 verification

- The batch demo returned `clean` with all 17 host variables injected and an isolated Claude stand-in. The launch matrix and the detached, server, holder, and held-terminal checks passed.
- The held-session CLI test focused the Dev pane and opened Files through its bundle socket. After tmux reattached to the same Session, the command opened the browser. The Desktop relay reported readiness while the Session fence was held.
- The same relay restored placement on reconnect after the fixture overwrote the column with the held terminal ID. This exercises repeated native readiness and models the write made by a provider replacement.
- Formatting, documented commands, Session capture and viewer tests passed. The focused Desktop run passed 13 tests, including pane association for both stored shapes.

## Review targets

- An interactive agent in a held Session viewed from Desktop gets `viewed_placement() == Some((Desktop, …))`; `lf page open` routes to Desktop Files of the viewing app's bundle (a Dev build's pane reaches the Dev socket), and reopening the Session from tmux routes it to the browser. A test reads the Desktop viewer's stored placement through `viewed_placement()`/`placement_host`, not just checks it is stored.
- Desktop still associates its pane with the Session after the placement shape change (Swift test or the existing association test updated).
- The relay acknowledges readiness before opening the store or running `rex whoami` for placement. The Desktop fixture holds the Session fence across the input-ready marker, then observes placement after releasing the fence.
- Placement is recorded on every native-ready event; `placement_attempted` and the redundant Session re-check in `record_viewer_placement` are gone. A provider replaced while viewed ends with the viewer's placement, not the held terminal ID.
- Still true from review 2: one `HOST_CONTEXT` list, five strip sites, `launch_matrix` both ways, `held_session_placement_follows_the_new_viewer`.

## Deferred findings

- **Viewer placement held by the server with each viewer** (review 2 finding 4, Q2). The server already tracks each terminal's viewers and which owns it; if a viewer stated its placement at attach, the record would follow the pane in use, vanish when the viewer leaves, and absorb `SessionStart.placement`. Changes the attach request and Session read (wire shapes this Task fenced off). Its own Task after this lands; makes the pass-2 relay fixes moot.
- **One shape in `attached_terminal_id`.** It holds the held terminal ID (from `attach_in`), Desktop markers and `host:{json}`. Stop `attach_in` writing the held terminal ID there (`held_terminal_id` already carries it) after checking who reads the attach-time value. Recording on every ready event (pass 2) already fixes the ordering.

- **`SessionStart.placement` → `LF_TERMINAL_ID`/`LF_TERMINAL_TTY` in the held child** (concept-review finding 5): after the single viewer writer lands, this route serves only `departure_here()` (`human_session.rs:1571`) and the input-ready marker. Removing it touches the server and holder wire shapes and Swift; its own Task once this lands.
- **Three "start in its own session" implementations** (`detached::spawn`, server `detached::start`, holder `spawn`) could be one. Speculative.
- **Hosts lf has no integration with** (Warp, iTerm, VS Code) still leak their variables to headless agents; nothing reported says it hurts.
- **Stale placement after the last viewer leaves** (Q2 option 2b): forget the place on last detach. Not wanted now.
- **Host window titles.** The pre-existing cmux/tmux title observer has its own synchronous reads in the relay. This pass moves placement lookup and recording off it.
