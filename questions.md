# Questions

## 1. Should interactive `agy` attach to the shared server by default?

Probed on `agy 1.6.7` during concept review: under `agy --server`, every command the agent runs gets the shared daemon's environment, not the terminal's that launched the Session. The plan restores what lf itself sets (caller Session, holder terminal, capture key) from a per-Session env file. It cannot restore what the terminal had: secrets injected by `doppler run`, an activated venv, direnv variables.

What a person sees under each option:

- **Default on (assumed; the brief asks for it).** `lf steer` reaches an open `agy` TUI at once, drafts and timers untouched. A command the agent runs that needs a variable from the launching shell fails as if the variable were unset. The way back is to stop the daemon (`agy server stop`), after which lf launches standalone.
- **Opt-in through harness config.** Nothing changes for anyone until they ask. Steers to `agy` keep waiting behind drafts and timers, which is the problem this Task exists to fix.

Reversible either way: the mode is one launch argument. Taken: default on, with the loss stated in `release/unreleased/` and `docs/sessions.md`.
