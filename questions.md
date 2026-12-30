# Open questions — f2adba

Assumptions taken headless. Each is reversible before the PR merges.

1. **Field names.** The wire uses `sentence` and `machine`, matching Swift's `FailureText`. The Task title says "guidance" and "diagnostic". Assumed the existing Swift vocabulary wins so one concept has one name in both languages.

2. **The handshake refusal across the revision bump.** A revision-63 client that meets a revision-64 server cannot parse the new `error`, so it loses the server's upgrade sentence and `data.update`. Swift 63 happens to say "Update the client. The server omitted this field". Assumed acceptable, as it was when `revisions` joined `error`; answering a refused hello in the client's own shape is a shim that lives forever. Not built. The reverse direction is handled: a revision-64 `lf` reaching a revision-63 peer over SSH has no `status` or `welcome` to compare, so `Connection::start` reads an unparseable hello answer as `incompatible` and `incompatible_on` supplies the repair commands.

3. **Commands stay in the sentence.** Concept review reversed the earlier assumption that a command moves to `machine` when the slot is free. `machine` now holds only bytes Loopflow did not write (foreign diagnostics, or the echoed command that failed, as `RegistryQuery` does since PR #2455). Commands to run stay bare in `sentence`, as PR #2455's "Open Loopflow, or run lf install server." does. This costs Desktop a mono, isolated `lf repo --relocate …` in the missing-checkout callout (the text is still selectable, and the callout has Reconnect / Open Repositories buttons). It keeps one text shape per refusal and a CLI line that reads complete. `LoadError::AgentSelection` stays a single plain-text `sentence`.

4. **`ServerLink.answered` decode-mismatch rewrite.** `service.rs` (`refused_operation`) emits `Error::machine(Invalid, "<kind>: <serde error>")`. Assumed `ServerLink.answered` preserves the raw serde diagnostic in `machine` beneath its build-mismatch `sentence` (rather than dropping the diagnostic), updating `ServerClientTests.aRequestTheServerCannotParseNamesBothBuilds`.

5. **`LaunchRefusals.Entry.failure` upgraded to `FailureText?`.** Rather than flattening reconnect errors to `failure.line` in mono inside `MissingCheckoutCallout`, assumed upgrading `Entry.failure` to `FailureText?` and rendering `failure.inlineText` keeps prose/diagnostic separation consistent on reconnect failures too.

6. **No enforcement that sentences are plain text.** Nothing stops a later Rust `Error::new` from carrying backticks or a raw error. A lint over Rust string literals was not designed; the type and constructor names (`Error::new` vs `Error::machine` / `Error::because`) are the pressure.

7. **Cached refusals.** The migration (`drop_cached_error_answers.sql`) deletes cached error answers instead of teaching the reader the old shape. A request refused in the last day and retried with the same idempotency key runs again instead of replaying its refusal.

8. **Scope.** `launch_error`, `WorkReadiness.error`, `MachineMobileStatus.error`, `SubscriptionFrame.unavailable`, and `RunStep.error` are also untagged failure strings on the wire. Left alone here; not filed.

9. **Field name `machine`.** It collides with the Machine noun in the same frame (`machine` beside `data.machine_id`). Kept to match Swift `FailureText`. Renaming to `verbatim` everywhere is cheapest before revision 64 ships and costs a revision bump after. Recommendation carried to ship-review: keep unless the collision bothers a reader of `docs/server.md`.

10. **Rust and wire slice.** Kept passes 1 and 2 together so no intermediary drops diagnostic provenance or reads pre-64 command answers. Also moved the two JavaScript consumers found by searching for the old field (review page and session recording hook). They report an unreadable frame if text is missing or mistyped. Peer subscriptions use the same unreadable-hello rule as ordinary SSH requests. The schema enforces at least one non-null string.

11. **Decode mismatch identification.** Only `refused_operation` attaches `data.kind` to an invalid error. Its unknown-operation and subscription refusals carry sentences, while only the decode failure is machine-only. Match the typed shape without checking the diagnostic prefix, as documented in `docs/server.md`. Also require the nullable error ID to match Rust's strict decoder.

12. **Mobile consumers.** The pairing form was joining `machineConnectionMessage` into one UI label, and a Session start with an unknown outcome kept the server sentence only when the diagnostic was absent. Keep both in the existing inline slots. The pairing form uses shared `FailureText.inlineText` and its accessibility label keeps the one-line equivalent.

13. **Pass 4 demo paths.** Desktop Continue sends a Machine-pinned `run.continue` (LiveWorkTransport.swift). The unpinned `run.admit` probe can fail earlier while routing reads the unreadable repository's private config. Keep routing authority unchanged. When live registration has matches, retain its short sentence and Reconnect choices per the consumer plan. Verify the full command in the refusal when the report is absent. Verify the locked write through the server's `work.update` notes operation because the CLI title editor uses a direct planning write. Use a disposable LF_HOME, a real SQLite write lock, and offscreen Desktop rendering of captured frames. The normal iOS change-address fixture starts without an error, so temporarily seed its state from the isolated server's upgrade refusal for the supplemental capture.

14. **Swift envelope.** Keep the request ID in ServerMessage and decode the other fields once as ServerError. All clients treat unfamiliar codes as nil and preserve the server text, data and revisions. No caller depends on the raw spelling of an unfamiliar code.

15. **Handshake decoding.** Keep the existing revision-skew rule for a complete, unreadable hello reply in one decoder shared by direct connections and subscriptions. Each transport still owns its line limit, EOF and timeout handling. Keep the reviewed wire fields and uncertain-write follow-up unchanged.
