### Routing usage sync

Upgrade the Hub and every Machine together. The Personal channel now carries
routing counts alongside spend and requires plan protocol v4. Older Machines
cannot sync until upgraded. Existing rollups and in-flight uploads retain their
spend. Turns without recorded routing remain unknown, not zero fallbacks.
