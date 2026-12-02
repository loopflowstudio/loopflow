# LOO-1187 choices made for review

Each is taken in `scratch/plan.md` (Choices made for review); `ship-review` confirms or reverses.

1. **Delete Git plan refs, including the merged, unreleased teammate case.** Two people sharing a plan through the Git remote alone (docs/work.md, #2053; not in v0.16.0) lose it until they share an SSH hub or the hosted hub (LOO-1188) exists. Taken: delete (brief recommends it). Alternative: keep Git refs only where no hub is named, which keeps LWW stamp merging alive. Hard to undo once the code is gone.
2. **`WorkId` now or with LOO-1199.** The post-Pass-2 review recommends removing it again (no caller); kept because the brief's Done when names it. The brief names `WorkId` and `WorkRef`; the concept review recommends only the tagged `WorkRef` until the one Work table gives a bare id a job ("no prefix means Wave" is a fragile parse). Taken: keep `WorkId` thin (produced by `WorkRef::work_id()`, strict parse, never stored or sent here). Alternative: drop it until LOO-1199. The finished-branch review recommends dropping it (question 1 a); this departs from the brief's Done when, so a person decides.
3. **Repository pairing on a hub.** Taken: hand bind (`lf config repo --bind <id>`), documented as hub setup, error shown in `lf repo tracker`. Alternative: hub matches clones by `origin` URL (remote-spelling rule, wire field). The finished-branch review recommends a separate Task where the Machine server clones and binds on the hub, as a Task move already does (plan, Deferred findings).
4. **First exchange after naming a hub.** Taken: hub's copy stands; joining Machine sends only records the hub lacks. Alternative: joining Machine's copy on top.
5. **No hub idempotency table.** Taken: retries rewrite the same values; a dropped reply plus a same-field edit in one retry window can put an older value on top (still converges). Alternative: per-sender `hub_applied_changes`.
6. **Minimal Swift DTO decoder updates.** Only wire decoders and compile sites; Desktop UX stays in LOO-1206.
7. **Project memory storage.** The stacked LOO-1145 migration restricted note ownership to repositories, Waves, and Tasks. LOO-1187 widens that constraint in its own additive `work_plan_carrier.sql`, preserving every row and leaving LOO-1145's migration untouched. Reuse the same file for the unsent set.

8. **Creating records and retrying the first read.** The unsent set uses an empty field key to queue a whole record for creation. Edits during its delivery have their own field keys. The first read records that it has reconciled the repository even when some rows were refused, so retrying a Wave collision cannot discard later local edits to already reconciled records.

9. **`lf wave sync` without a tracker.** Taken: it asks the local server's `plan.sync`, like `lf task sync`. Alternative: only `lf task sync` reaches the hub.
10. **Moving from Git refs to a hub.** Taken: two release-note steps (exchange on the old build, install, name the hub at once), no code; the old upgrade section is dropped because no released lf has a hub cursor. Alternative: record edits before any hub is named.
11. **Poll an empty bound checkout.** A repository can receive its first remote record long after an empty first exchange. The worker polls selected repository bindings every 15 seconds and looks for pending fields on planning commits. It reuses one SSH connection for the repositories due in a background pass.
12. **An omitted Task selector exchanges the repository plan.** `lf task sync` works from a bound checkout without a Task. With a selector, it keeps the existing Task receipt and tracker behavior. Lost-field answer flags still require a Task.

13. The hub carries the existing status fields directly. The Rust and Swift wrappers for sharing those fields with Git were internal to this design. The JSON layout stays the same.

14. If the hub and a spoke check out different tracker settings during a cutover, pull the shared configuration and use the existing `lf task sync <id>` to queue and send the local Task to the tracker.
