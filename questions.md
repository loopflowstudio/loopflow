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
   peer would fail. If mixed revisions are not a concern here, the bump and
   its release note can be dropped.

3. **Attach reads, never settles.** A provably dead client whose exit was not
   recorded reads as not running (`agent_process_evidence == Dead`), matching
   `resume_intent`. A client of unknown liveness asks for take-over, as open
   does.

4. **Not verified by reading alone:** that `Peer::attach` forwards the peer's
   error `code` and `data` unchanged, and that the Session summary shows a
   client when only a launcher is admitted (no provider PID). Slice 1's
   remote-pane test decides both; if the second fails, the phone keeps
   today's two steps for that window, which is degraded but correct.

5. **Desktop is untouched.** Its TUI panes run `lf open … --here`, which goes
   through the CLI fallthrough and already shows the take-over reading in one
   step. Not re-verified with a rendered Desktop screenshot in this design.
