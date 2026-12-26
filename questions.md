# Questions

Nothing blocks. Assumptions taken in concept review (all reversible, detail in `plan.md` → Deferred findings):

1. A no-op dev tick trusts the installation record and public link; it does not re-hash the app bundle or re-check the store's migration frontier. Today's tick does both inside promotion.
2. A no-op does not re-ensure the update schedule.
3. The in-place repair tier (matching files, unsettled record, no download) is out of scope; that state downloads and promotes as today.

4. Keep the existing early recovery error if the initial installation record cannot be read. Only a failed post-resolution freshness check falls through to the usual download. Tests pass a temporary Machine root because changing HOME cannot redirect OS account installation authority.

5. CI repair uses a synchronous Git fixture for the ready checkout. It keeps Task reuse and prune/list assertions and drops assertions on fire-and-forget replenishment, which the failed CI log cannot diagnose. Production checkout behavior stays as it was.
