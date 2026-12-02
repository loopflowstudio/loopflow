# LOO-1145 open questions

## Irreversible once shipped: how memory names its Work across Machines

Plan choice 1 (headless realign, 2026-12-01): carry `work_identities` records over `plan_carriers` and bind each received portable ID to local Work in a never-carried `work_bindings` table (Waves by live address under a bound parent, Tasks by tracker issue). Stored entries and plan-ref blobs carry the portable owner ID, so changing this after release means reconciling stored keys.

Alternative passed over: store sender-local IDs now and defer identity to LOO-1000 (concept review measured zero entries resolving on a receiver with its own `flow` ID).

Decision wanted before Pass 1 ships: is drawing this identity piece out of LOO-1000 into LOO-1145 right, or should it be its own stacked Task under this one?

## Concept-review questions answered by recommendation (reversible before release)

1. Wave removal: carry active notes to the surviving parent (answer A).
2. Cutover: preview and explicit import (answer B).
