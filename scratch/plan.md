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

### One placement writer

Today `attached_terminal_id` is written by the held child at start (`harness/native_session.rs:534` and `:633`, from `current_terminal_id().or_else(host_placement)`) and again by the reattach path (`ops/human_session.rs:1300-1311`, with `?`, so a failed write fails the open). After stripping, the child's write stores NULL for every multiplexer, and the correct value would depend on write order.

Replace with one function in the transport attach path that both `delegate` (first launch, `transport.rs:378`) and `attach` (`transport.rs:1331`) pass the Session to: when a viewer's view attaches, record `current_terminal_id().or_else(host_placement)` for the Session's attachment. Desktop and multiplexers take the same route. Best-effort: on any failure (no store, no attachment, Rex unreachable) log at `debug` and keep relaying; never fail the view. Remote SSH viewers (`id` is `None`) skip it.

- Delete the `human_session.rs:1300-1311` write.
- The held child's writes in `native_session.rs` run only when `transport::current().is_none()` (a direct launch is its own viewer).
- Cost: `host_placement()` spawns `rex whoami --json` (2s `HOST_TIMEOUT`) only in Rex, once per attach.

Known and accepted (concept-review Q2, recommended 2a): when the last viewer leaves, the record still names its pane; agent `lf open` targets that host. Same as today.

### Desktop (Swift)

Add `"REX_"` to `launcherTerminalPrefixes` in `swift/LoopflowMac/Services/ProcessEnvironment.swift` and cover `REX_*` in `swift/LoopflowTests/LocalWaveAgentLauncherTests.swift`. Swift's list stays separate: it is wider on purpose (color, pager, `WARP_`) because Desktop panes are new terminals.

### Exclusions

- Server/holder wire shapes (`ServerOperation::SessionStart`, `terminal_holder::wire::Launch`) and Swift `ServerProtocol.swift` unchanged.
- No security review needed: only local terminal routing variables change.

### Docs

Updated in place for review before implementation:
- `docs/sessions.md`
- `docs/surfaces.md`
- `docs/dev/environment.md`
- `rust/loopflow-execution/src/transport/README.md`

## Passes

1. **Build it end to end** (next). `HOST_CONTEXT` + `remove_host_context`; the five strip sites; the single placement writer with the `human_session.rs` block deleted and the child's write gated; Swift `REX_`; verify the docs above match what lands. Tests:
   - `terminal_host`: list contents; `remove_host_context` clears each name.
   - `os_process::detached`: a child spawned from an environment carrying every `HOST_CONTEXT` name prints none of them.
   - `installation::server` detached builder: strips host context while setting `LF_HOME`/`LF_BIN`.
   - `harness::launch_matrix`: for every `HarnessKind::ALL`, headless strips; direct interactive keeps.
   - `transport::registry::tests::held_children_get_ghostty_identity_and_default_terminal_colors` (or sibling): held child has no `HOST_CONTEXT`, keeps `TERM_PROGRAM=ghostty`.
   - `transport_tests`: a held Session launched from a tmux/cmux-environment viewer records that viewer's placement, then a reattach from a different host env records the new one; held child env is clean. Existing `held_desktop_launch_links_its_session_to_the_pane` and `work_open_tests` still pass.
   Teaches: whether `launch.env` needs filtering; whether gating the child's write breaks `agent_process.rs:1000`-style fixtures.
2. **Review and land.**

## Review targets

- Exactly one function writes viewer placement for a held Session; `human_session.rs`'s reattach write is gone and the held child writes nothing when `transport::current()` is set.
- A held Session opened from tmux, then reopened from a cmux/Rex env, ends with the second viewer's placement (test).
- One exact `HOST_CONTEXT` list, no prefix set; link receiver, detached, server, holder, harness and `held_launch` all read it.
- Strip happens at the five sites only; no strips at `shell_command`, `refresh_after_promotion`, `readiness_command`.
- `launch_matrix` fails if any `HarnessKind::ALL` member leaks `HOST_CONTEXT` on a headless launch or loses it on a direct one.

## Deferred findings

- **`SessionStart.placement` → `LF_TERMINAL_ID`/`LF_TERMINAL_TTY` in the held child** (concept-review finding 5): after the single viewer writer lands, this route serves only `departure_here()` (`human_session.rs:1571`) and the input-ready marker. Removing it touches the server and holder wire shapes and Swift; its own Task once this lands.
- **Three "start in its own session" implementations** (`detached::spawn`, server `detached::start`, holder `spawn`) could be one. Speculative.
- **Hosts lf has no integration with** (Warp, iTerm, VS Code) still leak their variables to headless agents; nothing reported says it hurts.
- **Stale placement after the last viewer leaves** (Q2 option 2b): forget the place on last detach. Not wanted now.
