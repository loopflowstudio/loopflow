# Open Choices & Assumptions (Headless Kickoff)

1. **Separating all three states (`Skill`, `CapturedSkill`, `StepTarget`/`SkillReference`) and making `Skill.content: String` (non-optional):**
   - *Chosen:* Make `Skill` strictly a launchable definition (`content: String`, no `Skill::resolved()`, `Skill::named` test-only), split `CapturedSkill` (`Builtin | BuiltinExtension | Frozen`) for compiled/persisted steps, and split `StepTarget`/`SkillReference` from `definition::Target` (`Skill | Graph`).
   - *Passed over:* Keeping `Skill.content: Option<String>` and reusing `Target::Skill(Skill)` for authored steps (would have left `OccurrenceSettings::capture`, `format_skill_tag`, and `resolve_skill_reference` inspecting `content.is_some()`).
   - *Reversible:* Yes, confined to internal Rust types with unchanged SQLite and wire JSON.

2. **Keeping `action_style` out of `config::catalog::DEFINITIONS`:**
   - *Chosen:* Store step-level `action_style` directly in `OccurrenceSettings.values["action_style"]` (validated as `Option<String>` in `SkillMapping`), read by `CapturedSkill::resolved()` and `SkillInvocation::read()`, and ignored by `config::settings::resolve_with` (which already retains only catalog-defined keys).
   - *Passed over:* Adding `action_style` to `config::catalog::DEFINITIONS` (would expose it in `lf config catalog`, `.lf/config.yaml`, Desktop Settings UI, and wire schemas when the brief only asks to move step-level `action_style` into `OccurrenceSettings.values`).
   - *Reversible:* Yes, adding a catalog definition later is additive.
