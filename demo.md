# LOO-1096 Demo Environment (Pass 13)

- **Branch HEAD:** `2d7daa0596`
- **Isolated Desktop bundle:** `~/Applications/Loopflow Dev LOO-1096.app` (`com.loopflow.mac.loo1096.dev`)
- **History root:** `/Users/jack/.lf-demo/loo-1096-history` (`LF_HOME=/Users/jack/.lf-demo/loo-1096-history/lf_home`, repo `/Users/jack/.lf-demo/loo-1096-history/repo`)
- **Runtime root:** `/Users/jack/.lf-demo/loo-1096-runtime` (`LF_BIN=/Users/jack/.lf-demo/loo-1096-runtime/bin/lf`)
- **Private server:** PID `9869` (daemon `task-889`), socket `/private/tmp/lf-501-c0ac9be0bc8b0e5d/machine.sock`

## Seeded state
- `5d6d37` (*Compare workflow bar layouts*) — active at `after-explore` (`demo-flow`)
- `422442` (*Refactor sidebar drag sorting*) — paused (`idle`) at `after-explore` (`demo-flow`: `"Paused at after-explore. \`lf task run\` continues it."`)
- `20da7b` (*Ship standalone Graph continuation*) — active at `after-ship-review` with completed predecessor `97663855` in history (`demo-flow`)
- `53d199` (*Explore custom Graph breakpoint UI*) — unstarted in Backlog
- Standalone Graph run `ed8e3b3c-c483-4122-b9e5-85c06a8dd055` — parked at `after-explore` (`demo-flow`)

## CLI command to try standalone continuation
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  LF_HOME=/Users/jack/.lf-demo/loo-1096-history/lf_home \
  LF_BIN=/Users/jack/.lf-demo/loo-1096-runtime/bin/lf \
  /Users/jack/.lf-demo/loo-1096-runtime/bin/lf graph continue ed8e3b3c-c483-4122-b9e5-85c06a8dd055
```

## Teardown (when done)
1. Quit `com.loopflow.mac.loo1096.dev`: `osascript -e 'quit app id "com.loopflow.mac.loo1096.dev"'`
2. Stop private server PID `9869` and any demo holder/provider PIDs under `loo-1096-history`/`loo-1096-runtime`.
3. Unregister and remove `~/Applications/Loopflow Dev LOO-1096.app` (`lsregister -u`) and remove `/Users/jack/.lf-demo/loo-1096-runtime` once all demo processes have exited.
