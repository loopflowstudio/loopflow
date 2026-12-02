# LOO-1142 open questions

1. If the rented Linux Machine can't provide a copy-on-write volume, does the
   Task stop at "cold start on Linux observed, reflink arm not run" (taken,
   reversible), or should a second Linux box be found so both arms are
   observed? No Linux Machine in use is known to have such a volume.
2. Count first-parent landings by the Rust files they touch (taken). Manabot
   counted 44 with this rule and 2 with the PR-title filter at `08818c02`.
3. Ship before `lf wt prune --builds` sees nested targets (taken; follow-up
   Task), or hold this branch until it does?
4. Treat seeding as a command. Its hook ignores the Python return value, and
   status and the benchmark read the receipt from disk.

The headless ship-review advances with the measured Linux overlay fallback.
A copy-on-write Linux volume would be needed to verify reflinks. Reinstall the
Manabot hook after release. Pruning is LOO-1207 under Runtime's disk-reclamation
Task because it changes the shipped `lf` cleanup command and its deletion checks.
