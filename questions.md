Resolve the live upstream lazily in stacked_base_commit so only a changed parent triggers the existing fetch. Preview supplies its local ref directly.

Compress pass shares the parent-change predicate instead of passing a lazy resolver. Only a changed parent needs upstream resolution during live sync.
