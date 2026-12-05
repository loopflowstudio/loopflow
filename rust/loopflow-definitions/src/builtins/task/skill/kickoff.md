---
requires: a chosen direction, an existing design, or a Task brief
produces: an implementation plan with risks answered, one approach chosen and the demo named
---
Turn the settled direction into one buildable plan in `.lf/scratch/plan.md`: risks answered, one approach chosen, demo named.

Build on any existing design — don't reopen settled direction or swap in something merely convenient. Ask open design choices when someone is here; headless, make the bold choice and note what was passed over.

## Method

1. **Trace the system.** Read the brief, scratch notes, agent guide, and affected code, callers, and tests. For selected Work, also read its brief with `lf work status <work>` and memory with `lf memory list --work <work>`.
2. **De-risk with probes.** Answer the biggest unknowns (APIs, schemas, constraints) by reading or running the smallest probe. Return facts, not a worry list; drop attractive approaches that fail a probe.
3. **Commit to one mechanism.** Compare mechanisms where uncertain, imagine both wild success and six-month regret, then write one design (not a menu). Reshape existing types and paths before adding new ones.
4. **Name the demo.** State the exact command or interaction that proves the first end-to-end slice works.

## `.lf/scratch/plan.md`

Include only the sections that matter for this change:
- **Outcome & demo** — user-visible outcome and one concrete headless acceptance check.
- **Source of truth & affected surfaces** — canonical record/API, every consumer, and what absent/error states mean.
- **Boundaries & security** — concrete latency/scale/recovery limits; note if `lf security-review` is needed for auth, secrets, outbound data, or untrusted input.
- **What goes** — files, symbols, tests, and fixtures deleted in the same change (never plan repairs to deleted paths) plus exclusions.
- **Passes** — 1 pass for small changes, 2–4 end-to-end passes (max 5) for larger work, starting with the pass that could prove the plan wrong. Land coherent changes whole rather than splitting into adapter/dual-write PRs.
