# c6f90a · direct save and replay

Two concrete issues in the old path are addressed in this pass.

- A peer replay used to reach a warm answer before checking the Work repository and Machine. `server/service.rs:1173–1213` checks the page grant and connection before admitting the request. The worker at `service.rs:2309` now runs `lf/commands/write.rs:828` before lookup, including for a bare Session. `served_reads::keyed_work_steers_recover_the_original_owner_and_direction_after_retraction` sends the same frame from a different repository and from a peer in the right repository against a local key, with and without a cached answer. Both are denied. The loopback page test reuses the same key through a second page with no matching grant.
- A cached refusal has no durable row and could otherwise disclose a failure to a different origin. `server/answers.rs:66` binds new cached answers to both the request fingerprint and the outer operation. A legacy answer has only the operation hash and still passes through scope checks. We cannot prove its original sender. A malformed durable row must stop even a warm hit. See `server::answers::gap::steer_refusals_are_scoped_and_unreadable_receipts_never_reexecute`.

`sqlite/steer_receipts.rs:35–98` hashes the key separately from the typed change and optional peer repository. No sender profile, envelope key or steer body enters the private payload. SQL binds parameters. The private ID exceeds the public creation limit and `sqlite/creation.rs:120` filters by kind on both read paths. The pre-existing temporary `command_answers` cache still indexes the raw key. `server/service.rs:2900` removes body content from telemetry. Cache write failure and key conflict diagnostics omit the key. The original comment and instruction still contain the intended text.

Forwarding, pinned recovery and disconnection handling remain for the peer pass. Review both transports and the destination on that diff.
