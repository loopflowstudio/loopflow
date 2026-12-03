# Open choices made for review

- **Export only Loopflow's skills.** `lf self sync-skills` stops copying third-party skills between harnesses. Reversible; `lf <name>` still runs them on any harness.
- **Loopflow names win (concept review Q1 → 1a).** Order becomes repo `.lf/skills` > `~/.lf/skills` > builtins > repo native > home native, reversing the kickoff's "do not change `SkillCatalog` precedence" (an agent choice, not recorded direction). Alternatives 1b (repo native still beats builtins) and 1c (today) are in `scratch/plan.md`. Counterexample: a repo relying on `.claude/skills/qa` replacing builtin `qa` via `lf qa`.
- **Stale `~/.codex/skills/advance/SKILL.md` on this Machine (Q2).** Left on disk; with 1a it shows only in Codex's menu. Delete by hand if unwanted.
- **Rename to `lf self export-skills` (Q3).** Deferred, not filed; listed under Deferred findings.
- **Claude `skills` read one level deep** pending the build-step check; fallback is skipping `synced/` by name.
