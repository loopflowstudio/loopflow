# Questions

1. Someone on v0.16.0 with Linear connected upgrades to the next release; their older Linear Tasks carry IDs the new build no longer uses. What should they find? Taken headless: (a) nothing, since both known Machines are rekeyed and the brief bars doc references to the script. Alternatives: (b) one DECISIONS.md sentence naming `git show fbe3d74cba:scripts/rekey_linear_tasks.py`; (c) a Task to detect and name the mismatch at ingestion.
