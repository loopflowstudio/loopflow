# Questions

## Assumptions taken in concept review (reversible)

- **Pool pruning left out of this Task.** The brief names the "could not read tracker settings" failure; descriptor exhaustion at `ulimit -n 256` has a different cause and reaches every test binary. Assumed it is a separate outcome. To reverse: restore Pass 2 from Deferred finding 1 in `plan.md`.
- **No `request::isolate` inside plan-sync handlers.** Assumed the unreproduced `LF_SETTINGS` race does not justify a second isolation owner or a change to `lf rental` drain on the CLI. To reverse: see Deferred finding 2.
- **`configured_tracker` and `load_planning_transport` gain a `home` parameter instead of `_at` twins.** Naming only.
- Tracing transport and queued reads found stores at every caller, including planning status and refresh. Passed the store through these helpers. Only the fresh-home CLI paths need ambient tracker settings.
- Compress assumes the bind-back fixture can keep synthetic paths because neither hub.db nor spoke.db triggers the loopflow.db checkout walk. Exercise isolation by breaking and restoring hub config without changing LF_HOME.
