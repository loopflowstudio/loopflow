Upgrade `lf`, Loopflow Desktop, and the iPhone app together. Restart
the server on each registered Machine. Protocol revision 22 replaces
`steer.delivery` with `steer.get`, which returns a `Steer` with a `sentence`
and per-Session `deliveries` and accepts live subscriptions.

`lf machine state --json` and `lf machine ready --json` now return arrays
with this Machine first and registered peers after it. Look at each entry's
`kind` to distinguish live state, cached readings, and unreachable Machines.

Send `work` on every `checkpoint.reply` request. Pass the Work ID to
route to its owning Machine or `null` to answer on the local Machine.
