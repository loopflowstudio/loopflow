# Plan: Separate Captured Skill Bindings from Resolved Skills

## Outcome & demo

`Skill` represents only a launchable, resolved Skill definition with non-optional `content: String`. Captured Graph steps (`ConcreteSkill`, `ConcreteXor`) hold `CapturedSkill`, which has no `content` or `action_style` field and must be resolved via `CapturedSkill::resolved()` before prompt formatting, settings resolution, or `SkillInvocation` construction. Authored Flow steps (`Step`) hold `StepTarget::Skill(SkillReference)` rather than reusing `Skill`. Step-level `action_style` is captured in `OccurrenceSettings.values` so every captured builtin serializes strictly as `{name, occurrence}` and the stored `action_style` override special-case is deleted.

**Acceptance check (headless):**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib 'graph::tests::captured_bindings_survive_checkout_changes' < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib 'graph::tests::captured_extensions_freeze_only_the_direct_addendum' < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib 'lf::navigation::landing_tests::captured_delivery_steps_still_resume_after_upgrade' < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib 'lf::commands::graph::tests::linear_on_demand_graph_steps_acquire_before_spawning' < /dev/null
```
Proves end-to-end: (1) a builtin step with `action_style: exploratory` serializes strictly as `{name, occurrence}` (with `action_style` in `occurrence.values`) and resolves to a `Skill` with `action_style: Some("exploratory")` and current builtin `content: String`; (2) direct builtin extensions freeze only their addendum and merge beneath the installed builtin; (3) persisted SQLite `runs.graph` rows from earlier releases still deserialize and resolve cleanly; (4) `lf` graph execution resolves `CapturedSkill` into a `SkillInvocation` with `content`, `action_style`, and `occurrence` intact.

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
| --- | --- | --- |
| `Skill` (`graph::Skill`) | **survives** (narrowed) | Resolved, launchable Skill definition only (`content: String`, never `Option<String>`). Consumed by prompt rendering, `SkillInvocation`, settings resolution, and `Target::Skill`. |
| `CapturedSkill` (`graph::CapturedSkill`) | **survives** (new, split from `Skill`) | Frozen binding inside `ConcreteSkill`, `ConcreteXor`, and `CapturedGraph`. Holds `{ name, occurrence, binding }` with no `content` or `action_style` field; converts to `Skill` only through `resolved()`. |
| `SkillBinding` (`graph::SkillBinding`) | **survives** (new, inside `CapturedSkill`) | Exhaustive representation of the three capture forms: `Builtin`, `BuiltinExtension { source: SkillOrigin, body: String }`, and `Frozen(Box<FrozenSkill>)`. Replaces implicit `Option` combinations (`content.is_none()`, `source.body.is_some()`). |
| `FrozenSkill` (`graph::FrozenSkill`) | **survives** (new, inside `SkillBinding::Frozen`) | Frozen non-builtin/legacy snapshot fields (`source`, `agent`, `settings`, `action_style`, `docs`, `content`) without duplicating `CapturedSkill`'s `name` and `occurrence`. |
| `StepTarget` + `SkillReference` (`graph::StepTarget`, `graph::SkillReference`) | **survives** (new, split from `Target` / `Skill`) | Authored Flow step representation before catalog capture (`Step.target: StepTarget`). Holds `{ name, occurrence, values }` so bare steps and `- step: {...}` mappings share one capture path in `compile_steps` without constructing fake empty `Skill`s. |
| `Target` (`definition::Target`) | **survives** (narrowed) | Named-definition lookup result from `resolve_definition`: strictly `Skill(Skill) \| Graph(GraphDefinition)`. Drops impossible `Breakpoint`/`Command`/`Xor`/`Loop` variants that existed only because `Step` reused `Target`. |
| `OccurrenceSettings` (`config::settings::OccurrenceSettings`) | **survives** | Carries defining Flow provenance and step-level overrides in `values`, now including step-level `action_style` via `OccurrenceSettings::action_style()`. |
| `SkillOrigin.body` | **collapsed** into `SkillBinding::BuiltinExtension.body` | Resolved `Skill.source` never has an extension addendum; moving `body` onto `BuiltinExtension` keeps `SkillOrigin` strictly file provenance while preserving the exact on-disk JSON layout (`source.body`). |
| `resolve_skill_reference` (`graph/mod.rs`) | **deleted** | Existed only to untangle bare-captured vs uncaptured `Skill`s and smuggle top-level `action_style` onto captured builtins. Replaced by direct `catalog.capture_skill(&name)`. |
| `Skill::resolved()` | **deleted** (moved to `CapturedSkill::resolved()`) | Resolved `Skill`s are already launchable; callers of `ProcessPromptInput`, `config::definitions::candidates`, and `resolve_definition` never re-resolve. |
| `Skill::named()` (production) | **deleted** (kept `#[cfg(test)]` only) | Every production caller was constructing an authored reference or captured binding; removing it from production makes constructing an empty `Skill` impossible outside unit tests. |
| Empty `<lf:skill:...>` branch (`prompt/mod.rs`) & `"vendor_skill"` branch (`prompt/attribution.rs`) | **deleted** | Unreachable once `Skill.content: String` is non-optional. |
| `StoredSkillInvocation` (`skills/invocation.rs`, private) | **migration-only / wire compat** | Private serde adapter in `SkillInvocation::read` that reads both runtime `--skill-input` captures (which carry `content`) and exported `.agents/skills/*/*.json` recipe inputs (which carry `{name, occurrence}` with no `content`) without changing exported recipe files on disk. |
| Legacy top-level `action_style` fold in `CapturedSkill::deserialize` | **migration-only / DB compat** | Deserializes any PR #2553 transition row carrying top-level `"action_style"` on a `Builtin`/`BuiltinExtension` by folding it into `occurrence.values["action_style"]`. |

## Source of truth & affected surfaces

- **Canonical records:**
  - Persisted `runs.graph` / `task_graphs.graph` JSON (`CapturedGraph { steps: Vec<ConcreteStep> }`): unchanged table/column schema; no SQLite migration needed.
    - `SkillBinding::Builtin` serializes strictly as `{"name": "...", "occurrence": ...}` (omitting `occurrence` when `None`).
    - `SkillBinding::BuiltinExtension` serializes identically to PR #2553: `{"name": "...", "source": {..., "body": "..."}, "occurrence": ...}`.
    - `SkillBinding::Frozen` serializes identically to existing frozen rows (`content` always present).
    - Deserialization rejects corrupt objects that have `source: Some(...)` with neither `content` nor `source.body` rather than silently treating them as `Builtin`.
  - `OccurrenceSettings.values`: carries validated Launch settings from `config::settings::metadata` plus optional string `"action_style"`.
    - `config::settings::resolve_with` already filters candidate maps with `catalog::definition(key).is_some()`, so `"action_style"` stays out of `Config`, `lf config show`, `lf config catalog`, and Desktop settings without error or warning.
    - `config::definitions::projection` and `host_preferences` call `metadata()`, so `"action_style"` stays local to the captured occurrence and does not change remote preference profiles or wire DTO schemas (`tests/fixtures/dto/server_schema.json`, `SettingsTargetPicker.swift`).
  - `SkillInvocation` (`--skill-input` and `AgentProcessRequest`):
    - Runtime Graph launches (`lf/commands/graph.rs`) write resolved `SkillInvocation` (always includes `"content": "..."`, even if empty `""`).
    - Exported native recipes (`skills/mod.rs::render_graph_export`) write `{"skill": {"name": ..., "occurrence": ...}, "arguments": ""}` (omitting `"content"`).
    - `SkillInvocation::read` distinguishes them via `CapturedSkill` (`SkillBinding::Builtin` => recipe, load fresh from `repo`, attach `occurrence`, apply `occurrence.action_style()`, apply `message`; `Frozen`/`BuiltinExtension` => runtime capture, resolve without consulting `repo`).
- **Every consumer:**
  - `loopflow-execution`: `graph/mod.rs`, `definition/mod.rs`, `skills/catalog.rs`, `skills/invocation.rs`, `skills/mod.rs`, `skills/listing.rs`, `task_graph.rs`, `graph/runner.rs`, `graph/compiled.rs`, `graph/instructions.rs`, `graph/transitions.rs`, `config.rs`, `config/settings.rs`, `config/definitions.rs`, `engine/config.rs`, `ops/run/admission.rs`, `prompt/mod.rs`, `prompt/process.rs`, `prompt/attribution.rs`, `store/` & `ops/session/` tests, `tests/support/mod.rs`.
  - `loopflow`: `bin/lf.rs`, `lf/commands/graph.rs`, `lf/commands/run.rs`, `lf/navigation.rs`, `adapter_tests.rs`, `tests/cli_discovery.rs`, `tests/work/graph_tests.rs`.
- **Absent & error states:**
  - Builtin removed in a newer `lf` binary: `CapturedSkill::resolved()` returns `LoadError::SkillNotFound(name)`. Preflight (`admission.rs::validate_agents`, `lf/commands/graph.rs`, `bin/lf.rs`) and `lf install` compatibility checks surface this error before launching any harness.
  - Builtin extension whose parent builtin was removed: `CapturedSkill::resolved()` returns `LoadError::SkillNotFound(parent)`; missing `extends: lf:<parent>` returns `LoadError::InvalidSkill`.
  - Invalid step-level `action_style` (non-string in Flow YAML): rejected at Flow parse time with `LoadError::InvalidGraph`.

## Boundaries & security

- **Performance & compatibility:** No extra disk I/O at Flow parse time (bare skill steps no longer eagerly read/parse files that will be captured in `compile_graph`); `CapturedSkill::resolved()` reads only embedded builtins in memory. All existing SQLite fixtures (`waiting_land_released.sql`, `tests/fixtures/wave/*.jsonl`, `legacy_interactive_graphs.rs`, `migration_runner.rs`) deserialize unchanged.
- **Security:** Internal Rust type refactor only — no auth, secret, sandbox, telemetry, credential forwarding, or network boundary changes. `lf security-review` is not needed.

## What goes

- `SkillOrigin.body` field (`rust/loopflow-execution/src/skills/catalog.rs`).
- `Skill::resolved()` (`rust/loopflow-execution/src/skills/catalog.rs`) — replaced by `CapturedSkill::resolved()`.
- `Skill::named()` in non-test builds (`rust/loopflow-execution/src/graph/mod.rs`).
- `resolve_skill_reference()` and the stored `action_style` override special-case (`rust/loopflow-execution/src/graph/mod.rs`).
- `if skill.content.is_some()` branch in `OccurrenceSettings::capture` (`rust/loopflow-execution/src/config/settings.rs`).
- Implicit `skill.resolved()` re-resolution in `config/definitions.rs::candidates`, `prompt/process.rs::prepare_prompt`, and `definition/mod.rs::resolve_definition`.
- Empty `<lf:skill:...>` branch in `prompt/mod.rs::format_skill_tag`, `format_prompt_with_skill_no_content` unit test, and dead `"vendor_skill"` branch in `prompt/attribution.rs`.
- `Target::{Breakpoint, Command, Xor, Loop}` variants in `definition/mod.rs` and the unreachable `bail!` arm in `rust/loopflow/src/lf/navigation.rs`.
- **Exclusions:** No SQLite migration; no changes to `config::catalog::DEFINITIONS`, `server_schema.json`, or `swift/` UI; no changes to `docs/orchestration.md` (user-visible freeze semantics are unchanged).

## Passes

### Pass 1: Core types, occurrence `action_style`, and `loopflow-execution` cutover

Proves the type split compiles cleanly across the engine crate and eliminates every conflated state.

1. **`Skill`, `CapturedSkill`, `SkillBinding`, `FrozenSkill`, `SkillReference`, `StepTarget`:**
   - Narrow `Skill` (`graph/mod.rs`) to `content: String` (always serialized, no `skip_serializing_if`) and make `Skill::named` `#[cfg(test)]`.
   - Remove `body` from `SkillOrigin` (`skills/catalog.rs`).
   - Define `CapturedSkill`, `SkillBinding`, and `FrozenSkill` with custom `Serialize`/`Deserialize` matching the existing SQLite JSON shapes (including folding any legacy top-level `action_style` on `Builtin`/`BuiltinExtension` into `occurrence.values`).
   - Move `resolved()` to `CapturedSkill::resolved(&self) -> Result<Skill, LoadError>`, applying `self.occurrence.as_deref().and_then(OccurrenceSettings::action_style)` uniformly across all three variants.
   - Narrow `definition::Target` to `{ Skill(Skill), Graph(GraphDefinition) }`, introduce `StepTarget` and `SkillReference` for `Step`, and have `DefinitionLoader` share name resolution between `resolve` (`-> Target`, loading skills directly) and `resolve_step` (`-> StepTarget`, keeping authored `SkillReference`).
2. **Occurrence `action_style` & capture simplification:**
   - Update `SkillMapping` (`graph/mod.rs`) to parse `{ name, id, action_style, settings }` directly without deserializing `Skill`.
   - Replace `OccurrenceSettings::capture(..., &Skill)` with `OccurrenceSettings::capture_values(settings, action_style)` + `OccurrenceSettings::from_values(...)` + `OccurrenceSettings::action_style(&self) -> Option<&str>`.
   - Delete `resolve_skill_reference`; have `compile_steps` and `compile_branch` call `catalog.capture_skill(...)` directly and attach `OccurrenceSettings`.
3. **Update all `loopflow-execution` consumers & tests:**
   - Update `ConcreteSkill.skill`, `ConcreteXor.router`, `ResolvedGraphItem::Xor.router`, `task_graph::reachable_skills`, `task_graph::CapturedGraph::rebase_sources`, and `graph::instructions`.
   - Update `skills/mod.rs::render_graph_export` and `skills/invocation.rs::SkillInvocation::read` (via private `StoredSkillInvocation` using `CapturedSkill`, applying `occurrence.action_style()` on recipe loads).
   - Remove implicit `.resolved()` calls from `config/definitions.rs::candidates` and `prompt/process.rs::prepare_prompt`; resolve `CapturedSkill` explicitly in `engine/config.rs::graph_steps` and `ops/run/admission.rs::validate_agents`.
   - Remove the empty-tag branch in `prompt/mod.rs::format_skill_tag` (and `format_prompt_with_skill_no_content`) and the `"vendor_skill"` branch in `prompt/attribution.rs`.
   - Update `loopflow-execution` unit tests and `tests/support/mod.rs`.
4. **Focused check:**
   - Run `cargo test -p loopflow-execution --lib` on `graph::`, `skills::`, `config::`, `prompt::`, `task_graph::`, `definition::`.

### Pass 2: CLI crate cutover, compatibility tests, and final verification

1. **Update `rust/loopflow` callers and tests:**
   - `bin/lf.rs`: simplify `execute_target` match (`Target::Skill` / `Target::Graph`) and resolve `reachable_skills` before `check_launch_agents`.
   - `lf/commands/graph.rs`: resolve `reachable_skills` before `check_launch_agents`, verify `run_skill` passes `skill.skill.resolved()?`, update unit tests to `CapturedSkill::named`.
   - `lf/navigation.rs`: drop unreachable `Target` arm, read `skill.content` directly without `unwrap_or_default()`, update `landing_tests` assertions (`CapturedSkill::resolved()` / `SkillBinding` inspection).
   - `adapter_tests.rs`, `tests/cli_discovery.rs` (update line 1081 to serialize `compile_graph(&graph, ...)` and assert via `step.skill.resolved()`), `tests/work/graph_tests.rs` (`StepTarget`).
2. **Add regression coverage:**
   - Assert builtin capture with step-level `action_style` serializes strictly as `{"name": ..., "occurrence": ...}` (no top-level `action_style`), and resolves with `action_style` applied.
   - Assert custom/frozen skill with step-level `action_style` also resolves with the step-level override.
   - Assert PR #2553 transition JSON (`{"name": "implement", "occurrence": {...}, "action_style": "exploratory"}`) deserializes into `SkillBinding::Builtin` with `action_style` in `occurrence.values` and resolves identically.
   - Assert malformed JSON (`source` present without `content` or `source.body`) fails deserialization cleanly.
   - Assert exported native recipe with step-level `action_style` retains that `action_style` through `SkillInvocation::read`.
3. **Verification:**
   - Run the acceptance check commands above plus `cargo fmt --check`, `uv run python scripts/check_architecture.py`, and `uv run python scripts/check_repo_rules.py`.
