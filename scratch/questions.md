# LOO-1145 open questions

## Irreversible once shipped: how memory names its Work across Machines

Plan choice 1: carry Wave registration over `plan_carriers` in every scope, received by ID; an older independently minted (legacy) registration stays out of the live-address lookup and pending until confirmed once (`lf wave match <peer-id> <wave>`, answer A) or declared distinct (`--distinct <name>`). Matches are undirected classes with a deterministic representative. Stored entries carry Wave IDs, so changing this after release means reconciling stored keys.

Alternative passed over: keep every independent registration separate (answer B); live-address bindings (send a late old-Wave note to a replacement, shown by two replays).

Decision wanted before Pass 1 ships: A or B; and whether shared registration ships inside LOO-1145 or as its own stacked Task under it.

## Reversible, answered by recommendation (review before ship)

1. Fresh store with no history at an address adopts a legacy ID rather than holding it pending.
2. Class representative: smallest live ID, else smallest.
3. Task linkage: carried `(TaskId, provider, issue ID)` link record, not owner rewrite.
4. Wave removal: carry active notes to the surviving parent.
5. Cutover: preview and explicit import, section IDs keyed by class representative + role, only once identity is settled.
6. Unscoped `lf memory search` from `main`: whole repository; scope flags narrow.
7. `lf memory promote` targets: `--to-task`, `--to-wave`, `--to-repository`.
