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
| `harness/mod.rs::configure_agent_env` | `remove_host_context(command.as_std_mut())` when the launch's `Mode` is `Headless` (pass 3; built unconditionally in passes 1–2). Its callers: claude/opencode/pi/antigravity drivers, `claude --version`, Codex `app-server` and its `read_inherited_config` probe, which replays `get_envs()`. Direct clients (`native_session.rs` `NativeClient::new`, Codex's TUI) don't strip; with the mode check, a direct Codex chat's app-server keeps the pane too. |
| `transport/registry.rs::held_launch` | Drop every `HOST_CONTEXT` name (replaces the hard-coded `TERM_PROGRAM`/`TERM_PROGRAM_VERSION` at `registry.rs:841`), keep `("TERM_PROGRAM", "ghostty")`. |

Not strip sites (downstream of the five): `detached.rs::shell_command`'s `unset` (its shell runs through `spawn`), `installation/server.rs::refresh_after_promotion` / `readiness_command` (short `lf install server` whose lasting child goes through `detached::start`). Check during implementation whether `agent/mod.rs::run_admitted_agent`'s `launch.env` can hold inherited variables (`agent/mod.rs:692` removes `caller_session_env()` from it); add a filter there only if it can.

**Choice for review (review 3 Q1, took 1a; reverses the earlier unconditional strip):** a direct Codex chat keeps its pane in the app-server, which runs Codex's hooks and tool shells, same as Claude. Passed over 1b (as built: Codex agents never see the pane): it broke the brief's "direct interactive launches keep working as before" for one harness, and the Rex Codex hook (`rex __internal session-start --agent codex`) and the agent's `rex`/`tmux` commands lost the pane. Cost accepted: an app-server outlives its pane until the chat ends, as every direct chat does.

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

## Review 3 (concept-review of `920c31b9e4`, `scratch/concept-review.html`)

Met: every review-2 target. Desktop viewer → `viewed_placement()` answers Desktop and routes pages to the viewing bundle, tmux reattach routes to the browser (`held_desktop_view_routes_commands_to_its_pane_and_bundle`); Swift associates both stored shapes (`SessionsStoreTests`); placement runs on a thread started after the readiness ack and input-ready marker; `placement_attempted` and the second Session read are gone. A provider replaced under a live viewer is modelled (fixture overwrites the column), not run; only Antigravity replaces providers. Read from code; review 3 ran no tests.

Not met, taken by pass 3:

- **Direct Codex chat loses its pane** (finding 1). `configure_agent_env` strips unconditionally and Codex's app-server, which owns the conversation, hooks and tool shells, is built through it for chats too (`harness/codex.rs:596`). `launch_matrix.rs:331` encodes the exception (`harness != Codex || remote_client`), and `docs/dev/environment.md:81` promises the pane to "Codex's direct TUI client". Contradicts Done-when "direct interactive launches keep them". Fix moves the fact to the decision: `configure_agent_env` strips only for `Mode::Headless` (Codex already derives the mode from its approval policy a few lines below the call).

Answered, no change:

- **Held agents can't reach their viewer's host tools** (finding 2, Q2 took 2a): a held agent reaches its viewer only through `lf open`/`lf page`. Before this branch it reached the pane it was first opened in, wrong after a reopen. Separate outcome in Deferred findings.
- **Three parsers for `attached_terminal_id`** (finding 3): fold into the deferred server-held placement Task.
- Exact names over prefixes and keeping the last viewed place stand (`scratch/questions.md` 1, 2).

## Passes

1. **Built end to end** in `debe726757`. Reviewed in review 2.
2. **Built end to end** in `123901663f`. Desktop bundle and pane route through the stored placement; readiness precedes each placement write. Reviewed in review 3: targets met.
3. **Direct chats keep the pane for every harness.** `configure_agent_env` takes the launch `Mode`; matrix rule without a harness name; docs drop the Codex wording. Teaches whether any headless path reaches `configure_agent_env` with `Mode::Interactive` (it must not).
4. **Review and land.**

## Pass 2 verification

- Batch demo returned `clean` with all 17 host variables injected and an isolated Claude stand-in. Launch matrix and detached, server, holder and held-terminal checks passed.
- Held-session CLI test focused the Dev pane and opened Files through its bundle socket; after tmux reattached, the command opened the browser. Desktop relay reported readiness while the Session fence was held.
- Relay restored placement on reconnect after the fixture overwrote the column with the held terminal ID.
- Formatting, documented commands, Session capture and viewer tests passed; focused Desktop run passed 13 tests, including pane association for both stored shapes.

## Review targets

- In `launch_matrix`, every harness in `HarnessKind::ALL` keeps `HOST_CONTEXT` in every provider process of a direct interactive launch (Codex's app-server included) and has none on headless launches; the rule is `in_pane = mode == Mode::Interactive` with no harness named. The test fails if `configure_agent_env` strips unconditionally again.
- Headless and detached paths are unchanged: the batch demo still prints `clean`, including `lf -b -a codex`.
- `docs/dev/environment.md` (and any other doc naming Codex's TUI client) says direct chats keep the variables, without a Codex exception.
- Still true from reviews 2–3: one `HOST_CONTEXT` list, five strip sites, Desktop placement routing, readiness before placement, placement on every ready event.

## Deferred findings

- **Viewer placement held by the server with each viewer** (review 2 finding 4, Q2). The server already tracks each terminal's viewers and which owns it; if a viewer stated its placement at attach, the record would follow the pane in use, vanish when the viewer leaves, and absorb `SessionStart.placement`. Changes the attach request and Session read (wire shapes this Task fenced off). Its own Task after this lands; makes the pass-2 relay fixes moot. Its brief also takes review 3 finding 3: one `Placement` type with one parser replacing `placement_host`, Swift `DesktopPlacement.paneMarker`, `desktop_context()`'s optional pair, and `focus_conversation`'s try-one-parse-then-the-other on `desktop:` (two payloads under one prefix). Not filed yet; `ship-review` files it.
- **One shape in `attached_terminal_id`.** It holds the held terminal ID (from `attach_in`), Desktop markers and `host:{json}`. Stop `attach_in` writing the held terminal ID there (`held_terminal_id` already carries it) after checking who reads the attach-time value. Recording on every ready event (pass 2) already fixes the ordering.

- **`SessionStart.placement` → `LF_TERMINAL_ID`/`LF_TERMINAL_TTY` in the held child** (concept-review finding 5): after the single viewer writer lands, this route serves only `departure_here()` (`human_session.rs:1571`) and the input-ready marker. Removing it touches the server and holder wire shapes and Swift; its own Task once this lands.
- **Three "start in its own session" implementations** (`detached::spawn`, server `detached::start`, holder `spawn`) could be one. Speculative.
- **Hosts lf has no integration with** (Warp, iTerm, VS Code) still leak their variables to headless agents; nothing reported says it hurts.
- **Stale placement after the last viewer leaves** (Q2 option 2b): forget the place on last detach. Not wanted now.
- **Host window titles.** The pre-existing cmux/tmux title observer has its own synchronous reads in the relay. This pass moves placement lookup and recording off it.
- **Held agent reaches its viewer's host** (review 3 finding 2, Q2 2b): lf, which knows the viewer, hands a held agent its viewer's host endpoint on request (print it, or run a host command against it). Separate outcome; not wanted for this Task.
- **Swift bare-marker fallback** in `DesktopPlacement.paneMarker`: nothing writes bare Desktop markers once this ships; remove after one release.
