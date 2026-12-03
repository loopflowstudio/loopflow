# Open questions / assumptions (LOO-1230)

1. **Exact names vs prefixes** (concept-review Q1). Headless run took 1a: strip only the named `HOST_CONTEXT` variables. Prefix matching would also strip `TMUX_TMPDIR` and person-set `REX_`/`CMUX_`/`HERDR_` vars. Revisit if Rex adds a variable that leaks.
2. **Placement after last viewer leaves** (concept-review Q2). Took 2a: keep the last viewed place, as today.
3. **Codex `app-server`** (review 3 Q1, took 1a): strips host context only on headless launches, like every other harness; a direct Codex chat's app-server keeps the pane. Passed over 1b (strip unconditionally, as built in passes 1–2).
4. **Desktop sibling fix**: add `"REX_"` to `ProcessEnvironment.swift::launcherTerminalPrefixes`; keep Swift's wider list separate.
5. **Placement timing**. A held viewer can connect before the child binds its Session. The relay records placement on the native-ready event, which follows the bind and is replayed to each new viewer.
6. **OpenCode environment**. The launch matrix caught OpenCode reapplying the entire configured environment after shared cleanup. OpenCode now sets only its computed `OPENCODE_CONFIG_CONTENT` after the common setup.
7. **Desktop work Sessions and `lf page open`** (review 2 Q1). Headless run took 1a: the Desktop viewer records a placement naming Desktop and its bundle, and agent callers route by it. Passed over 1b (keep `LF_DESKTOP` in held children). Review 2 Q2 took 2a; server-held viewer placement is deferred to its own Task.
8. **Desktop pane identity.** The relay and direct native clients use `desktop:{"bundle":…,"pane":…}` for validated Desktop markers. Desktop resolves the marker to a retained pane when focusing and keeps reading bare markers already in the store.
9. **Title reads.** Placement now runs off the relay loop. The pre-existing tmux/cmux title observer still reads separately in that loop. Moving title observation is outside this pass.
10. **Held agent and its viewer's host tools** (review 3 Q2, review 4 Q1). Took 2a: a held agent reaches its viewer only through `lf open`/`lf page`. 2b (lf hands the agent its viewer's host) is in Deferred findings.
11. **Codex driver mode.** The native-client and headless entry points select the mode. A native resume can carry a worker launch kind, so deriving the driver's mode from that kind would change who handles approvals.
