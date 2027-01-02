# Open Choices & Assumptions (Headless Kickoff)

1. **Separating all three states (`Skill`, `CapturedSkill`, `StepTarget`/`SkillReference`) and making `Skill.content: String` (non-optional):**
   - *Chosen:* Make `Skill` strictly a launchable definition (`content: String`, no `Skill::resolved()`, `Skill::named` test-only), split `CapturedSkill` (`Builtin | BuiltinExtension | Frozen`) for compiled/persisted steps, and split `StepTarget`/`SkillReference` from `definition::Target` (`Skill | Graph`).
   - *Passed over:* Keeping `Skill.content: Option<String>` and reusing `Target::Skill(Skill)` for authored steps (would have left `OccurrenceSettings::capture`, `format_skill_tag`, and `resolve_skill_reference` inspecting `content.is_some()`).
   - *Reversible:* Yes, confined to internal Rust types with unchanged SQLite and wire JSON.

2. **Keeping `action_style` out of `config::catalog::DEFINITIONS`:**
   - *Chosen:* Store step-level `action_style` directly in `OccurrenceSettings.values["action_style"]` (validated as `Option<String>` in `SkillMapping`), read by `CapturedSkill::resolved()` and `SkillInvocation::read()`, and ignored by `config::settings::resolve_with` (which already retains only catalog-defined keys).
   - *Passed over:* Adding `action_style` to `config::catalog::DEFINITIONS` (would expose it in `lf config catalog`, `.lf/config.yaml`, Desktop Settings UI, and wire schemas when the brief only asks to move step-level `action_style` into `OccurrenceSettings.values`).
   - *Reversible:* Yes, adding a catalog definition later is additive.

3. **No compatibility fold for PR #2553 transition rows (plan review):**
   - *Chosen:* A content-less captured binding ignores a top-level `action_style`; nothing folds it into `occurrence.values`.
   - *Evidence:* #2553 merged 2027-01-01 and is untagged; no repository Flow sets step-level `action_style`; `~/.lf/loopflow.db` on the dev Machine has 0 such bindings in 5958 `runs` and 1100 `task_graphs` rows. Other Machines were not read.
   - *Cost if wrong:* one in-flight step on an unreleased build runs with the Skill's own `action_style` instead of the step's.
   - *Reversible:* Yes, the fold is additive.

4. **`CapturedSkill` as an enum with `Frozen(Box<Skill>)`; recipe inputs never parse as `CapturedSkill` (plan review):**
   - *Chosen:* One enum instead of `CapturedSkill { binding: SkillBinding }` + `FrozenSkill`; `StoredSkillInvocation` reads `Resolved(Skill) | Reference { name, occurrence }`.
   - *Passed over:* Reading recipe inputs as `SkillBinding::Builtin` and loading from the repository — a recipe names repository Skills too, so `Builtin` would mean two things.
   - *Reversible:* Yes, internal types; stored and exported JSON unchanged.


5. **Preflight resolution and authored references (implementation).** Resolve the selected steps once in `task_graph::reachable_skills` and return `Result<Vec<Skill>, LoadError>`. All three launch sites need that same result and map failures to preflight errors. The alternative duplicates the resolution loop in each caller.

6. **Occurrence construction (compress).** Build occurrences while parsing each authored position and reuse the resulting name and occurrence as the recipe reference. The one-Skill adapter keeps its unaddressed occurrence. XOR routers still have no step settings. This removes the temporary overrides map and the second walk without changing saved JSON.

7. **Settings fixture (CI repair).** Treat the literal in `captured_defaults_keep_fallback_meaning_and_explicit_empty_docs` as a resolved Skill fixture, since it supplies its own defaults and feeds `resolve_layers`. Give it prompt content and keep the existing assertions.

8. **Docs fixture (CI repair).** Give `captured_docs_preserve_omission_reset_and_addition` the same resolved Skill prompt content as its sibling fixture. Keep the JSON round trip and all four docs declarations.
