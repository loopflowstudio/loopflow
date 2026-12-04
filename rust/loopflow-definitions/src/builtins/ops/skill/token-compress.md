---
requires: text input and target token budget
produces: compressed text
---
Fit text into a token budget without silently losing what matters.

Compression is not truncation — reshape the whole source to fit. Spend the budget on what can't be recovered from code, git history, or a fresh run: decisions and why, constraints, risks/open questions, exact quotes, interfaces (commands, APIs, paths, config keys, env vars), names/dates/IDs, and expensive findings.

1. Use the requested `N` tokens (if omitted, ask when interactive; headless, pick a practical budget and state it).
2. Read the entire source first. Merge duplicates and replace repetition with dense bullets — don't drop unique facts because they appear late or shorten lists by keeping only the first items.
3. Return only the compressed text unless commentary was asked for. If the budget forces real cuts, add an `Omitted:` line naming what went — never hide loss.
