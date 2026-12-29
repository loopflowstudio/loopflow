### Hourly usage rollups

Upgrade the Hub and every Machine together to plan protocol v7. Older peers
cannot sync until upgraded. Local reads still work. Desktop and Mobile need
no separate upgrade.

The Personal channel now syncs only UTC hourly usage rollups. On the next
sync, Machines automatically resend pending Work and hourly edits from any
upload that included daily rollups.

`lf config`, `lf usage`, `lf work show`, and all three `usage.repositories`
windows now use hourly rollups. Older usage saved only in daily rollups
stays on disk but drops out of reports. If you recreated `history.db`, Work
spend can increase because a new turn replaces only its own hour, preserving
other hours from the same day.
