# Desktop QA

## Loopflow Dev on the live Machine

Build an isolated `.dev` bundle rather than overwriting `~/Applications/Loopflow Dev.app`:

```bash
uv run python scripts/loopflow-dev.py build --isolated
open -n <bundle-path>
LF_DESKTOP=<bundle-id> lf desktop state --json
```

- Confirm the bundle's stamped revision matches `HEAD` before launching.
- For destructive or branch-server tests, pair the app with a disposable `LF_HOME` (`.lf/qa/server.md`) and a disposable repo clone — never run destructive QA against real `~/.lf` Work.
- Never launch the bare app executable under `nohup`; use `open -n` so macOS activates the window properly.
- Stop only PIDs started for the QA session before removing the runtime root.
