# LOO-1145 open questions

## Irreversible once shipped: how memory names its Work across Machines

Plan choice 1 (headless realign, 2026-12-01): carry `work_identities` records over `plan_carriers` and bind each received portable ID to local Work in a never-carried `work_bindings` table (Waves by live address under a bound parent, Tasks by tracker issue). Stored entries and plan-ref blobs carry the portable owner ID, so changing this after release means reconciling stored keys.

Alternative passed over: store sender-local IDs now and defer identity to LOO-1000 (concept review measured zero entries resolving on a receiver with its own `flow` ID).

Decision wanted before Pass 1 ships: is drawing this identity piece out of LOO-1000 into LOO-1145 right, or should it be its own stacked Task under this one?

The Pass 1 probe in `scratch/plan.md` shows that a live-address match can attach a late entry to a replacement Wave. Realign the identity source before choosing where to ship it. An authored Wave ID can identify a Wave where present. Store-only Waves and existing clones with different IDs still need a shared registration fact or reconciliation before a binding can be made.

## Concept-review questions answered by recommendation (reversible before release)

1. Wave removal: carry active notes to the surviving parent (answer A).
2. Cutover: preview and explicit import (answer B).

## Exposed by `write-docs` (reversible before Pass 2)

- **Unscoped `lf memory search <query>` from repository root (`main`):** matching `lf memory list`'s upward ancestor walk means `lf memory search "rounding"` at repo root returns zero Wave or Task entries unless a `--all` flag exists; alternatively, unscoped `search` at repo root searches all active entries across the repository (repo + Waves + Tasks) while `--task`/`--wave`/`--repository`/`--local` narrow the scope.
- **`lf memory promote` target flags:** docs use `--to-task <ID>`, `--to-wave <name>`, and `--to-repository` (with bare `promote <id>` stepping up one level) so they do not collide with root `--task`/`--wave` flags.
