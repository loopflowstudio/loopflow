# Open choices made for review

- **Export only Loopflow's skills.** `lf self sync-skills` stops copying third-party skills between harnesses. Reversible; `lf <name>` still runs them on any harness.
- **Loopflow names win (concept review Q1 → 1a).** Order becomes repo `.lf/skills` > `~/.lf/skills` > builtins > repo native > home native, reversing the kickoff's "do not change `SkillCatalog` precedence" (an agent choice, not recorded direction). Alternatives 1b (repo native still beats builtins) and 1c (today) are in `scratch/plan.md`. Counterexample: a repo relying on `.claude/skills/qa` replacing builtin `qa` via `lf qa`.
- **Stale `~/.codex/skills/advance/SKILL.md` on this Machine (Q2).** Left on disk; with 1a it shows only in Codex's menu. Delete by hand if unwanted.
- **Rename to `lf self export-skills` (Q3).** Deferred, not filed; listed under Deferred findings.
- **Keep nested Claude skills.** Claude Code 2.1.335 advertised both flat and nested project skills in a request captured by a local stand-in. Use the planned `synced/` exclusion for a top-level namespace without its own `SKILL.md`.
- **Keep portable names within 64 characters.** Installed Pi validates the full flattened name. A long Loopflow namespace still needs the existing shortening rule.
- **Graph menu names yield only to Loopflow skills (concept review Q1 → 1a).** A third-party skill in one harness directory no longer removes a Loopflow Graph of that name from every other directory; it still blocks its own path. Alternative 1b is the pass-1 behavior.
- **Reserve the names emitted by `--repo` too.** A repository skill can take the plain flattened name when the full catalog would suffix it because of a home skill. Preserve the scoped skill's menu entry in that case.
- **Concept review Q1–Q3 (menu runs repo-customized skill; rename to export-skills; listing names hidden native files).** All recommended as follow-up Tasks, not this one; left unfiled for ship-review to decide. See `## Deferred findings` in `scratch/plan.md`.

## Ship-review decisions made headless

- Filed LOO-1219 for checkout-aware menu entries. Include QA’s alternate Claude configuration directory in that work because it determines which entries Claude sees.
- Keep the command name and the resolved-source listing. A rename can follow a change in how menus work. The review found only one real hidden native file, the stale home `advance`.
- Mention stale generated file removals in the default sync confirmation. Leave the live home for the next normal install.
