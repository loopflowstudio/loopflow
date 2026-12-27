# Plan: Copy program-drawn selections across Machines via OSC 52

## Outcome & demo

Held interactive Sessions on a remote Machine (such as `mini`) run under `lf server` without `SSH_*` variables, and Loopflow never forges them. Probing the live Machine environment and every supported provider establishes two concrete actions:

1. **Pi** gains cross-Machine clipboard copy out of the box on every held terminal (work Sessions and Desktop Shell panes alike) via its own documented opt-in `PI_CLIPBOARD_OSC52=1`, defaulted once in `held_environment()` (preserving any explicit override such as `PI_CLIPBOARD_OSC52=0`).
2. **OpenCode** already emits OSC 52 unconditionally alongside host clipboard writes (`destination: "all-available"` in OpenCode's TUI / `@opentui/core`), and Loopflow's live held-terminal stream already delivers live OSC 52 while stripping historical OSC 52 on fresh-attach snapshots.
3. **Codex** (plus **Claude Code** and **Antigravity**) have no per-program OSC 52 setting today (`openai/codex#53208`). On remote macOS or desktop-session Machines, their native clipboard write succeeds locally so they never emit OSC 52; on headless Linux Machines with no display server, Codex already falls back to OSC 52. We keep and sharpen this documented limit in `docs/surfaces.md` and `docs/dev/environment.md` instead of forging `SSH_*` or multiplexer markers.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib \
  'transport::registry::tests::held_' < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib \
  'transport::registry::tests::live_viewer_receives_osc52_unchanged' < /dev/null
```

Proves:
- Every held start (Session or Shell) carries `PI_CLIPBOARD_OSC52=1`, leaves `SSH_TTY`/`SSH_CONNECTION`/`SSH_CLIENT` absent, and keeps an explicit `PI_CLIPBOARD_OSC52=0`. Direct chats never pass through `held_environment()`, so they stay untouched by construction.
- A live attached viewer of a held terminal receives `\x1b]52;c;<base64>\x07` verbatim on `Tag::Out`. (Snapshot stripping is already pinned by the existing gap-replay test in `registry_tests.rs` and by the OSC allowlist in `replay::history`.)

---

## Probe findings

### What a held program on `mini` sees at launch
- Probed live `lf server run` (LaunchAgent `com.loopflow.server.plist`) and a clean login shell (`env -i HOME=... /bin/zsh -ilc env`) on `mini`: `SSH_TTY`, `SSH_CONNECTION`, and `SSH_CLIENT` are **unset** (only `SSH_AUTH_SOCK` is present).
- `MachineEnvironment::snapshot()` (`rust/loopflow-execution/src/os_process/machine_environment.rs`) captures the Machine's interactive login shell once at server startup and drops `LF_*`, `TERM`, `COLORTERM`.
- `held_environment()` (`rust/loopflow-execution/src/transport/registry.rs`) strips `HOST_CONTEXT` (`REX_*`, `CMUX_*`, `HERDR_*`, `TMUX`, `TMUX_PANE`, `LF_DESKTOP`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`) and sets `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=ghostty`. `held_start()` adds `LF_HELD_TERMINAL=<id>`.
- **WorkSession vs Chat:** Held WorkSessions (`prepare_held_provider` → `LaunchKind::WorkSession`) run inside `terminal_holder` with `terminals.machine_environment(&machine)` and `LF_HELD_TERMINAL` set; no caller `SSH_*` travels in `session.open`. Direct Chats (`LaunchKind::Chat` via `native_session::run` or `standalone::run`) inherit the caller's shell directly (so `SSH_*` is naturally present over SSH and native clipboard is already local otherwise). Headless (`Batch`/`Worker`) has no interactive TUI selection.

### Sibling-provider matrix (`HarnessKind::ALL`)

| Harness | Upstream / binary probe | Behavior on held macOS (`mini`, `TERM_PROGRAM=ghostty`, no `SSH_*`) | Per-program OSC 52 option | Decision |
|---|---|---|---|---|
| **Pi** | `badlogic/pi-mono` `packages/coding-agent/src/utils/clipboard.ts` | `isRemoteSession()` checks `SSH_CONNECTION \|\| SSH_CLIENT \|\| MOSH_CONNECTION \|\| PI_CLIPBOARD_OSC52 === "1"`. Without it, macOS `getNativeClipboard`/`pbcopy` succeeds and OSC 52 is skipped. | `PI_CLIPBOARD_OSC52=1` (writes native first, then emits `\x1b]52;c;<b64>\x07` up to 100,000 base64 chars). | **Configure** in `held_environment()` for every held terminal (unless `PI_CLIPBOARD_OSC52` is already set). |
| **OpenCode** | `anomalyco/opencode` `packages/tui/src/clipboard.ts` + `anomalyco/opentui` `packages/core/src/lib/clipboard.ts`, `packages/native/src/terminal.zig` | Calls `clipboard.writeText(payload, { destination: "all-available" })`, writing host clipboard then OSC 52 unless `osc52_support === "unsupported"`. `terminal.zig` starts `.unknown` and treats `!= .unsupported` as allowed; `lf` strips `TMUX`, so raw OSC 52 is emitted without DCS wrapping. | None needed (already emits OSC 52). | **No code change**; document as working. |
| **Codex** | `openai/codex` `codex-rs/tui/src/terminal_capabilities.rs`, `clipboard_copy.rs`, installed `codex-cli 0.180.0`, `openai/codex#53208` | `ClipboardCapabilities::detect()` chooses `FallbackOsc52` for `TerminalName::Ghostty` without `SSH_TTY`/`SSH_CONNECTION`/`TMUX`/`HERDR_ENV`/`HC_TERMINAL_ID`. On macOS `arboard` succeeds locally so OSC 52 is never sent. On headless Linux (no display), `arboard` fails and it falls back to OSC 52 (≤100 KB raw). | **None** (open upstream request `openai/codex#53208`). | **Keep documented limit** on remote macOS/desktop Machines; never forge `SSH_*`, `HERDR_ENV`, `HC_TERMINAL_ID`, or `TERM_PROGRAM=rex`. |
| **Claude Code** | Installed `claude 2.1.346` binary strings | Native clipboard (`pbcopy`/addon) on macOS without `SSH_*`; OSC 52 (`]52;c;`) gated on remote/SSH or missing native clipboard. | **None** found (`CLAUDE_CODE_OSC52` absent). | **Keep documented limit** on remote macOS/desktop Machines. |
| **Antigravity** | Installed `agy` binary (`store.OSC52Clipboard`, `detectOSC52Support`) | Has `AGY_CLI_OSC94`, `AGY_CLI_OSC7501`, `AGY_CLI_FORCE_OSC8`, no OSC 52 force override. | **None** found. | **Keep documented limit** on remote macOS/desktop Machines. |

---

## Noun inventory

| Noun | Disposition | Reason |
|---|---|---|
| `PI_CLIPBOARD_OSC52` | **survives** (existing Pi env var, newly defaulted in `held_environment()`) | Pi's own dedicated opt-in for daemon/multiplexer-held sessions; emits OSC 52 alongside native copy with zero side effects on other Pi behavior. A capability switch like `TERM_PROGRAM=ghostty`, not a location claim like `SSH_*`. |
| `WITHIN_ENV` (`LF_HELD_TERMINAL`) as an OSC 52 gate | **deleted** (concept review) | Gating in `Pi::open()` reached only Pi work Sessions; `pi` typed in a Desktop Shell pane on `mini` never passes through `Pi::open()`. "The screen is elsewhere" is a fact about the held terminal, so `held_environment()` states it and no gate is read. |
| `held_environment()` (`TERM_PROGRAM=ghostty`) | **survives** (gains one default) | Single owner of what a held terminal tells its programs. Continues scrubbing `HOST_CONTEXT`, never synthesizes `SSH_*`, and defaults `PI_CLIPBOARD_OSC52=1` via `entry().or_insert_with()`. |
| `loopflow-terminal` `replay::history` OSC 52 filter | **survives** (unchanged) | Strips OSC 52 from fresh-attach snapshots so reconnecting/attaching never overwrites the clipboard with stale copies, while live `Tag::Out` streams OSC 52 unmodified. |
| `GhosttyManager` / `GhosttyRuntime` `write_clipboard_cb` | **survives** (unchanged) | Desktop (Mac) and Mobile (iOS) already accept live OSC 52 writes (`clipboard-write = allow` default; Mac `confirm_read_clipboard_cb` allows `GHOSTTY_CLIPBOARD_REQUEST_OSC_52_WRITE` for `ask` and respects personal `deny`) and deny OSC 52 reads (`GHOSTTY_CLIPBOARD_REQUEST_OSC_52_READ`). |
| Forged `SSH_*` / `HERDR_ENV` / `HC_TERMINAL_ID` / `TERM_PROGRAM=rex` | **deleted** (rejected) | Explicitly prohibited for `SSH_*`; forging multiplexer/terminal identities causes collateral regressions in Codex (paste routing, file-link host resolution, live palette, startup probes) and leaks into child commands. |
| New `lf` config flag / CLI option for OSC 52 | **deleted** (rejected) | No second toggle needed: Pi's own `PI_CLIPBOARD_OSC52=0` already lets a person opt out in env/config, and Desktop respects personal Ghostty `clipboard-write = deny`. |

Migration-only pieces: none.

---

## Source of truth & affected surfaces

- **Canonical launch env assembly:**
  - `rust/loopflow-execution/src/transport/registry.rs` (`Registry::machine_environment`, `held_environment`, `held_start`) owns the base Machine env for held terminals.
  - `held_environment()` defaults `PI_CLIPBOARD_OSC52=1` via `.entry(...).or_insert_with(...)`. It runs in `machine_environment()` (Sessions via `session_runtime.rs`, Shell panes via `desktop/shells.rs`) and again in `held_start()` over the final launch env, so a value from the login shell or `lf` config survives.
- **Canonical PTY transport & replay:**
  - `rust/loopflow-execution/src/terminal_holder.rs` → `rust/loopflow-execution/src/transport/hosted.rs` (`deliver_chunk` / `Tag::Out`) streams live OSC 52 bytes verbatim to every attached viewer.
  - `rust/loopflow-terminal/src/replay.rs` (`history`) strips OSC 52 from `Tag::Snapshot` on fresh attach.
  - `rust/loopflow-execution/src/transport/relay.rs` + `wire.rs` (`Scanner`) passes non-APC escape sequences (including OSC 52) through untouched to Desktop, Rex, Ghostty, iTerm2, Kitty, tmux, or any attached terminal.
- **Viewers (verified, no code changes required):**
  - Loopflow Desktop (`swift/LoopflowMac/Services/Ghostty/GhosttyManager.swift`): `write_clipboard_cb` updates `NSPasteboard.general`; `confirm_read_clipboard_cb` allows `GHOSTTY_CLIPBOARD_REQUEST_OSC_52_WRITE` and denies `GHOSTTY_CLIPBOARD_REQUEST_OSC_52_READ`.
  - Loopflow Mobile (`swift/LoopflowiOS/GhosttySurface.swift`): `GhosttyRuntime` uses default `clipboard-write = allow` and `write_clipboard_cb` updates `UIPasteboard.general.string`; denies OSC 52 reads.
- **Docs written (in place):**
  - `docs/surfaces.md` (`### Copy in terminal panes`): per-program cross-Machine behavior (Pi and OpenCode via OSC 52 with replay stripping; Codex/Claude Code/Antigravity native-only on remote macOS/desktop Machines with **Shift-drag** + **⌘C** workaround; Codex headless Linux fallback; personal Ghostty `clipboard-write = deny` caveat).
  - `docs/dev/environment.md` (`## Terminal-host context`): `TERM_PROGRAM=ghostty`, `PI_CLIPBOARD_OSC52=1` default with override preservation, no forged `SSH_*` or multiplexer markers, and Codex's headless-only OSC 52 fallback.
- **Absent / error states:**
  - Explicit `PI_CLIPBOARD_OSC52=0` (or empty) in Machine/config env is preserved, disabling Pi OSC 52 without error.
  - Oversized payloads (>100,000 base64 chars in Pi ≈ 75 KB raw; >100,000 raw bytes in Codex headless fallback) are rejected by the provider itself without crashing or corrupting the PTY stream; `loopflow-terminal`'s ring scanner bounds oversized control strings (`terminal_oversized_strings_do_not_wedge_replay_or_pollute_history`).
  - If a viewer's terminal denies OSC 52 (e.g. Ghostty `clipboard-write = deny` or Apple Terminal), the OSC 52 sequence is silently ignored and **Shift-drag + ⌘C** remains available.

---

## Boundaries & security

- **Size & ring limits:** OSC 52 sequences emitted by Pi are capped at 100,000 base64 bytes (~75 KB raw), well inside `terminal_holder`'s 2 MiB ring and `wire::MAX_PAYLOAD`. Oversized control strings cannot wedge `loopflow-terminal`'s parser.
- **Replay safety:** Fresh-attach snapshots strip OSC 52 (`replay::history`), so opening or reattaching a Session never overwrites the local clipboard with an earlier copy.
- **Clipboard read protection:** Both Desktop (`GhosttyManager.swift`) and Mobile (`GhosttySurface.swift`) deny `GHOSTTY_CLIPBOARD_REQUEST_OSC_52_READ`, so remote programs cannot exfiltrate local clipboard contents via OSC 52 `?` queries.
- **User opt-out respected:** Desktop does not override a person's personal `~/.config/ghostty/config` `clipboard-write = deny`, and `held_environment()` does not overwrite an explicit `PI_CLIPBOARD_OSC52` setting.
- **Multi-viewer behavior:** Live `Tag::Out` broadcasts to all currently attached viewers of that Session, matching standard shared-terminal semantics; detached Sessions emit nothing to unattached viewers and snapshots strip it.
- **`lf security-review` needed?** No. No auth, secrets, outbound network paths, or untrusted input parsers change; clipboard read remains denied and no `SSH_*` or host credentials are forged.

---

## What goes

- **Deleted files/symbols:** None (no deprecated wrappers or dead code introduced or retired).
- **Exclusions (passed over):**
  - Do **not** forge `SSH_TTY`, `SSH_CONNECTION`, `SSH_CLIENT`, `HERDR_ENV`, `HC_TERMINAL_ID`, `TMUX`, or `TERM_PROGRAM=rex` for Codex or any other held program.
  - Do **not** add an `lf` config key or CLI flag for OSC 52.
  - Do **not** modify `swift/LoopflowMac/` or `swift/LoopflowiOS/` (Desktop and Mobile already handle live OSC 52 writes and deny OSC 52 reads; this Task runs on the `code` flow).
  - Do **not** change `pi.rs`, `opencode.rs`, `codex.rs`, `claude.rs`, or `antigravity.rs` (OpenCode already emits OSC 52; Codex/Claude/Antigravity have no upstream per-program OSC 52 toggle yet).

---

## Passes

### Pass 1 — Default Pi's OSC 52 on held terminals, pin live OSC 52 transport, and update docs

1. **`rust/loopflow-execution/src/transport/registry.rs`**:
   - In `held_environment()`, after `TERM_PROGRAM`, add `env.entry("PI_CLIPBOARD_OSC52".into()).or_insert_with(|| "1".into());`.
2. **`rust/loopflow-execution/src/transport/registry_tests.rs`**:
   - Extend or add a `held_`-prefixed test beside the existing held-environment assertions: a held start carries `PI_CLIPBOARD_OSC52=1`, has no `SSH_TTY`/`SSH_CONNECTION`/`SSH_CLIENT`, and keeps an explicit `PI_CLIPBOARD_OSC52=0` supplied in the launch env.
   - Add `live_viewer_receives_osc52_unchanged`: a held terminal emits `\x1b]52;c;Y3Jvc3MtbWFjaGluZQ==\x07` and an already-attached viewer receives those exact bytes on `Tag::Out`. Do not re-assert snapshot stripping; the gap-replay test already does.
3. **`docs/surfaces.md` & `docs/dev/environment.md`**:
   - `### Copy in terminal panes` in `docs/surfaces.md` says what a person sees: copies made inside Pi and OpenCode arrive on this Mac from any Machine; for Codex, Claude Code, and Antigravity running on another Mac, use **Shift-drag** then **⌘C**; a personal Ghostty `clipboard-write = deny` turns OSC 52 copies off. No version numbers or upstream file paths.
   - `## Terminal-host context` in `docs/dev/environment.md` records `TERM_PROGRAM=ghostty`, that held launches never forge `SSH_*`, that held terminals default `PI_CLIPBOARD_OSC52=1`, and (one sentence) that Codex falls back to OSC 52 only where the Machine has no native clipboard.
4. **Verify:**
   - Run the two focused commands under **Headless acceptance check** (with `LF_*` unset and `< /dev/null`).
   - Run `cargo fmt --check` and `uv run python scripts/check_repo_rules.py`.

---

## Deferred findings

For `ship-review`; none blocks the outcome.

- **Unobserved end to end.** The headless checks prove the variable is set and the bytes pass. That Pi then emits OSC 52, and that OpenCode already does, rests on reading upstream source. Manual check: from Desktop on the laptop open a Pi Session on `mini`, copy a reply inside Pi, paste on the laptop; repeat with OpenCode and with `pi` in a Shell pane.
- **Same-Mac double write.** On the laptop's own Machine, Pi writes natively and then emits OSC 52 with the same text. Desktop accepts silently; a plain Ghostty viewer with `clipboard-write = ask` would prompt per copy. No real case yet. The holder cannot know where its viewers are, so no locality gate.
- **Transport names a provider variable.** `held_environment()` now carries `PI_CLIPBOARD_OSC52`. Alternative considered: gate in `Pi::open()` (misses Shell panes). If a second provider ships a switch (`openai/codex#53208`), add it beside this one; at three, move to a harness-supplied table.
- **Provider matrix is a snapshot.** Codex 0.180.0, Claude 2.1.346 and `agy` findings came from installed binaries on one day; recheck when upstream adds an OSC 52 option.
