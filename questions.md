# Open questions — Task 291851

Assumptions taken headless. Each is reversible in a line or two.

1. **Narrow Desktop Review (<720 pt) with a page open shows two notices for
   one away Machine**: the `Review unavailable on Mini` banner (red, **Retry**)
   and the page's `Mini is away; showing what was last read` (**Retry**).
   Mobile hides the banner while a page is open. Assumed: leave the banner
   alone, because at ≥720 pt the list is visible and the banner is about the
   list. The matching fix is to hide it when the list is not on screen, which
   needs the width from inside the `GeometryReader`. Worth doing here if the
   screenshots look loud.
2. **Links to another page while the Machine is away** still navigate on
   Desktop and land on the `Page unavailable` empty state; Mobile keeps your
   place and posts `PageAway.refusal`. Assumed out of scope: the brief names
   the callout and the re-read only.
3. **The local Machine not live on Desktop** reads `<this Mac's label> is
   away; showing what was last read`. Assumed acceptable and rare (the local
   server restarting). The alternative is `.link` for the local Machine, which
   shows nothing on a held page because Desktop has no connection line.
4. **Going away now triggers one read that is expected to fail.** That is what
   makes the held line appear promptly. If a transport ever hangs instead of
   failing fast on an away Machine, the line would wait on its timeout; QA
   should watch the time from stopping the peer to the line appearing.
