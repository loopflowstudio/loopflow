# Open questions — 0e585e

Assumptions taken headless; each is reversible.

1. **Link taps while away apply to every other-page link, not only unlisted ones.** The brief names unlisted siblings. A listed sibling strands the reader the same way (no Back stop, nothing loadable), and a peer Machine's listed pages become unlisted once another Machine answers. Narrowing to unlisted-only is a one-line condition.
2. **Phone link down: no in-panel notice at all.** The connection line carries it. If the first ten seconds of bare "Reconnecting" feels too thin over a held page, set `held` unconditionally.
3. **The list keeps "Review unavailable on …" unchanged**, including when the connection line is also showing. The same "connection line speaks for a dropped link" rule could silence it there; left alone because `docs/surfaces.md` promises it and the brief is about the reader.
4. **Copy is new**, built from the existing "The Machine is away; showing what was last read": "<Machine> is away; showing what was last read", "<Machine> is away. This page opens when it reconnects.", "<Machine> is away. Open this link after it reconnects."
5. **Liveness gates the link refusal.** A stale not-live reading refuses a link that would have worked until the next feed reading. Not observed; watch for it in QA.
6. No rendered capture of today's disconnected reader was available; the "observed" section is read from code, not screenshots.
