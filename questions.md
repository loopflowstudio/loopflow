# Kickoff assumptions (headless)

1. **Transcript DTO (`working_directory`) over hook-driven OSC 7 mutation.**
   Chose `TranscriptItemContent::Tool.working_directory: Option<String>` (protocol rev 52) consumed by Desktop and Mobile in both Chat and TUI, instead of pushing OSC 7 from `PostToolUse` hooks. `PostToolUse` is skipped by `steer_gate` on ~99% of Claude/Codex calls and absent in OpenCode, OSC 7 is a single scalar that clobbers earlier subdirectories, and `output.directory` emits `Event::Directory` which `chdir`s CLI relays. External terminal hosts (`lf open` in Rex/Ghostty/cmux) stay at launch-root OSC 7.

2. **Existing link surfaces only (no Chat tool-output linkification).**
   TUI links (Ghostty) and Chat prose / Markdown links / `.file` tool subjects resolve against tool-call working directories; raw tool `output` code wells in Chat stay plain mono text.

3. **Precedence comes from recorded directories only (concept review, replaces the earlier `Runs`-with-`null` rule).**
   Candidates are the recorded tool-call directories, most recent first, then OSC 7, then checkout root. `working_directory: null` means "not recorded" and contributes nothing; a recorded root (Codex `workdir`, Claude record `cwd`) earns its place by recency. The earlier rule treated `null` on a later `Runs` tool as "ran at root"; local Claude transcripts show the shell stayed in the subdirectory in 33 of 62 relative `cd` calls, so that reading was wrong about half the time. Reversible: ordering only, no wire change.

4. **`cd` reading is one leading literal `cd`, not a shell lexer.**
   0 `pushd` and 0 leading subshell `cd` in 2,175 local `Bash` calls. Later-only and chained `cd` stay unread.

5. **`TerminalHyperlink.File.directories` replaces `directory` + `toolDirectories`.**
   OSC 7 becomes one entry in the list, placed after tool directories.

6. **Provider coverage in pass 1.** Verified structured Codex `exec_command` keys `cmd` and `workdir` on a local rollout. Recent Codex `exec` custom scripts are opaque JavaScript, so the reader only interprets structured arguments. No local OpenCode store found. Used native-format SQLite fixtures for normal and oversized rows. Collected turns preserve tool input but lose the Claude record envelope, so copied pages can only recover explicit arguments and literal leading `cd`.

7. **Probe predicate.** Used resolvedPath(isMissing:) so a local directory or a Mobile diff can stop the search without assigning it a fictional TaskFileState. Both hosts compare actual Machine reads to .missing.

8. **Session models at activation.** Passed the existing SessionChatModel to each terminal host and kept a weak reference on the native view/controller. This captures the current transcript alongside OSC 7 on click without refreshing SwiftUI on every transcript push. Chat handles file references once, leaving Task and PR actions to the hosts.

9. **Compression.** Keep the eight-directory lookup cap fixed. Only a test supplied another limit, so exercise the actual cap with repeated directories.

10. **QA (headless, no display, Swift 6.1).** Ran Rust acceptance (transcript:: 43/43, contract:: 21/21, schema 1/1) and the debug `lf session transcript --json` on this live Session: tool items carry `working_directory` (absolute Claude record cwd). Swift package suites and rendered/Simulator checks remain unrun; CI owns them. No bugs found, no code changed.

11. **CI tool-chip test.** Use the existing ViewInspector link and button pattern to check routing and disclosure without depending on offscreen AppKit accessibility timing.
