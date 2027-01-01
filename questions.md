# Open questions — 85c362

## Assumptions taken (reversible)

1. **Pause pins the route Machine on the wire** rather than staying `machine: null`. The brief asks only for the gate; pinning is what makes the gate true at click time, and it matches Attend and Mobile. Undo by passing `nil` in `LiveWorkTransport.pauseWork`.
2. **Pause needs its Run reported by the route Machine**, not by any live Machine. A Run seen on another Machine would be refused there anyway (`task_pause_route`).
3. **Complete drops every remote gate.** It writes plan state on this Mac; requiring the owner or a live report is what strands rental- and teammate-owned merged Work in Review.
4. **Abandon keeps only the cached-reports rule.** Reported Work with no live reading stays disabled; the owner guess goes. This widens Abandon to teammate-owned Work, which `lf abandon` on the same Mac already allows and which always asks first.

## Genuinely open

- **Should Abandon wait for the Machine that holds the Work?** `work.abandon` runs on the answering Mac (`Runs::Here`). Its live-work refusal and its checkout/branch/PR cleanup see only that Mac, so abandoning Work that runs on Mini cancels the plan here while Mini learns by sync — whether Mini is live or not. Desktop's old owner gate looked like protection but routed nothing. Two ways to make it real: route `work.abandon` to where the Work runs (then `routes[id]` becomes its gate, as for Pause), or keep it plan-only and say so in the sheet when another Machine holds the checkout. Not verified here: that the background sweep on the holding Machine cleans up Work abandoned elsewhere once it syncs.
- **Teammate-owned Work in Desktop triage.** After this change Complete and Abandon act on a teammate's Task from this Mac. If that should stay off, it wants an explicit ownership rule, not a Machine-liveness side effect.
