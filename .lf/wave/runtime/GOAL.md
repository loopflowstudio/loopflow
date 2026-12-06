# Runtime

Keep Loopflow's core execution, storage, server, auth, and release machinery reliable and simpler quarter over quarter. Release manages candidates and promotions through [GitHub Actions](../../../release/README.md).

## Bounds

- Every redesign shrinks the tree and removes what it replaces.
- Changes affecting multiple products or release automation state counterexamples and failure modes up front.
- Never add dependencies or persistent state that break offline or single-Machine operation.
