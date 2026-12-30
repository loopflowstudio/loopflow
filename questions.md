# Open questions — f2adba

Assumptions taken headless. Each is reversible before the PR merges.

1. **Field names.** The wire uses `sentence` and `machine`, matching Swift's `FailureText`. The Task title says "guidance" and "diagnostic". Assumed the existing Swift vocabulary wins so one concept has one name in both languages.

2. **The handshake refusal across the revision bump.** A revision-63 client that meets a revision-64 server cannot parse the new `error`, so it loses the server's upgrade sentence and `data.update`. Swift 63 happens to say "Update the client. The server omitted this field"; a revision-63 peer Machine reports a parse failure and no repair commands. Both sides still detect the mismatch locally from `status` and `welcome`. Assumed this one-time loss is acceptable, as it was when `revisions` joined `error`. The alternative is answering a refused hello in the shape of the client's own revision, which is a shim that lives forever. Not built.

3. **Commands as machine detail.** Following PR #2455, a command in server guidance moves to `machine` (copyable mono) when no rawer diagnostic needs that slot, else it stays bare in the sentence. This rewrites the copy of roughly 13 authored lines, including the missing-checkout refusal, which today offers two commands in one sentence. Assumed the relocate command goes to `machine` and the clone advice stays in the sentence. The wording needs a read in context.

4. **No enforcement that sentences are plain text.** Nothing stops a later `Error::new` from carrying backticks or a raw error. A lint over Rust string literals was not designed; the type and constructor names are the only pressure.

5. **Cached refusals.** The migration deletes cached error answers instead of teaching the reader the old shape. A request refused in the last day and retried with the same idempotency key runs again instead of replaying its refusal.

6. **Scope.** `launch_error`, readiness `error` and `MachineStatus.error` are also untagged failure strings on the wire. Left alone here; not filed.
