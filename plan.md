# Plan: Resolve relative Session links from tool-call working directory

## Outcome & demo

When an agent runs a command inside a subdirectory during a Session — whether via shell `cd subdir && rg …` (Claude, Pi, Codex, OpenCode, Antigravity) or an explicit tool working-directory argument (`workdir`, `cwd`, `Cwd`, `working_directory`, `workingDirectory`) — relative file links in that Session resolve against the subdirectory before falling back to the checkout root, even though the Session terminal's OSC 7 stays at the provider launch root. This works in both **Chat** and **TUI** panes on Loopflow Desktop and Loopflow Mobile, for local and remote Machines, and for live, ended, headless, Work, and bare/unbound Sessions.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-harness --lib transcript:: && \
  cargo test -p loopflow-model --lib contract:: && \
  cargo test -p loopflow --test schema_contracts && \
  swift test --package-path swift --filter 'TerminalHyperlinkTests|WorkDesktopNavigationTests|SessionChatViewTests|SessionLinksTests|DTOFixtureTests|ServerProtocolTests'
```
Specifically proves end-to-end:
1. Across all five harnesses (`Claude`, `Codex`, `OpenCode` including oversized SQLite projection, `Pi`, `Antigravity`) plus copied transcripts, `session_transcript_page` emits `working_directory` on `TranscriptItemContent::Tool` for a leading `cd subdir && rg …`, explicit `workdir`/`cwd`/`Cwd` inputs, and a Claude record whose own `cwd` already sits in a subdirectory (`Bash("rg …")` after an earlier `cd swift && …`); a `cd` whose target is not a plain literal (`$VAR`, `~`, `-`, globs, control characters) yields `null`.
2. In Desktop TUI (`WorkDesktopNavigationTests`), a Session whose OSC 7 remains at the checkout root resolves `./Package.swift:4`, `Loopflow/Foo.swift:2`, `../AGENTS.md:12`, and colliding `./README.md` against the most recent tool-call directory first, falls back to earlier tool-call directories and the checkout root on `.missing`, and reveals local subdirectory folders in Finder.
3. In Chat (`SessionChatViewTests` + `SessionLinksTests`), bare file references, Markdown links, and `.file` tool subjects resolve against tool-call working directories preceding that item (so scrolling up to an earlier turn uses that turn's subdirectory, not a later turn's).
4. On Mobile (`SessionTerminalTests` + `SessionChatTests`), both raw Session terminal taps and Chat taps resolve through `CheckoutFileReference` with zero extra `client.file` probes when no subdirectory exists or the file is already in `workChanges`.

## Noun inventory

| Noun | Disposition | Notes |
|---|---|---|
| `TranscriptItemContent::Tool.working_directory: Option<String>` | **survives** | Required-nullable wire field on the canonical transcript tool item (Rust `loopflow-model` + Swift `SessionTranscriptContract` + `ChatItem.Content.tool`). One meaning: the directory this command ran in, as the transcript records it. `null` means **not recorded** — never "ran at the checkout root". Absolute when the transcript records a base (Claude record `cwd`, Codex `workdir`, Antigravity `Cwd`), otherwise relative to the launch directory. Set on `Runs` tools only. |
| `tool_working_directory` (Rust helper in `loopflow-harness::transcript`) | **survives, narrowed** | Base = the recorded directory (explicit `workdir`/`cwd`/`Cwd`/`working_directory`/`workingDirectory` key, else the Claude record's own `cwd`), joined with one **leading** `cd <plain-or-quoted literal>` followed by `&&` or `;` (after `bash -lc "…"` unwrapping). Anything else in the command is not lexed. No `pushd`, subshell, or chained-`cd` handling and no path normalization in Rust: Swift's `checkoutRelativePath` is the one owner of normalization and confinement. |
| `CheckoutFileReference.fallbacks: [String]` (replacing `fallback: String?`) | **collapsed** | Ordered candidates `[path] + fallbacks`. `resolvedPath(state:)` is the one owner of order: it probes every candidate but the last and returns the first that is not `.missing`. Platform shortcuts (Mobile `workChanges`, Desktop `localDirectory`) live inside the `state` closure for that one candidate, so a shortcut can never reorder candidates. Zero RPCs when `fallbacks.isEmpty`. |
| `TerminalHyperlink.File.directories: [String]` (replacing `directory: String?`) | **collapsed** | One ordered list of base directories instead of an OSC 7 scalar beside a `toolDirectories` list. Callers compose it: Session TUI passes `toolWorkingDirectories() + [reportedDirectory]`, Chat passes `toolWorkingDirectories(before:)`, Shell panes pass `[reportedDirectory]`. `reference(in:)` joins each base with the path through `checkoutRelativePath`, dedupes keeping the first, and appends the checkout-root reading last. `..` is allowed when `directories` is non-empty. |
| `ChatTranscript.toolWorkingDirectories(before:limit:)` | **collapsed** | Pure query on existing `ChatTranscript`: the distinct non-null `working_directory` values of tools up to an item (Chat) or the tail (TUI), most recent first, capped at `limit = 8`. It reads no tool `effect` and synthesizes nothing from `null`. |
| Hook-driven OSC 7 mutation (`PostToolUse` -> `output.directory`) | **deleted / rejected** | Passed over after probing: (1) `PostToolUse` is skipped by `steer_gate` on ~99% of Claude/Codex calls and absent in OpenCode; (2) OSC 7 is a single scalar per terminal so a second tool in another subdir or root clobbers earlier links; (3) `output.directory` emits `Event::Directory` which `chdir`s CLI relays and misleads terminal hosts about the checkout root; (4) does nothing for Chat. |
| Linkifying raw tool `output` payloads in Chat | **deleted / out of scope** | Tool output code wells in Chat are intentionally plain mono text (not linkified); only existing Session link surfaces (TUI terminal links + Chat prose, Markdown links, and `.file` tool subjects) change. |

**Migration / wire-only pieces:**
- Bump protocol `REVISION` and `MIN_REVISION` from `51` to `52` in `rust/loopflow-execution/src/machine/wire.rs` and `swift/Loopflow/Services/ServerProtocol.swift`.
- Pin `working_directory` in `tests/fixtures/dto/session_transcript.json`, `rust/loopflow-execution/tests/fixtures/dto/server/{hello,status,welcome,session_transcript_answer}.json`, and regenerate `tests/fixtures/dto/server_schema.json`.
- Add upgrade note `release/unreleased/transcript-tool-working-directory.md`.
- Zero SQLite migrations or storage changes.

## Source of truth & affected surfaces

- **Canonical producer:** `loopflow-harness::transcript` extracts `working_directory` once per tool call in `Turns::tool_as` (`rust/loopflow-harness/src/transcript/mod.rs`) and `copied::read_turns` (`rust/loopflow-harness/src/transcript/page/copied.rs`). For oversized OpenCode SQLite rows (`> 512 KiB`), `rust/loopflow-harness/src/transcript/page/sqlite.rs` extends `SUBJECT_FIELDS_JSON` to also project explicit working-directory keys (bounded to 1024 bytes) alongside `COMMAND_SUBJECT_KEYS`.
- **Cross-harness & launch coverage:**
  - **Claude** (`Bash`, no `cwd` arg): the record's own top-level `cwd` joined with a leading `cd`. Claude's shell keeps its directory between calls, and the next record's `cwd` says so (measured below), so `Bash("rg …")` after `cd swift && …` carries `<checkout>/swift` with no parsing, and a relative `cd Loopflow` from there resolves to `swift/Loopflow`.
  - **Codex** (`exec_command` / `shell_command` / `local_shell` / `container.exec`): explicit `"workdir"` / `"cwd"` combined with any `cd` in `"cmd"` / `"command"` (including argv `["bash", "-lc", "…"]`).
  - **OpenCode** (`bash` / `shell` in SQLite): explicit `"workdir"` / `"cwd"` combined with any `cd` in `"command"`, including oversized-row SQLite projection.
  - **Pi** (`bash` JSONL `toolCall`): extracted from `arguments.command`.
  - **Antigravity** (`run_command` in `transcript_full.jsonl`): explicit `"Cwd"` combined with any `cd` in `"CommandLine"`.
  - **Work sessions vs chat/bare launches:** Both Work sessions and unbound/chat Sessions stream `session.transcript` to Desktop (`SessionTranscriptStore` stays active in both `.chat` and `.terminal` presentations) and Mobile (`SessionTranscriptStream` stays resumed behind `rawChatTerminal`). External terminals (`lf open` in Rex/Ghostty/cmux/tmux) receive only PTY OSC 7 and keep launch-root OSC 7 — intentionally untouched so CLI relays do not `chdir` into transient subshells. Shell panes (`⌘J` / Companion → Shell) pass `[reportedDirectory]` alone and keep the OSC 7 behavior from `a06db7`.
- **Precedence & absent/error semantics:** one rule — recorded directories in recency order, checkout root last.
  1. **Tool-call working directories**, most recent first (8 distinct). Every entry is a recorded fact. A recorded directory equal to the checkout root (Codex `workdir`, a Claude record `cwd` back at the root) takes its place in that order, so a recent root command beats a stale subdirectory on a filename collision because the transcript says so. A `null` contributes nothing.
  2. **OSC 7** (`reportedDirectory`), after the tool directories. In a Session TUI it is the provider launch root and collapses into rule 3 through dedupe; in a Shell pane it is the only entry.
  3. **Checkout root** is appended when no recorded directory already gave that reading. Whichever candidate ends the list is returned unprobed: if every earlier one is `.missing`, it is the only reading left.
  4. **Absent / invalid:** a directory outside the checkout, `~`, control/bidi/NUL characters, or `..` escaping the checkout is dropped by `checkoutRelativePath`. A missing/unreachable Machine error during probing surfaces verbatim (fall back only on confirmed `.missing`).
- **Affected Swift surfaces (no visual/UI chrome changes):**
  - `swift/Loopflow/Models/Contract/SessionTranscriptContract.swift` & `swift/Loopflow/Views/Chat/ChatTranscript.swift` & `SessionTranscriptWindow.swift`: wire field + `toolWorkingDirectories(before:limit:)`.
  - `swift/Loopflow/Models/TerminalHyperlink.swift`: multi-candidate `CheckoutFileReference`, `directories:` on `TerminalHyperlink` initializers (`target:`, `path:line:`, `url:`) replacing `directory:`, and relative/absolute base resolution inside `reference(in:)`.
  - `swift/Loopflow/Views/Chat/SessionChatView.swift` & `ChatTimelineRowViews.swift`: per-item `openURL` routing so `MarkdownReference.file`, Markdown relative links, and `.file` tool subjects pass `toolWorkingDirectories(before: item.key)` to `actions.openLink`.
  - `swift/LoopflowMac/Services/Ghostty/{GhosttyTerminalView,GhosttyManager}.swift` & `WorkSessionDeckView.swift` & `WorkWindow.swift`: wire `directories` closure from `presentation.transcript`, update hover check, and probe candidates in `openFileLink` (checking `localDirectory` before `workspaceFile` so local folders reveal in Finder without failing a file read).
  - `swift/LoopflowiOS/{TerminalView,SessionTerminal,TaskWorkspaceView,SessionChatContainerView}.swift`: wire `directories` closure from `sessionStream` into `SessionTerminal`, and update `SessionFileReferenceView` to resolve through `reference.resolvedPath`, answering a candidate from `changes.files` before `client.file` inside the `state` closure.
  - `docs/surfaces.md` & `docs/telemetry.md`: update Desktop/Mobile link resolution notes and the `lf session transcript --json` tool contract.

## Visual Intent

No visual, layout, chrome, typography, or theme changes are introduced. Existing link hit targets, cursors, hover notices, Companion → Files, and Mobile file/diff sheets render unchanged; only the resolved checkout path changes when a relative Session link targets a tool-call subdirectory.

## Boundaries & security

- **Untrusted input confinement:** Tool inputs (`command`, `workdir`, `cwd`, `Cwd`) come from model/provider transcripts and are treated as untrusted.
  - Rust reads one leading `cd` purely as data (no shell execution); a target with control/bidi/NUL chars, `~`, `-`, globs, or substitutions (`$`, `` ` ``) is not a literal and yields `null`. `working_directory` is capped at 1024 UTF-8 bytes.
  - Swift resolves every directory and joined target through `checkoutRelativePath(_:in:)` so directories or `..` segments escaping the checkout are dropped and never reach `workspaceFile` or Finder.
  - Existing symlink/launcher/executable guards (`openableURL`, `localDirectory`) stay intact. No auth, secrets, or outbound data change (`lf security-review` not required beyond standard review).
- **Latency & probe bounds:**
  - `toolWorkingDirectories(before:limit:)` caps distinct directories at `8`; when every recorded directory is the checkout root, dedupe leaves one candidate -> 0 extra RPCs.
  - `CheckoutFileReference.resolvedPath` stops on the first non-`.missing` candidate (or first `workChanges` match on iOS / local folder on Desktop), and never masks network/server errors as `.missing`.
  - `SessionTranscriptPage` byte budget (`256 KiB`) is unaffected: `working_directory` is `null` on every non-`Runs` tool and one bounded path on `Runs` tools.
- **Recovery / stale transcripts:** Cached or delayed transcripts degrade cleanly to OSC 7 + checkout root until the next transcript push arrives; incompatible pre-rev-52 cached tails reload cleanly without losing drafts or steers.

## What goes

- Replace `CheckoutFileReference.fallback: String?` with `fallbacks: [String]` (updating its initializer and all callers/tests in the same change; no legacy single-fallback adapter left behind).
- Replace `TerminalHyperlink.File.directory: String?` with `directories: [String]` (default `[]`), updating `init(target:directory:)` and its callers in the same change; no OSC 7 scalar survives beside the list.
- Exclusions: no GhosttyKit patch changes, no `transport/output.rs` or `relay.rs` OSC 7 hacks, no Chat tool-output linkification, no `f2` root-level `..` changes (tracked separately).

## Passes

### Pass 1 — Rust extraction, wire contract rev 52, and fixtures (de-risks parsing & cross-harness shape)
- Add `working_directory: Option<String>` (`#[serde(deserialize_with = "Option::deserialize")]`) to `TranscriptItemContent::Tool` in `rust/loopflow-model/src/contract/session_transcript.rs`.
- Implement `tool_working_directory` (recorded base from explicit keys or the Claude record `cwd`, one leading literal `cd`, safety bounds) in `rust/loopflow-harness/src/transcript/` and wire it into `Turns::tool_as`, `page.rs`, `page/copied.rs`, and `page/sqlite.rs` (`SUBJECT_FIELDS_JSON`).
- Before pinning fixtures, confirm the Codex and OpenCode directory key names against one real rollout each; the concept review could only measure Claude transcripts.
- Bump protocol `REVISION`/`MIN_REVISION` to `52` in Rust (`wire.rs`) and Swift (`ServerProtocol.swift`), update `tests/fixtures/dto/session_transcript.json`, server handshake/transcript fixtures, regenerate `tests/fixtures/dto/server_schema.json`, and add `release/unreleased/transcript-tool-working-directory.md`.
- Focused Rust tests covering all 5 harnesses (Claude, Codex, OpenCode normal + oversized SQLite, Pi, Antigravity), copied transcripts, a Claude record `cwd` in a subdirectory with and without a leading `cd`, quoted `cd`, explicit `workdir` + relative `cd`, non-literal targets yielding `null` (`$VAR`, `~`, `-`, control chars, NUL), a later-only `cd` left unread, and schema/contract round-trips.

### Pass 2 — Shared Swift transcript model & multi-directory `TerminalHyperlink` / `CheckoutFileReference`
- Decode/encode `workingDirectory` in `SessionTranscriptContract.swift`, propagate through `SessionTranscriptWindow.swift` to `ChatItem.Content.tool`, and add `ChatTranscript.toolWorkingDirectories(before:limit:)`.
- Update `TerminalHyperlink` (`target:`, `path:line:`, `url:`) and `CheckoutFileReference` (`fallbacks: [String]`, `directories: [String]`, candidate order from the precedence rule above including a recorded root outranking an older subdirectory, strict checkout confinement).
- Focused Swift tests in `DTOFixtureTests`, `ServerProtocolTests`, `TerminalHyperlinkTests`, `SessionTranscriptWindowTests`, and `SessionChatModelTests`.

### Pass 3 — Desktop & Mobile Chat + TUI wiring, end-to-end tests, and docs
- Route Chat links in `SessionChatView` / `ChatTimelineRowViews` with `toolWorkingDirectories(before: item.key)` for `MarkdownReference.file`, Markdown links, and `.file` tool subjects.
- Wire `directories` (`toolWorkingDirectories() + [reportedDirectory]`) from `presentation.transcript` into Desktop `GhosttyTerminalView` / `GhosttyManager` (both hover and ⌘-click) and update `WorkWindow.openFileLink` to probe multi-candidate `CheckoutFileReference` (preserving local folder reveal and zero-RPC fast path).
- Wire the same `directories` from `sessionStream` into Mobile `TerminalView` / `SessionTerminal` and update `SessionFileReferenceView` to resolve across `reference.candidates` checking `changes.files` before `client.file`.
- Add end-to-end tests in `WorkDesktopNavigationTests`, `SessionChatViewTests`, `SessionLinksTests`, `TerminalFeedbackTests`, `SessionTerminalTests`, and `SessionChatTests`.

## Docs updated

- `docs/surfaces.md` — Desktop (`#links-in-chat-and-terminal-panes`) and Mobile link resolution rules, precedence, per-turn Chat scope, `..` confinement, and Shell/external terminal boundaries.
- `docs/telemetry.md` — `working_directory` on `tool` items in `lf session transcript --json` (`#live-bounded-transcripts`).

## Measured (2026-12-28, 400 most recent local Claude transcripts for this repository)

- 2,175 `Bash` calls: 183 open with `cd <dir> &&|;` (116 absolute, 62 relative, 5 variable/`~`); 31 have a `cd` only later in the command; 12 chain a second `cd`; 0 `pushd`; 0 leading `(cd …)`.
- Of the 62 relative leading `cd` calls, the next assistant record's `cwd` had moved into the target in 33, stayed put in 28, and went elsewhere in 1. 35 of 400 Sessions record more than one `cwd`.
- This checkout has a real collision: `README.md` and `swift/README.md`.

## Deferred findings

- **Recency vs. root on collisions (challenge to the earlier kickoff assumption).** The first plan ranked the checkout root ahead of earlier subdirectories whenever a later `Runs` tool had `working_directory: null`. The transcripts above show a `null` after `cd swift && …` means "still in `swift`" about half the time for Claude, so that rule read absence as a root claim. Replaced by recorded directories only. Remaining cost: Pi and OpenCode record no per-call directory, so after `cd swift && build` a later root command leaves `swift/README.md` ahead of `README.md`.
- **Later-only and chained `cd`** (31 + 12 of 2,175) stay unread: output after the second `cd` resolves through fallback, or not at all when it collides. Note, not a fix.
- **Older pages.** `toolWorkingDirectories` sees only the loaded transcript window; a directory recorded before the window falls back to the checkout root.
- **Probe cost.** A miss costs up to 8 `workspaceFile` round trips on a remote Machine. A batched candidate read is a separate outcome if this is felt.
- **External terminals** (`lf open` in Rex/Ghostty/cmux) keep launch-root OSC 7 and gain nothing here.

