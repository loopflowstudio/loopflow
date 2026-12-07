---
requires: none
produces: validation report
---
Validate graphs and skills and report broken references.

1. Inspect every Flow in the active definition directory shown by `lf flow list` and the builtins.
2. Verify every `step:` or `- skillname` resolves to an existing skill file.
3. Verify every referenced subgraph exists.
4. Flag cyclic graph references.

Report broken references with file and step name (or confirm everything resolves) and exit 0 when clean, 1 otherwise.
