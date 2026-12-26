# Questions

Nothing blocks. Assumptions taken in concept review (all reversible, detail in `plan.md` → Deferred findings):

1. A no-op dev tick trusts the installation record and public link; it does not re-hash the app bundle or re-check the store's migration frontier. Today's tick does both inside promotion.
2. A no-op does not re-ensure the update schedule.
3. The in-place repair tier (matching files, unsettled record, no download) is out of scope; that state downloads and promotes as today.
