# Open questions — dd771e

Assumptions taken headless; each is reversible.

1. **Reuse `conflict take_over_required` on `session.attach`** rather than a
   new reason such as `not_found {reason: unshared_client}`. Taken because the
   phone needs exactly `summary` + `cost`, and one refusal keeps Rust and
   Swift parsing single. Cost: the sentence names `lf resume --take-over`,
   which a phone cannot run; Mobile shows `summary`, not the sentence.

2. **Bump the protocol to 83.** The wire shape is unchanged, only which
   refusal attach gives. Taken because an older CLI would stop at the attach
   conflict and never reach `session.open`, so `--take-over` against a newer
   peer would fail, and an older phone would show **Disconnected**.

3. **Attach reads, never settles.** A provably dead client whose exit was not
   recorded reads as not running (`agent_process_evidence == Dead`), matching
   `resume_intent`. A client of unknown liveness asks for take-over, as open
   does. Non-interactive (headless) Sessions return `not_found {session}`,
   matching `prepare_held_input` (`run_refusal`).

4. **Verified by reading code during kickoff:**
   - `Forward::attach` -> `PeerPool::operate` -> `RequestError::into_error` ->
     `Error::refused` -> `Error::named` forwards peer `code`, `sentence`, and
     `data` unchanged.
   - `session_agent_evidence` returns `Unknown` (not `Dead`) when only a
     launcher is admitted with no provider PID, so `resume_intent` returns
     `TakeOver`.
   - `with_machine_store` answers `unavailable` when the DB file is absent.
     Concept review took that answer for attach too rather than a separate
     `path.exists()` branch: no test pins `not_found` on an empty home, and a
     server without a store holds no Session. Reversible by restoring the
     branch in `attach_here`.

5. **Desktop is untouched.** Its TUI panes run `lf open … --here`, which goes
   through the `routed_terminal` fallthrough and already shows the take-over
   reading in one step.

6. `ServerError` conforms to `StructuredError`, so both
   `machineConnectionMessage(refusal)` and `FailureText(refusal)` return
   `refusal.failure`. Share the entire handler in TerminalLink. Keep
   `outcome_unknown` on writes in the separate reconnect branch.

7. The Mobile fixture scripts attach and open refusals in arrival order.
   The tests check the first operation and the confirmed writes separately.
   The routed CLI still consults session.open under the launch lock as planned.

## QA

8. The Mac firewall held the ad-hoc branch server. I did not sign it with the
   Developer ID or relay around the firewall; the app reached the private server
   over its Unix socket from a temporary Simulator test instead.
9. Fixed a bug that `main` also has: after a terminal ends, **Start it again** /
   **New shell** sent nothing. One line in `TerminalLink`; included here because
   it is the screen after a taken-over Session exits.

## Protocol 84 compression

10. Kept peer ticket expiration separate because a bridge must honor the
    upstream deadline. Local Sessions and Workspace shells share one ticket
    constructor and the same reply path. A matching held terminal still wins
    over a pending holder, so attach skips the pending lookup on success.
