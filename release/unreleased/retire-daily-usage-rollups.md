### Retire daily usage rollups

Upgrade the Hub and every Machine together. Plan protocol advances from v6 to
v7 so the Personal channel carries UTC hourly usage rollups (`usage_hourly_rollups`)
exclusively and no longer derives, stores, or replicates daily usage rollups.
Mixed v6/v7 peers refuse to sync until upgraded; local reads continue to work.

All rollup-backed reads (`lf config`, `lf usage`, `lf work show`, and the
24-hour, 7-day, and 30-day windows of `usage.repositories`) now aggregate from
`usage_hourly_rollups`. During migration, pending daily rollup queue entries
are cleared and any in-flight Personal upload containing a daily rollup record
is re-staged automatically on the next v7 sync without losing Work or hourly
rollup edits. `usage_daily_rollups` stays on disk (marked leaving for Step 6)
and is no longer read or written. No Desktop or Mobile upgrade is required.

If you recreated `history.db`, Work spend can increase because a new turn
now replaces only its own hour, preserving other hours from the same day.
Older usage saved only in daily rollups stays on disk but drops out of reports.
