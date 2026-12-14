# Assumptions taken while headless (Task 591524)

- **Snapshots were online, not quiesced.** "Never modify live stores or installations" was read as ruling out stopping live writers. Each file is transaction-consistent; `loopflow.db` and `history.db` of a Machine are ~1 s apart, the two Machines ~10 s apart. If a quiesced pair is wanted, someone has to stop both servers.
- **mini-heart snapshot used a temporary 0700 directory on mini-heart** (`~/.cache/lf5e-snap`, removed after copy). Counted as not touching its store or install.
- **One process listing on mini-heart printed other Sessions' command lines into this run's log** (a `pgrep -fl` during the SSH probe). No secrets seen; flagged because the direction was to keep raw data out of logs. Later probes cut command lines.
- **Rehearsal copies live in `~/.cache/loopflow-5e-rehearsal`**, not under `~/.lf/copies`, so no `lf` retention or cleanup pass can touch or publish them.
- **No `lf server` was started on a copy in pass 1.** A server on a copied real store would run recovery against real checkouts and live PIDs; it waits for a tighter sandbox.
- **Parallel audits ran as headless `lf -b research` in this checkout**, read-only, no cargo. One created a git-ignored `.venv/` via `uv run`.
- **Severity of the thread-claim Session defect** left open (P1 by the audit's rule, one affected Session) until reproduced.
