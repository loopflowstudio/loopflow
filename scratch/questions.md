# LOO-1185 questions

1. When should an unattended build stop? (concept-review, 2026-12-02)
   a) when the plan's promised behavior works; other findings go to Deferred
      findings (taken, headless; see plan "Stopping rule")
   b) when a fresh review finds nothing in scope (old rule; ran 21 rounds on LOO-1145)
   c) reorder only for now
2. compress every round (plan's choice) or once before the loop? Kept every
   round so the review always sees compressed code.
