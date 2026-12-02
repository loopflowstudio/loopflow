# LOO-1145 open questions

## Irreversible once shipped: how memory names its Work across Machines

Plan choice 1 (headless realign after the b3dcd2bd99 concept review): carry Wave registration (`waves` name/parent/retired/`retired_into`/same-as) over `plan_carriers` in every scope, one ID per Wave lifetime, and confirm a match once when two Machines registered the same Wave separately (review question 1, answer A). Stored entries carry that Wave ID, so changing this after release means reconciling stored keys.

Alternative passed over: keep both Waves separate (answer B); memory-specific `work_identities` + live-address bindings (sends a late old-Wave note to a replacement).

Decision wanted before Pass 1 ships: confirm-once (A) or keep both (B); and whether shared registration ships inside LOO-1145 or as its own stacked Task under it.

## Reversible before release (answered by recommendation)

1. Wave removal: carry active notes to the surviving parent.
2. Cutover: preview and explicit import, source keyed by Work + role.
3. Unscoped `lf memory search` from `main`: whole repository (review question 2, answer A); scope flags narrow.
4. `lf memory promote` targets: `--to-task`, `--to-wave`, `--to-repository`.
5. Confirm command name (`lf wave match` placeholder): settle in Pass 1.
