# Portfolio repository standing and fleet set-aside need matching builds

Protocol revision 37 wraps `machines.state` (`lf machine state --json` and
`lf ready --json`) in a `FleetState` object (`{ "machines": [...], "set_aside": ... }`)
carrying each Machine's `repositories` standing records alongside the
server-computed `set_aside` conclusion (`known` or `unknown`). Update Loopflow
Desktop, Loopflow Mobile, the CLI, and every registered Machine server
together; older clients and servers receive `incompatible`.

- **Scripts reading JSON:** `lf machine state --json` and `lf ready --json` now
  return `{ "machines": [...], "set_aside": ... }` instead of a top-level array.
  Update any `jq` queries from `.[]` to `.machines[]`.
- **Shared set-aside across surfaces:** Desktop Portfolio/sidebar/⌘K, Desktop
  Chat `#` completion, Loopflow Mobile's Work list, and plain `lf work ls --all`
  all read `FleetState.set_aside` from Rust instead of computing standing
  separately.
- **Restarting off the tailnet:** because the server holds peer readings in
  memory rather than on disk, restarting a local server while a registered peer
  Machine is unreachable causes `set_aside` to answer `unknown` until that peer
  can be reached again. During that stretch, nothing is set aside and every
  repository stays visible across Desktop, Mobile, and `lf work ls --all`.
