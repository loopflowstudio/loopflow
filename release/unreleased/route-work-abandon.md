### `work.abandon` now routes to the Machine holding your claim

No protocol revision bump or database migration is needed.

`lf abandon`, `lf work abandon`, and served `work.abandon` now forward to the
Machine holding your claim so it enforces stopping-session and live-descendant
refusals and retires its checkout, branch, and PR immediately. Unclaimed Work,
released rentals, Areas, and Work claimed by a teammate continue to abandon
locally.

Previously, abandoning Work claimed on an unreachable Machine canceled the plan
locally on the calling Machine. It now refuses with `unavailable` and writes
nothing on either Machine. To cancel that Work, bring the holding Machine back
online and retry, or run `lf machine rm <machine>` if a personal Machine is
gone for good (claims held there then abandon locally).
