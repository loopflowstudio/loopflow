Upgrade `lf`, Loopflow Desktop, and the iPhone app together, and restart the
server on each registered Machine. Clients and peers must speak protocol
revision 24 (`MIN_REVISION = 24`). The additive `loopflow.db` migration and the
`history.db` v5 → v6 upgrade run during the upgrade.

The earlier live-tail build advertised revision 24 with a minimum of 23. Both
ends must report a minimum of 24 for this rollout.

- **Protocol frames & target-operation selectors:**
  - Rename `ClientMessage::Checkpoint { id, checkpoint }` to
    `ClientMessage::Mark { id, mark }`, and `ServerMessage::Reading.checkpoint`
    to `resume`.
  - Standardize target operations on `work`, `session`, `run`, `flow`, and
    optional explicit `machine`: `usage.report` (`work`), `run.get` (`run`,
    `machine`), `session.transcript` / `session.transcript.chunk` /
    `session.live_tail` (`session`, `work`, `machine`),
    `session.continuity` / `session.draft.*` /
    `session.reading.handoff` (`work`, `machine`), `session.open` /
    `session.attach` (`work`), `session.get` / `session.steers` /
    `steer.preview` / `steer.retract` (`machine`), `steer.get` / `session.steer`
    (`work`, `machine`), `creation.get` (`work`), and `config.settings` /
    `RentalLaunch` (`flow`).
- **Runs, Stops & `run.admit`:**
  - Rename `Run.position` to `Run.status`, `Session.presence` to
    `Session.status`, and drop `"standing"` in favor of `"primary"`.
  - Type `RunStep.stop` as `Option<Stop>` (`checkpoint` or `external_wait`).
    `Checkpoint` adds `run_id` and `work_id` and nests `answered_*` fields under
    `answer: Option<CheckpointAnswer>`.
  - `RunAdmitRequest` replaces `graph` and raw `flow` with
    `flow: Option<FlowSelector>` (`named` or `inline`). Send a `null` envelope
    `request_id` on `run.admit` (non-null returns `invalid`); replaying a
    completed `request_id` after Run replacement or Workspace retirement returns
    the live `Ended` result instead of `outcome_unknown`.
  - Completing or abandoning Work closes any waiting stop (`Interrupted`);
    reopening mints a fresh `run_step_id`, so delayed replies naming the old
    step return `conflict`.
- **Sessions, usage & `history.db`:**
  - `Session` adds nullable `run_id`, `run_step_id`, and `ended_at`.
  - Replace `Usage`, `TranscriptUsage`, and `TaskSpend` with shared `TokenUsage`
    (`{ input_tokens, cached_input_tokens, output_tokens, cost_usd }`) across
    `Session.usage`, `MachineSpend.usage`, `TranscriptTurn.usage`,
    `SkillUsage.usage`, and `WorkUsage.usage`. `input_tokens` counts all input
    tokens (uncached, cache reads, and cache writes), so `Session.usage` and
    `MachineSpend.usage` report higher `input_tokens` than revision 23 for the
    same turns. `UsageReport` renames Task fields to Work vocabulary
    (`top_works`, `average_work_cost_usd`, `priced_work_count`, `work_count`).
  - Deleting and recreating `history.db` starts a new generation and preserves
    previously synced daily spend rollups instead of retracting them to zero.
- **Config & Workspace PR scoping:**
  - `Setting.value` uses typed `ConfigValue`; `ConfigLayerSource::PersonalGlobal`
    becomes unit `PersonalRoot`, and `LocalWorkSetting { work_id }` reports
    host-local Work settings in `config.explain`.
  - `Workspace.pull_request`, `landing`, and `ci_incident` are scoped strictly
    to one `workspace_id`; publishing while another Workspace holds an unsettled
    PR for the same Work refuses with `invalid_authority` naming the blocking PR.
