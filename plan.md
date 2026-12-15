# c6f90a · One instruction after a lost steer acknowledgement

## Outcome & demo

Q5a in the Step 5E decisions. Retry the same keyed `steer.send` through the same Machine after a lost reply, server restart or answer expiry. Get the original steer ID, delivery receipt and owner's planning revision. Save one instruction, with one Task comment and event where applicable. Each intended reader can still receive its copy. A second send with identical text and a fresh key creates a second instruction. An unkeyed write whose reply may have been lost stops at `outcome_unknown`.

## Next join

The original demo now runs in-tree as `server::answers::gap::steer_retry_after_answer_loss`. The pre-fix reproduction is in `.lf/scratch/probe.log`. Do not append the old probe again.

```sh
export CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
export LOOPFLOW_TEST_LF="$PWD/target/debug/lf"
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test --offline -p loopflow --lib server::answers::gap::steer_retry_after_answer_loss -- --exact --nocapture < /dev/null
```

Under the existing per-key serialization, read the durable record before resolving today's owner or reader liveness. On a miss, resolve candidates outside locks. Use the same private slot in `rust/loopflow-storage/src/sqlite/steer_receipts.rs` for a local save or a dispatch. Check again in the immediate transaction. A losing contender follows the recorded state. Race both choices on separate connections. Do not hold a transaction across a network call. The current `server/answers.rs` runs a new request only on a miss. Extend that decision to resume an existing dispatch and replace the current post-send `None` case for gateway successes with a required receipt. Keep confirmed refusals separate from uncertainty.

- **Forwarded.** Pin the destination Machine, repository and routing data needed to rebuild the original forwarded change, including any Task label for the answer. Use the dispatch milestone in the same private row. The existing `creation_dispatches` requires a Task, which a bare Session need not have. Commit before transmitting the write. Only the initial unpinned Task connection may fall back locally if it cannot open, before reservation. A retry follows the recorded Machine ID using its current verified connection and the original key, even after ownership changes. Preserve the pin in the forwarded change and never forward twice. An unreachable recovery or undecodable success stays `outcome_unknown`. Preserve a definitive first refusal. Persist the decorated peer receipt and owner revision together before answering.
- **Two transports, one result.** Explicit Machine and Session-by-Work use `Write::run_with`, `Remote`, `PeerPool::save` and peer `run_here`. Unpinned Tasks use `steer_task` and `TaskPeer::connect`. Carry the optional key through `Connection::request_as` with the sender and 15-second deadline. Capture `Response.revisions` before decoding the result. Thread the owner's original revision through the same answer path as the pool. Never substitute a gateway reading. Keep unkeyed CLI sends and initial unreachable pins unchanged.
## Passes

1. **Direct recovery done in f95f204631.** Seven focused tests passed across storage, tracker delivery, commit gaps, expiry, measured replies, real sockets, retraction, conflicts, peer scope and page grants. Dispatch reservation and the two-connection local-versus-dispatch race belong to pass 2. See `.lf/scratch/security-review.md`.
2. **Prove the peer path.** Remove unconditional `repeatable: true` in `server/peers.rs`. Preserve body-based replay, keyed Attend recovery, reads, fresh pipes, refusals and the one-reconnect limit. A null key on a key-based write, cache-only protection or `Replay::Never` means one attempt and uncertainty on disconnect. A welcome identifies a Machine but advertises no durable steer capability. Do not silently resend a steer to an unverified implementation. Let the caller retry with the same key through the same gateway. In `machine_commands.rs` use `hub_ssh` with two temporary homes. Count frames and drop replies after commit. Remove the disposable owner cache row before reconnect. Exercise warm and cold pooled Session, explicit Machine and unpinned Task paths, gateway restart, owner change, unreachable recovery and both sweeps. Assert one owner effect, no gateway copy, original author, destination, receipt and fence. Test a sibling pooled write with and without a key. Keep pre-connect fallback, wrong-Machine and first refusal tests.
3. **Prove Desktop retention.** In `SessionTranscriptStoreTests.ambiguousSteerReusesTheOriginalRequestOnlyOnExplicitResend`, enter B before reconnect. A's body, key, target and delivery survive, transcript updates send nothing and explicit retry preserves B. In `WorkDesktopTests` stall `WorkFixtureTransport`, submit A with `WorkComposer.submit`, stage B via a drop and report uncertainty. Check A stays unconfirmed and B and its target survive. The input field is disabled during send. Exercise same-prefix replacement separately as a model test. If needed, distinguish a staged append from a later edit by draft revision, never by prefix alone. Also test a success whose receipt fails to decode and an unknown server code. As in Session chat, keep A unconfirmed for ambiguous outcomes and leave known refusals editable. `LiveWorkTransport` retries link loss with one key for up to 60 seconds. No automatic resend of explicit uncertainty. Update `docs/server.md` and `rust/loopflow/src/server/README.md` with the guarantees proved.

## Boundaries & security

Use indexed lookups on recovery and one durable row per keyed send per participating Machine, retained like other creation receipts. No full history scans or network waits inside transactions. Scope is admission on upgraded stores with retained receipts. Retries must return through the same gateway. Older peers and pre-fix commits lacking evidence cannot offer that guarantee. No new auth, credentials, telemetry or outbound payload fields. Keep raw input, key and sender settings out of diagnostics and the private receipt payload. Run focused `lf security-review` on untrusted key scoping and replay across peer and page grants.

## What goes

Remove the unconditional pooled retry, key loss and reliance on the answer cache for steer identity. No files, fixtures or supported targets retire. No changes to Session launches, terminal input, provider adapters, tracker sync, move packets or unrelated write storage. All harnesses share the saved row before hook, wake and claim handling. Chat addresses a Session directly, Work may address an entire scope, and `lf -b steer` retains its own turn behavior. The review page already supplies a key. Checked the Q7a plan (b998f9). Mobile retains the request ID and exact operation on explicit retry. Q7a owns device recovery and the held-rejection change in shared `SessionChatModel.send`. Keep Q5a tests in Desktop files and leave Mobile and shared UI untouched. Desktop coverage is headless model and transport testing on the code Flow, with no visual change.

Use only isolated fixtures and local pipes. Run one focused Cargo command at a time with the demo environment, and at most two Swift jobs with cached dependencies. No external providers, live data, service changes, installers or release work. Deliver the fixes and proofs together in one scoped PR later in this Flow. Stop at after-ship-review with auto off.

## Shipping docs drafted before implementation

- `docs/server.md` follows the LOO-15 request through a lost peer reply and an explicit retry.
- `docs/surfaces.md` covers Desktop Work and Session Chat, including newer drafts and the difference between Resend and a new message.
- `rust/loopflow/src/server/README.md` covers scope, forwarding, durable recovery and live delivery.

The original and retry frames pass `tests/fixtures/dto/server_schema.json`. Checked all three links to the retry example. No new design question. At integration with b998f9, reconcile the Mobile section's one-day receipt and move warning with the server guarantee. Mobile is outside this Task.
