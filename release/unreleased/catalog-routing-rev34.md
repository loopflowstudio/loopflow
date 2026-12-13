Update Loopflow Desktop, Loopflow Mobile, the CLI, and Machine servers together
to Protocol revision 34 (`x-revision: 34`, `x-min-revision: 34`; clients on
revision 33 or earlier receive `incompatible`).

Forwarded reads and subscriptions over SSH no longer carry `Sender`,
`Selection`, or `forward.env` secrets:

- `peer_read` (`{ type, id, operation, repository }`) carries repository-scoped
  reads over SSH with no `idempotency_key`, `sender`, `selection`, or `secrets`,
  and refuses write operations with `invalid`.
- `peer_subscribe` (`{ type, id, operation, resume, repository }`) replaces
  `sender` with `repository`.
- `peer_request` is now write-only and refuses read operations with `invalid`,
  confining forwarded secrets to launching writes (`run.admit`, `run.continue`,
  and `work.auto` with `auto: true`).
- Plain `request` / `subscribe` frames from an SSH peer are admitted only for
  resident operations (such as terminal, Workspace shell, continuity, and
  explicit-`machine` reads including `run.ls` with `work_id: null`).

`lf server describe --json` expands `x-runs` from 7 to 9 variants (splitting
`on_session` into `on_machine_or_work`, `on_session`, and `on_steer_target`, and
moving `session.draft.set`, `session.draft.claim`, and
`session.reading.handoff` onto `on_pinned_work`) so every routed operation,
including terminal, Workspace shell, continuity, `steer.preview`, and
`session.steers`, is placed from the checked catalog.

Infrequent control writes (`run.admit`, `run.answer`, `run.continue`,
`run.pause`, `work.auto`, `work.claim`, and `work.unassign`) now open a fresh
SSH pipe rather than reusing a pooled idle pipe.

Saved Desktop creation journal records from protocol revisions 32 and 33 remain
compatible on upgrade; no manual cleanup is required.
