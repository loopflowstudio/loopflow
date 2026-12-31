# Open questions — 723ceb

Assumptions taken headless; each is reversible before publish.

1. **Sentence lives in Swift, not on the wire.** The brief names
   `{ label, cleaned }`, so the retained sentence is authored once in
   `Loopflow` (`WorkEnding.retained`) and shared by both apps. AGENTS.md says
   sentences shared by CLI and Desktop live in Rust; the CLI's own line
   ("checkout and branches retained") is a different sentence. Alternative:
   `retained: String?` authored in Rust, like `TaskCompleted.pending`. Took the
   brief's shape.

2. **No reason in the Notice.** The cleanup error is CLI-worded ("use --force
   to discard them") and currently goes only to the request journal. Showing
   why (dirty checkout vs. running Session) would need the blockers reworded
   for apps. Left out.

3. **Wording says "may remain".** Cleanup can stop after removing the checkout
   but before deleting the branch, so the Notice does not claim all three
   survive. If "kept" reads better, the Machine has to report which resources
   remain first.

4. **Children are not covered.** Abandon Children can retain a child's
   checkout with `cleaned: true` on the parent. Should the result count
   retained children, or is that its own Task?

5. **Desktop batch with both a failed row and a retained row.** Event Notices
   replace each other; the plan posts the retained Notice last, so the failure
   text is lost while failed rows stay selected. Acceptable, or combine into
   one sentence?

6. **Notice is transient and has no action on Desktop.** Mobile reuses
   `question.show`. A Retry action needs abandon to be allowed on ended Work
   in the apps (the Machine already accepts a repeat).
