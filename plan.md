# c6f90a · One instruction after a lost steer acknowledgement

## Outcome & demo

Q5a in the Step 5E decisions. Retry the same keyed `steer.send` through the same Machine after a lost reply, server restart or answer expiry. Get the original steer ID, delivery receipt and owner's planning revision. Save one instruction, with one Task comment and event where applicable. Each intended reader can still receive its copy. A second send with identical text and a fresh key creates a second instruction. An unkeyed write whose reply may have been lost stops at `outcome_unknown`.

## Passes

1. **Direct recovery done in f95f204631.** Seven focused tests passed. The original demo is `server::answers::gap::steer_retry_after_answer_loss`. See `.lf/scratch/probe.log` for the pre-fix failure.
2. **Peer recovery done in c21fd26143.** Sixteen focused tests passed, including the two-connection SQLite race, lost replies on both transports, moves, both cache sweeps and malformed successes. A pinned gateway stays local. The routing registry is read-only, so reserve through the writable answer store. See `.lf/scratch/security-review.md`.
3. **Desktop retention done in 1e95893912.** Ten focused Swift tests passed across `desktop-green.log` and `desktop-receipt.log`. Work preserves later edits and drops, and a refused reconnect cannot disprove the first save. Chat reconnect sends nothing until Resend, which reuses the exact request. See `questions.md` for the failures. Mobile and shared UI unchanged.
4. **Measured replay verified at d02d343b3a in concept review 2.** Previously a warm answer rejected a switch between plain and measured retries. The scoped save now determines identity, and the wrapper selects the response format. Reran the isolated socket probe in both orders and eight focused Rust tests. Each key saved one instruction with a stable receipt and owner revision. After a move, the completed gateway receipt answered both formats offline without another peer frame. See `measure-{red,green}.log`, `steer-measure{,-green}.log` and `concept-review.html`. Rebuild the page with `lf page build .lf/scratch/concept-review.page.html --base 1e95893912` to compare the two passes. Broader suites remain with CI.

## Boundaries & security

Use indexed lookups on recovery and one durable row per keyed send per participating Machine, retained like other creation receipts. No full history scans or network waits inside transactions. Scope is admission on upgraded stores with retained receipts. Retries must return through the same gateway. Older peers and pre-fix commits lacking evidence cannot offer that guarantee. No new auth, credentials, telemetry or outbound payload fields. Keep raw input, key and sender settings out of diagnostics and the private receipt payload. Peer, page and key scoping checks are recorded in `.lf/scratch/security-review.md`.

## What goes

Remove the unconditional pooled retry, key loss and reliance on the answer cache for steer identity. No files, fixtures or supported targets retire. No changes to Session launches, terminal input, provider adapters, tracker sync, move packets or unrelated write storage. All harnesses share the saved row before hook, wake and claim handling. Chat addresses a Session directly, Work may address an entire scope, and `lf -b steer` retains its own turn behavior. The review page already supplies a key. Checked the Q7a plan (b998f9). Mobile retains the request ID and exact operation on explicit retry. Q7a owns device recovery and the held-rejection change in shared `SessionChatModel.send`. Keep Q5a tests in Desktop files and leave Mobile and shared UI untouched. Desktop coverage is headless model and transport testing on the code Flow, with no visual change.

Use only isolated fixtures and local pipes. Run one focused Cargo command at a time with `CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0`, and at most two Swift jobs with cached dependencies. No external providers, live data, service changes, installers or release work. Deliver the fixes and proofs together in one scoped PR later in this Flow. Stop at after-ship-review with auto off.

## Shipping docs

- `docs/server.md` follows the LOO-15 request through a lost peer reply and an explicit retry.
- `docs/surfaces.md` covers Desktop Work and Session Chat, including newer drafts and the difference between Resend and a new message.
- `rust/loopflow/src/server/README.md` covers scope, forwarding, durable recovery and live delivery.

The original and retry frames pass `tests/fixtures/dto/server_schema.json`. Checked all three links to the retry example. No new design question. At integration with b998f9, reconcile the Mobile section's one-day receipt and move warning with the server guarantee. Mobile is outside this Task.

## Review targets

None outstanding. The measured replay target is met in pass 4 above.

## Deferred findings

- **Separate outcome · medium.** The browser review dock in `rust/loopflow-definitions/src/builtins/page/runtime.js:1770–1815` keeps the queue on error but gives each subsequent submit a fresh key. Treat another click as a new send today. An explicit recovery action would need to keep the original operation separate from later edits and test lost replies. Outside the same-key server and Desktop brief.
- **Separate outcome · small.** Reconcile the one-day and move warning in `docs/surfaces.md` with b998f9 at integration. Preserve the same-gateway and upgraded-store limits.

## Compress evidence

Kept the same cache and durable formats. The server now handles a typed write result through receipt completion. The lost-answer test forces a cache insert failure on the answering connection, without calling the completion helper itself. The first probe used a permanent trigger and changed the schema before open. The temporary trigger leaves the product schema intact. All 15 focused Rust tests passed in `compress.log` and `compress-unkeyed.log`. No Swift edits this pass.

## QA at 3363d9f3a7

See qa.html for socket, SSH, restart, owner change, retraction and Desktop evidence. No retry failure found. Two separate Desktop issues in the unchanged WorkDetailView.swift:412–417 Comments section need a Desktop Flow. A 32 KiB unkeyed comment (4,096 repetitions of 界🎉 plus newline) occupied the main thread in SwiftUI text layout for more than 20 CPU seconds. A 64 KiB ASCII control opened in 6.3 seconds including the 4 second capture delay. See qa-stall.log. The live Brief exposes raw ownership, requester, delivery and steer markers in qa-fresh.png. Preserve the stored and served thread when fixing presentation.
