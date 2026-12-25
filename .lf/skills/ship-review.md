---
extends: builtin
---
## In this repository

For changes to `swift/` UI, embed or link the current rendered QA PNGs from
`.lf/scratch/screenshots/` in `.lf/scratch/ship-review.page.html` and state what
you verified in dark, light, and a non-default bundled theme (pane alignment,
control styling from `Design/`, hierarchy, and no leaked internal IDs or raw
paths). Never approve or publish a Swift UI PR whose QA skipped building or
inspecting rendered screenshots — loop back to `qa` / `implement` first.

For Session launch changes, show which CLI invocations work with the Machine
server stopped, which need it, and where startup time is spent.

For automatic restarts, give the trigger, frequency, and effect on an unsent draft.

Suggest `lf security-review` for changes to Modal or Daytona credential forwarding,
telemetry, outbound data, mobile or Tailscale auth, or install and release publishing.
