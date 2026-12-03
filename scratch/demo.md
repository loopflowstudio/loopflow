# LOO-1096 Demo Environment

- **Branch HEAD:** `76e089394f`
- **Isolated Desktop bundle:** `~/Applications/Loopflow Dev LOO-1096.app` (`com.loopflow.mac.loo1096.dev`)
- **History root:** `/Users/jack/.lf-demo/loo-1096-history` (`LF_HOME=/Users/jack/.lf-demo/loo-1096-history/lf_home`, repo `/Users/jack/.lf-demo/loo-1096-history/repo`)
- **Runtime root:** `/Users/jack/.lf-demo/loo-1096-runtime` (`LF_BIN=/Users/jack/.lf-demo/loo-1096-runtime/bin/lf`)
- **Private server:** PID `63152` (background daemon `task-791`), socket `/private/tmp/lf-501-c0ac9be0bc8b0e5d/machine.sock`

## Seeded state
- `f4f2da` (*Compare workflow bar layouts*) — active at breakpoint `after-explore` (`demo-flow`)
- `2543a5` (*Refactor sidebar drag sorting*) — paused/Idle at `after-explore` (`demo-flow`)
- `c3ece1` (*Ship standalone Graph continuation*) — active at `after-ship-review` with completed predecessor `e3605e0f` in history (`demo-flow`)
- `9f2434` (*Explore custom Graph breakpoint UI*) — unstarted in Backlog
- Standalone Graph run `4db3b65a-808f-490c-bacf-78483ac9e57f` — parked at `after-explore` (`demo-flow`)

## CLI command to try standalone continuation
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  LF_HOME=/Users/jack/.lf-demo/loo-1096-history/lf_home \
  LF_BIN=/Users/jack/.lf-demo/loo-1096-runtime/bin/lf \
  /Users/jack/.lf-demo/loo-1096-runtime/bin/lf graph continue 4db3b65a-808f-490c-bacf-78483ac9e57f
```

## Teardown (when done)
1. Quit `com.loopflow.mac.loo1096.dev`: `osascript -e 'quit app id "com.loopflow.mac.loo1096.dev"'`
2. Stop any demo provider sessions via `lf resume` + `/exit`, then stop private server PID `63152`.
3. Unregister and remove `~/Applications/Loopflow Dev LOO-1096.app` (`lsregister -u`) and remove `/Users/jack/.lf-demo/loo-1096-runtime` once all demo processes have exited.
