# Offline sync and tracker delivery

Static review of `5a72a43403..b185b55efd`. Paths below use `S` for `rust/loopflow-storage/src`, `E` for `rust/loopflow-execution/src` and `L` for `rust/loopflow/src/server`. Tests cited were read only.

## Release blocker — an upgrade can repeat a committed write

On a bootstrapped v1 spoke, send title A at sequence 7. The hub commits it, the reply disappears, then someone sets title B on the hub. Upgrade both stores before reconnecting. `S/migrations/unify_work_tree.sql:608–642` translates pending `task_title` to `title`, clears the frozen page and keeps the sequence floor. The next upload reads A from local Work and reserves 8 (`S/sqlite/plan_carriers.rs:427–449,760–786`). The spoke sends before pulling (`L/plan_sync.rs:807–822`). Receipt 7 cannot deduplicate 8. The hub applies all supplied fields, overwriting B and potentially queuing A again for the tracker (`S/sqlite/plan_carriers.rs:1061–1092`, `S/sqlite/work_records.rs:823–829,875–881`).

Ordinary restart preserves the page and receipt. The intervening-edit test depends on that identity (`S/sqlite/plan_carriers.rs:3153–3198`). The migration test explicitly expects 7 → 8 with an empty frozen page (`S/migration_runner.rs:2696–2713,2749–2759`). Mixed versions refuse exchange (`L/service.rs:2154–2157`). The loss happens once both speak v4. The v2 → v3 migration also drops pages, while v3 → v4 keeps them (`S/migrations/personal_root_key_settings_usage_rollups.sql:497–512`, `S/migrations/usage_routing.sql:25–27`).

Preserve translated receipts and frozen intent, or reconcile the old sequence before restaging. Verify with two upgraded stores, a dropped acknowledgement and an intervening edit. Assert B survives and no second tracker write occurs. Also exercise a refused field and a newer local edit. Until verified, drain outstanding pages before upgrading either peer.

## Existing risks

**A configuration error can suppress tracker delivery.** `E/ops/tracker.rs:119–144` converts lookup failures to no tracker. `L/plan_sync.rs:946–961` still accepts the upload. A title edit on an already linked issue then skips enqueue (`S/sqlite/work_records.rs:875–881`). Restoring configuration and retrying returns the stored receipt. Drain backfills creations only for unbound tasks (`E/ops/tracker/drain.rs:92–101`, `S/sqlite/tracker_actions.rs:1012–1026`). Propagate lookup errors before accepting repository uploads. Verify one queued edit after restoring malformed configuration.

**First contact can erase a fresh offline edit.** Select an unreachable hub, then edit a title both Machines already hold. Before the first cursor, saves record no field intent. The initial pull accepts the hub title and clears the whole-record offer (`S/sqlite/plan_carriers.rs:247–262,1116–1138,1152–1173`). This deliberately handles stale copies (3132–3150). Edits between rental pages already have protection (2680–2744). Track edits from selection onward and verify both timings. A zero pending count cannot distinguish overwrite from delivery (`rust/loopflow-model/src/contract/system.rs:78–93`).

**Asana collapses separate comments.** An existing matching body returns success without posting, even on first send. Retry readback assigns the pending subject to matching text (`E/asana/mod.rs:318–339`, `E/asana/actions.rs:327–349`). Linear supplies a comment ID (`E/linear/actions.rs:255–270`). Verify two distinct “retry” comments plus one lost reply. Use durable identity where possible or expose ambiguous confirmation.
