# LOO-1230: Strip terminal-host context from detached, headless, and held launches

## User-visible outcome

Background Graph runs (`lf task auto on`, detached `lf task run`), `lf server run` / `lf holder run`, headless batch agents (`lf -b`, worker steps) across every harness in `HarnessKind::ALL`, and held terminals never inherit the launching shell's terminal-host environment (`REX_*`, `CMUX_*`, `HERDR_*`, `TMUX*`, `LF_DESKTOP`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`).

- A headless agent launched from a Rex pane (directly via `lf -b` or indirectly through `lf task auto on`) never triggers Rex's `SessionStart` hook against the launching pane and never renames or acts on an unrelated Rex session.
- A held terminal launched from Rex, cmux, Herdr, tmux, or Desktop exposes `TERM_PROGRAM=ghostty` with no stale launching-pane host variables, while its live viewer still records host placement so `lf open --focus` and agent `lf open` (`viewed_placement()`) continue resolving the current viewer.
- Direct interactive launches (`lf` / `lf -i` directly in Rex, cmux, Herdr, tmux, or Desktop without a held PTY) keep their real terminal-host environment unchanged.

## Acceptance check

Run the targeted Rust tests across all four boundaries (detached, server, harness matrix for every member of `HarnessKind::ALL`, held terminals, and `work_open_tests`):

```bash
cargo test -p loopflow-execution --lib terminal_host::
cargo test -p loopflow-execution --lib os_process::detached::
cargo test -p loopflow-execution --lib installation::server::
cargo test -p loopflow-execution --lib harness::environment_tests::
cargo test -p loopflow-execution --lib harness::launch_matrix::
cargo test -p loopflow-execution --lib transport::registry::tests::held_children_get_ghostty_identity_and_default_terminal_colors
cargo test -p loopflow-execution --lib work::link_receiver::tests::
cargo test -p loopflow --test work_open_tests
cargo test -p loopflow --test transport_tests held_desktop_launch_links_its_session_to_the_pane
```

Demo command (reproduces the observed failure with no host leak):

```bash
REX_BLOCK=block:caller REX_SERVER=unix:///tmp/caller.sock REX_SESSION=session:caller \
  REX_BIN_DIR=/tmp/rex-bin REX_CLIENT=cli:1 \
  CMUX_WORKSPACE_ID=ws:1 CMUX_SOCKET_PATH=/tmp/cmux.sock CMUX_SURFACE_ID=surf:1 \
  HERDR_ENV=1 HERDR_SOCKET_PATH=/tmp/herdr.sock HERDR_WORKSPACE_ID=hw:1 HERDR_PANE_ID=hp:1 \
  TMUX=/tmp/tmux,1,0 TMUX_PANE=%1 LF_DESKTOP=com.loopflow.mac \
  TERM_PROGRAM=rex TERM_PROGRAM_VERSION=1.0 \
  lf -b : 'printenv | grep -E "^(REX_|CMUX_|HERDR_|TMUX|LF_DESKTOP|TERM_PROGRAM)" || echo clean'
```

Expected: `clean` (none of the launching terminal-host variables reach the headless agent).

## Source of truth

`rust/loopflow-execution/src/terminal_host.rs` owns the canonical terminal-host environment definition:

- `HOST_CONTEXT: &[&str]` — the explicit list used by static command builders (`work/link_receiver.rs::receiver_argv`, `os_process/detached.rs::shell_command`) and tests:
  - `REX_BIN_DIR`, `REX_SERVER`, `REX_SESSION`, `REX_BLOCK`, `REX_CLIENT` (probed via `rex __internal skill`, which documents `REX_CLIENT` alongside `REX_BLOCK` and `REX_SERVER`)
  - `CMUX_WORKSPACE_ID`, `CMUX_SOCKET_PATH`, `CMUX_SURFACE_ID` (`terminal_title.rs:109` reads `CMUX_SURFACE_ID`)
  - `HERDR_ENV`, `HERDR_SOCKET_PATH`, `HERDR_WORKSPACE_ID`, `HERDR_PANE_ID`
  - `TMUX`, `TMUX_PANE`
  - `LF_DESKTOP`
  - `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`
- `HOST_PREFIXES: &[&str] = &["REX_", "CMUX_", "HERDR_", "TMUX"]` — catches additional or future host-scoped variables (`HERDR_PLUGIN_CLICKED_URL`, `CMUX_QUIET`, `TMUX_TMPDIR`, new `REX_*` vars) without matching unrelated `LF_DESKTOP_*` benchmark/test variables.
- `pub(crate) fn is_host_context(name: &str) -> bool` — true when `name` is in `HOST_CONTEXT` or starts with any prefix in `HOST_PREFIXES`.
- `pub(crate) fn remove_host_context(command: &mut Command)` — calls `env_remove` for every entry in `HOST_CONTEXT` and for every key in `std::env::vars_os()` or `command.get_envs()` matching `is_host_context`.

### Choices made for review

1. **`TERM_PROGRAM` / `TERM_PROGRAM_VERSION` live directly in `HOST_CONTEXT`.** Every consumer of `HOST_CONTEXT` (`link_receiver`, `detached`, `server`, `configure_agent_env`, and `held_launch`, which already removes both before setting `TERM_PROGRAM=ghostty`) wants them stripped. Passed over a separate companion slice (`TERMINAL_PROGRAM_ENV`) that new consumers could omit.
2. **Prefix matching (`REX_`, `CMUX_`, `HERDR_`, `TMUX`) backs runtime stripping alongside the explicit `HOST_CONTEXT` slice.** `HOST_CONTEXT` remains required for static install-time generators (`link_receiver` `.desktop`/AppleScript) and `shell_command`'s `unset`, while `is_host_context` prevents unlisted host vars from leaking at runtime. Passed over maintaining only a fixed list.
3. **`codex app-server` strips host context unconditionally in `configure_agent_env`.** Even under `ApprovalPolicy::NativeClient`, `codex app-server` runs with `stdin=null, stdout=null` and survives across terminal viewers (`codex.rs:588-603`); its TUI client (`codex --remote ... resume`) is spawned by `NativeClient::new` (`native_session.rs:40`), which keeps host context on direct launches and strips it in held terminals. Passed over branching `configure_agent_env` by `ApprovalPolicy` to retain launching-pane env on a long-lived app-server.
4. **Include the 2-line `"REX_"` sibling fix in `swift/LoopflowMac/Services/ProcessEnvironment.swift`.** `launcherTerminalPrefixes` already strips `WARP_`, `CMUX_`, `HERDR_`, `TMUX`, `TMUX_PANE`, `TERM_PROGRAM`, and `TERM_PROGRAM_VERSION` when Desktop spawns children, and only missed `"REX_"`. Passed over leaving Desktop-launched-from-Rex out of scope.

## Affected surfaces and consumers

| Surface | Location | Change |
|---|---|---|
| Canonical host env list & helpers | `rust/loopflow-execution/src/terminal_host.rs` | Complete `HOST_CONTEXT`; add `is_host_context` and `remove_host_context`. |
| Link receiver | `rust/loopflow-execution/src/work/link_receiver.rs` | Automatically picks up the completed `HOST_CONTEXT` (including `CMUX_SURFACE_ID`, `REX_CLIENT`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`). |
| Detached processes | `rust/loopflow-execution/src/os_process/detached.rs` | Strip via `terminal_host::remove_host_context` in `spawn()` (covers `detached::run` / `transport::detach_current()` and `detached::start_lf`); also append `HOST_CONTEXT` to `shell_command`'s `unset` list. |
| Detached server & install helpers | `rust/loopflow-execution/src/installation/server/detached.rs`, `rust/loopflow-execution/src/installation/server.rs` | Call `terminal_host::remove_host_context` in `detached::start`, `refresh_after_promotion`, and `readiness_command`. |
| Terminal holder daemon | `rust/loopflow-execution/src/terminal_holder/client.rs` | Call `terminal_host::remove_host_context` in `spawn()` when starting `lf holder run`. |
| Headless & batch harnesses | `rust/loopflow-execution/src/harness/mod.rs`, `rust/loopflow-execution/src/agent/mod.rs` | Call `terminal_host::remove_host_context` in `configure_agent_env` (after `command.envs(&config.env)`), covering all 5 drivers in `HarnessKind::ALL` (`claude.rs`, `codex.rs` + its `read_inherited_config` probe, `opencode.rs`, `pi.rs`, `antigravity.rs`) and `claude --version`. Also strip `is_host_context` keys from `launch.env` in `agent/mod.rs::run_admitted_agent`. Keep `remove_caller_session_env` unchanged so `NativeClient::new` preserves real host context on direct interactive launches. |
| Held terminals & viewer placement | `rust/loopflow-execution/src/transport/registry.rs`, `rust/loopflow-execution/src/transport.rs`, `rust/loopflow-execution/src/transport/README.md` | Filter `!terminal_host::is_host_context(name)` in `held_launch` (replacing the duplicate `"TERM_PROGRAM"` / `"TERM_PROGRAM_VERSION"` entries) while keeping `("TERM_PROGRAM", "ghostty")`. Record non-Desktop viewer `host_placement()` in `transport.rs::view()` when `Event::Return` arrives (`attached && acknowledged`, before `answer_open("attached")`) so first-launch held terminals in Rex/cmux/Herdr/tmux still record `attached_terminal_id` without leaking `HOST_CONTEXT` into the held child. |
| Desktop child env (macOS) | `swift/LoopflowMac/Services/ProcessEnvironment.swift`, `swift/LoopflowTests/LocalWaveAgentLauncherTests.swift` | Add `"REX_"` to `launcherTerminalPrefixes` and cover `REX_*` in the environment sanitization test. |

## De-risked findings

- **First-launch host placement for held terminals in Rex/cmux/Herdr/tmux:** Traced `transport.rs:378` (`delegate`) -> `transport.rs:452` (`start_held`) -> `terminal_holder.rs:1017` -> `native_session.rs:534`. Desktop carries its pane ID across `SessionStart.placement` (`LF_TERMINAL_ID` + `LF_TERMINAL_TTY`), which is validated on the slave PTY (`held_desktop_launch_links_its_session_to_the_pane`). Rex, cmux, Herdr, and tmux pass `placement: None` (overloading `LF_TERMINAL_ID` would break `human_session.rs:1571` `departure_here()` and `desktop.rs:1447`). Previously, first-launch `attached_terminal_id` in multiplexers only worked because `HOST_CONTEXT` leaked into the held child so `native_session.rs:538` called `host_placement()`. Recording the viewer's own `host_placement()` inside `transport.rs::view()` on `Event::Return` (when `id` is `Some(held)`, `attached && acknowledged`, and `current_terminal_id().is_none()`, before `answer_open("attached")`) keeps `attached_terminal_id` populated on first launch and after held-terminal cycles without touching the server/holder wire protocol (`ServerOperation::SessionStart` / `wire::Launch`). Reattach already writes viewer placement in `human_session.rs:1307`.
- **`LF_DESKTOP` inside held terminals:** `service.rs:1555` (`held_env()`) already strips all `LF_*` (including `LF_DESKTOP`) for `session.continue` and `desktop.shell.start`. Stripping `LF_DESKTOP` in `held_launch` makes `session.start` consistent and stops a held terminal moved from Desktop to Rex or a plain terminal from still reporting `LF_DESKTOP`.
- **`REX_BIN_DIR` in `transport_tests.rs:592`:** Used only by the `lf open --host rex` caller to locate the isolated `rex` CLI when `PATH=/usr/bin:/bin`; inside Rex the viewer runs on the server's PATH and captures `bin_dir` in `RexLocation`, while the held child does not need `REX_BIN_DIR`.
- **`codex.rs` config probe & tool environment:** `codex.rs:69` (`read_inherited_config`) replays every `env` / `env_remove` entry from `command.get_envs()`, and `harness/mod.rs:61` (`conversation_environment`) drops `None` entries and only forwards `config.env` + `PATH` / `LF_BIN` / `LF_HOME` / `LOOPFLOW_DIRECTIVE_FILE` (plus job-budget vars). Stripping in `configure_agent_env` and `run_admitted_agent` covers both the app-server process and its probe/tool policy.

## Absent and error states

- Missing host variables in the launching shell: `remove_host_context` and `held_launch` are no-ops; `host_placement()` returns `None` without spawning any subprocess.
- Viewer `record_viewer_host_placement` in `transport.rs::view()`: best-effort per AGENTS.md. If `host_placement()` fails (e.g., Rex unreachable), the store is locked/unavailable, or no session/attachment exists for `held`, log at `debug` and continue relaying; never fail attachment or `answer_open("attached")`.
- Remote SSH viewers (`relay_over`, `relay_socket`): `id` is `None`, so `view()` does not attempt local store writes.
- Explicit overrides via `inherit` callback in `detached::spawn`: `remove_host_context` runs before `inherit(&mut command)`, so an explicit test or caller override in `inherit` still wins if ever needed.

## Operational boundary

- Zero extra subprocesses for non-multiplexer terminals: `is_host_context` and `remove_host_context` inspect only in-memory strings and `std::env::vars_os()`.
- Viewer placement recording runs `host_placement()` (which invokes `rex whoami --json` with the existing 2s `HOST_TIMEOUT` only when `in_rex()`) at most once per `Event::Return` in a local multiplexer viewer — identical cost to the call previously executed in `native_session::run`, moved to the process that actually owns the viewer environment.

## Security and privacy

No credentials, secrets, auth flows, outbound network traffic, or deployment paths change (`HOST_CONTEXT` contains only local terminal-host routing/identity variables). `lf security-review` is not required.

## Exclusions

- Direct interactive launches (`lf`, `lf -i`, bare chats) intentionally retain real terminal-host context so `terminal_title.rs`, `native_session.rs`, `open.rs`, and provider hooks (like Rex's `SessionStart`) accurately reflect the live terminal they run in.
- Server/holder wire schemas (`ServerOperation::SessionStart`, `terminal_holder::wire::Launch`) and Swift `ServerProtocol.swift` are unchanged.
- `rust/loopflow-execution/tests/support/ambient.rs` is left as-is unless a test suite surfaces ambient contamination.

## What goes

- Hard-coded `"TERM_PROGRAM"` and `"TERM_PROGRAM_VERSION"` entries in `rust/loopflow-execution/src/transport/registry.rs::held_launch` (replaced by `!crate::terminal_host::is_host_context(name)`).
- No dead code, fallback paths, or dual lists remain.

## Passes

This change fits cleanly into two passes (small, cohesive diff landing in one PR):

1. **Core stripping across all spawn boundaries + viewer placement handoff.**
   - Complete `HOST_CONTEXT` and add `is_host_context` / `remove_host_context` in `terminal_host.rs` with unit tests.
   - Wire `remove_host_context` into `os_process/detached.rs` (`spawn` + `shell_command`), `installation/server/detached.rs`, `installation/server.rs`, `terminal_holder/client.rs`, `harness/mod.rs::configure_agent_env`, and `agent/mod.rs::run_admitted_agent`.
   - Wire `!is_host_context` into `transport/registry.rs::held_launch`, add viewer host-placement recording on `Event::Return` in `transport.rs::view()`, update `transport/README.md`, and add `"REX_"` to `swift/LoopflowMac/Services/ProcessEnvironment.swift`.
   - Proves the core design by running existing `link_receiver`, `registry_tests`, `launch_matrix`, `work_open_tests`, and `transport_tests`.
2. **Regression tests across every boundary and harness.**
   - `os_process/detached.rs`: verify a process spawned via `detached::spawn` (and `shell_command`) from an environment carrying `REX_BLOCK`, `REX_SERVER`, `REX_SESSION`, `REX_BIN_DIR`, `REX_CLIENT`, `CMUX_*`, `HERDR_*`, `TMUX*`, `LF_DESKTOP`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION` sees none of them.
   - `installation/server/detached.rs`: unit-test the command builder strips host context while setting `LF_HOME` / `LF_BIN`.
   - `harness/mod.rs` + `harness/launch_matrix.rs`: verify every member of `HarnessKind::ALL` strips host context on headless launches (`Batch`, `Worker`) while direct interactive launches (`Chat`, `WorkSession` outside a held terminal) keep real host context (and Codex's background `app-server` strips it).
   - `transport/registry_tests.rs`: extend `held_children_get_ghostty_identity_and_default_terminal_colors` (or add a focused sibling test) to verify held children strip `HOST_CONTEXT` and prefix-matched host vars while keeping `TERM_PROGRAM=ghostty`.
   - `transport_tests.rs`: verify a held terminal launched from a multiplexer viewer (e.g., `CMUX_*` / `TMUX*`) strips host context inside the held child while still recording the viewer's `attached_terminal_id`.
   - `swift/LoopflowTests/LocalWaveAgentLauncherTests.swift`: assert `REX_*` vars are stripped by `GUIProcessEnvironment.enriched`.

## Done when

- A detached process spawned via `os_process::detached` (`spawn`, `run`, or `start_lf`) sees none of `REX_*`, `CMUX_*`, `HERDR_*`, `TMUX*`, `LF_DESKTOP`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`.
- A detached `lf server run` and `lf holder run` inherit none of those terminal-host variables.
- Every harness in `HarnessKind::ALL` strips terminal-host context on headless/batch launches (`launch_matrix` passes), while direct interactive launches keep their real host context.
- Held terminals strip terminal-host context while setting `TERM_PROGRAM=ghostty`, and first-launch held terminals viewed in Rex/cmux/Herdr/tmux still record their viewer's placement (`attached_terminal_id`) so `lf open --focus` and agent `lf open` work as before.
- `cargo fmt`, the targeted Rust suites, and the Swift `LocalWaveAgentLauncherTests` pass.
