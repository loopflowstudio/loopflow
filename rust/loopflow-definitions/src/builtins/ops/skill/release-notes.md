---
requires: LF_RELEASE_NOTES_CONTEXT env var pointing to JSON release context
produces: RELEASE_NOTES.md
diff_files: false
---
Write release notes that tie why the release changed to what actually shipped.

Read the JSON at `LF_RELEASE_NOTES_CONTEXT` — that is the whole input (don't query git or GitHub). Respect `source_limits.release_notes_bytes` (oversized notes get rejected) and never guess from `omissions` (mention sampling limits only if they weaken a specific claim).

## Synthesize

- `decisions` explain why product direction, policy, or UX shifted; `commits` are the exact shipped first-parent range; `merged_prs` explain context. When they disagree, commits say what shipped and decisions say why.
- Don't paste the decision ledger or list PRs in order. Ground every claim in a commit or PR, omit unshipped work (or mark it "not included"), and for decisions with no shipped code describe only the policy/intent change.
- For `minor` releases, synthesize the whole cycle since the preceding `.0` tag into the final behavior (reconciling later changes with earlier patches).
- Match the voice of `previous_release_notes` if present, fixing raw structure.

## Output

Write raw markdown (no JSON, no outer code fence) to `LF_RELEASE_NOTES_OUTPUT` if set, otherwise `RELEASE_NOTES.md` (when given a preview path, touch no repo files and publish nothing).

First line must be `# v<version>`, followed by:
- **Opening (2–4 sentences of narrative):** why upgrade and what ties the release together.
- **A few thematic sections** named after outcomes (not implementation buckets): short paragraph tying decisions to shipped work, then concise bullets.
- **Operational notes** (only when needed: deploy, migration, compatibility, manual steps) and **Small changes** for minor fixes.

Outcomes first, mechanisms second, specific and factual, zero marketing filler — useful both for someone deciding to upgrade and an operator debugging six weeks later.
