# Questions

1. **Where should lf read the active Claude login's organization?** Decided 2026-12-05: **(a)** Read `claudeAiOauth.organizationUuid` from Claude's credential store (`security find-generic-password -a $USER -w -s 'Claude Code-credentials[-hash]'` on macOS, or `<claude_dir>/.credentials.json`), parsing only the org UUID without logging or retaining token fields. Sending back through `implement` → `qa` to replace the `.claude.json` `oauthAccount` read and re-verify against real Claude.

- Receipt wording for a wake held on account mismatch: chose "is on another Claude account and reads this when you send it a message" over "belongs to another Claude account; waiting for its next turn or a login switch". Reversible; see plan "Choices made for review".
- Should lf carry an idle conversation to the new login itself when news arrives (instead of waiting for a person)? Needs a way to make Claude's copy without its account prompt. Would be its own Task.
- The owner read stops after eight lines or 16 KiB, whichever comes first. A larger header leaves the owner unknown.

- The process lookup serves only Claude copy confirmation. Kept it specific to that caller and left the receipt example in the Sessions guide.

- Claude 2.1.337's remembered-move key uses the full owner and active login pairs, in that order. The mismatch itself stays organization-only. When a stored OAuth login lacks an organization, use its profile only if the account IDs do not disagree. No stored OAuth login means unknown. A non-null `restricted` on the owner skips the approval check.
- The inbox directory distinguishes the default Claude home from an ordinary custom config dir. It does not carry a separate `CLAUDE_SECURESTORAGE_CONFIG_DIR` or distinguish explicitly setting `CLAUDE_CONFIG_DIR` to the default directory. Keep the ordinary service names in this pass rather than guessing across two Keychain items.

- 2026-12-05 concept review Q1 (predict vs read Claude's answer): headless choice (b), keep the predictor and file "read Claude's refusal, return the steer to pending" as its own Task at ship-review. Alternative (c) deletes the predictor. Q2 (list held conversations in task status/Desktop): headless choice (a), no Task unless holding persists a week on 2.1.337.

- Sync onto main: keep the QA guide consolidation and move only the Claude account probe into held-sessions QA. Preserve the branch’s boundary notes in the shortened server README.
