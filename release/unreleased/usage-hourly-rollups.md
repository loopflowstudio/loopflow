### Hourly usage rollups

Upgrade the Hub and every Machine together. The Personal channel now carries
UTC hourly usage rollups alongside daily rollups and requires plan protocol v5.
Older Machines cannot sync until upgraded. Existing daily rollups and in-flight
uploads retain their measurements; peers that have not synced since v5 appear as
`hourly_missing` in `usage.repositories` until their hourly rollups arrive.
