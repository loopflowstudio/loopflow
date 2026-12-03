# Open questions (LOO-1221)

- Concept review Q1 (session shows working vs finished between an in-turn nudge and the model's next row): took 1a, finished until the agent speaks — same as today. Plan choice A.
- Concept review Q2 (rely on `toolEndsTurn` or also match `StructuredOutput` by name): took 2a, the flag alone. Plan choice B.
- Built-code review Q1 (`lf history show --final` on a chat request whose agent spoke again after a background job): took 1a, the later words — one rule for chats and Graph steps. Plan choice F.
- Concept review after pass 2, Q1 (history for a step that ends on prose, gets nudged, then returns JSON): took 1a, a later reading of a turn replaces the kept one — revisits the pass-2 plan's "first write still wins". Plan choice H; for ship-review.
- Pass 3 compares usage against its saved `usage_at`. The Stop hook can save usage before there is a completion. Identical usage stays a no-op when a resumed transcript only changes the inferred end of an interrupted turn.
- Concept review after pass 4, Q1 (a background job's wake in `lf session history`: one turn or two): open for ship-review. Reviewer recommends 1a (fold into the request's turn, delete the `continuation` flag); not built because Done when holds and each review since pass 2 raised a new target. Revisits plan choice C.
- Compression keeps notification IDs and separate usage rows through ship review.
- Headless ship-review advances with the existing turn split. Real-Claude QA confirmed routing and the final answer work on the first attempt. Filed LOO-1222 for the stale notification status and split usage because changing the turn model also affects chat history and Stop-hook reads. The turn model for that follow-up remains open.
