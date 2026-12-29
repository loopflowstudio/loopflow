# 91c11c open questions

1. **Forwarded memory writes (`run_here`):** if `repository` differs from
   `sender.repository`, refuse it or overwrite it? Today `directory` is overwritten,
   so the sender's repository silently wins. Assumed: refuse with
   `require_peer_work`-style `Invalid`. A mismatched repository means a bug, and
   refusing doesn't make the write unspellable, it makes the bug visible. Both are
   reversible.
2. **Ambient `memory.add` from a page:** the plan freezes it at build to the
   page's own Work, which is what local Desktop does today. The alternative is
   "ambient on a served write = repository". It's simpler, but a Task page's
   ambient note would quietly move up to the repository. Assumed: freeze at build.
3. **Which Machine runs a remote page's operation on Desktop:** it stays local.
   Routing to the page's Machine would make sense if memory didn't sync across
   Machines. Assumed: memory syncs through plan carriers ("Notes whose owning
   Work has not reached this Machine stay out until it does"), so the serving
   Machine doesn't matter.
