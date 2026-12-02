# Questions

- Named the plan section realign writes `## Review targets`. concept-review reads it first. Rename it freely.
- Edited only the comment on `realign` in `builtins/task/graph/build.yaml` to match docs; the Graph shape is unchanged (LOO-1185 owns shape).
- No new instruction-level eval case: `scripts/evals/instruction_levels.json` scores actions, not the loop verdict, so a "speculative finding → advance" case would pass with either verdict. Scoring verdicts would be its own change.
- Local builds in this shallow clone need `LOOPFLOW_MIGRATION_ORDER`; the order came from a sibling checkout's built catalog (`target/debug/build/loopflow-storage-*/out/migrations.rs`).
