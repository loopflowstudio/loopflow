# Open questions — 6a74fe

Design ran headless. Each item names the assumption the plan takes.

1. **Protocol revision.** Plan assumes revision stays 61 because valid traffic
   is byte-identical and the protocol-61 release note is still unreleased.
   Two requests (`tracker.sync` claim target, `rental.place`) start refusing a
   non-ID `work_id`. Bump to 62 instead if 61 has shipped, or if any Machine
   running a main build between #2445 and this PR must be refused at handshake.

2. **One PR or two.** Plan assumes one PR with the `TaskId` → `WorkId` replace
   as its own commit. The cost is a ~1,400-line mechanical diff that conflicts
   with every open branch touching a `TaskId` line. Alternative: land the
   semantic slices with `pub type TaskId = WorkId`, then the replace as a
   stacked Task. That leaves the alias on main for a while.

3. **IDs inside stored JSON.** Column values on the live store all parse as
   `WorkId`. IDs inside `work_moves.packet_json`, `task_events.kind_json` and
   tracker ownership comments were not measured. Plan assumes they are clean
   and makes the real-store copy check the gate. If one is not, the choice is
   between skipping that record with a `warn!` and rewriting it; not decided.

4. **By-ID reads below routing.** `work_route.rs:136-154` calls
   `addressed_task`, `task_on` and `remote_task` with `work.as_str()`. Plan
   assumes each has, or can cheaply get, an exact-ID path. Not confirmed by
   reading their bodies; if one genuinely needs selector semantics (prefix or
   tracker match on a full ID), it keeps the string and the plan's grep
   exception list grows by that call.

5. **`lf tech-review`.** The brief suggests it. Not run during design; it reads
   a diff, so it fits after slice 3.
