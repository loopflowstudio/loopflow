### Upgrade tracker queue readers together

Stop older Loopflow processes before opening the store with this release.
Project edits and board order now use the linked Work ID. The automatic
migration keeps pending deliveries, and older binaries will refuse to open
the upgraded store. Keep a pre-upgrade backup if you need to roll back.
