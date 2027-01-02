# Plan: Separate Captured Skill Bindings from Resolved Skills

## Outcome & demo

`Skill` represents only a launchable, resolved Skill definition with non-optional `content: String`. Captured Graph steps (`ConcreteSkill`, `ConcreteXor`) hold `CapturedSkill`, a three-arm enum (`Builtin`, `BuiltinExtension`, `Frozen(Skill)`) that exposes no `content` and must be resolved via `CapturedSkill::resolved()` before prompt formatting, settings resolution, or `SkillInvocation` construction. Authored Flow steps (`Step`) hold `StepTarget::Skill(SkillReference)` rather than reusing `Skill`. Step-level `action_style` is captured in `OccurrenceSettings.values` so every captured builtin serializes strictly as `{name, occurrence}` and the stored `action_style` override special-case is deleted.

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
| `CapturedSkill` (`graph::CapturedSkill`) | **survives** (new, split from `Skill`) | What a stored Graph step holds, and nothing else holds it. An enum: `Builtin { name, occurrence }`, `BuiltinExtension { name, occurrence, source: SkillOrigin, body: String }`, `Frozen(Box<Skill>)`. `name()` and `occurrence()` / `occurrence_mut()` read across arms; no arm exposes `content` without `resolved()`. |
| `SkillBinding` | **collapsed** into the `CapturedSkill` enum | A struct-plus-binding pair only existed to keep `name`/`occurrence` as fields; the enum carries the same three forms with one type. |
| `FrozenSkill` | **deleted** (never built) | It was `Skill` minus `name` and `occurrence`. A frozen capture is a `Skill` (`content: String` always present), so `Frozen` holds one and serializes through `Skill`'s derive, matching existing frozen rows. |
| `StepTarget` + `SkillReference` (`graph::StepTarget`, `graph::SkillReference`) | **survives** (new, split from `Target` / `Skill`) | Authored Flow step representation before catalog capture (`Step.target: StepTarget`). Holds `{ name, occurrence, values }` so bare steps and `- step: {...}` mappings share one capture path in `compile_steps` without constructing fake empty `Skill`s. |
| `Target` (`definition::Target`) | **survives** (narrowed) | Named-definition lookup result from `resolve_definition`: strictly `Skill(Skill) \| Graph(GraphDefinition)`. Drops impossible `Breakpoint`/`Command`/`Xor`/`Loop` variants that existed only because `Step` reused `Target`. |
| `OccurrenceSettings` (`config::settings::OccurrenceSettings`) | **survives** | Carries defining Flow provenance and step-level overrides in `values`, now including step-level `action_style` via `OccurrenceSettings::action_style()`. |
| `SkillOrigin.body` | **collapsed** into `CapturedSkill::BuiltinExtension.body` | Resolved `Skill.source` never has an extension addendum; moving `body` onto `BuiltinExtension` keeps `SkillOrigin` strictly file provenance while preserving the exact on-disk JSON layout (`source.body`). |
| `resolve_skill_reference` (`graph/mod.rs`) | **deleted** | Existed only to untangle bare-captured vs uncaptured `Skill`s and smuggle top-level `action_style` onto captured builtins. Replaced by direct `catalog.capture_skill(&name)`. |
| `Skill::resolved()` | **deleted** (moved to `CapturedSkill::resolved()`) | Resolved `Skill`s are already launchable; callers of `ProcessPromptInput`, `config::definitions::candidates`, and `resolve_definition` never re-resolve. |
| `Skill::named()` (production) | **deleted** (kept `#[cfg(test)]` only) | Every production caller was constructing an authored reference or captured binding; removing it from production makes constructing an empty `Skill` impossible outside unit tests. |
| Empty `<lf:skill:...>` branch (`prompt/mod.rs`) & `"vendor_skill"` branch (`prompt/attribution.rs`) | **deleted** | Unreachable once `Skill.content: String` is non-optional. |
| `StoredSkillInvocation` (`skills/invocation.rs`, private) | **survives** (wire adapter) | `--skill-input` files come in two shapes: a runtime capture (a resolved `Skill`, `content` present) and an exported recipe input (`{name, occurrence}`, any Skill name, selected in the launch repository). The adapter's skill is an untagged `Resolved(Skill) \| Reference { name, occurrence }` — never `CapturedSkill`, because a recipe names custom Skills too and `{name, occurrence}` in a stored Graph means builtin. `render_graph_export` writes the `Reference` shape; files on disk are unchanged. |
| Legacy top-level `action_style` fold in `CapturedSkill::deserialize` | **deleted** (never built) | PR #2553 is unreleased (merged 2027-01-01, no tag) and no Flow in the repository sets step-level `action_style`. The live store on the dev Machine has 0 content-less bindings with a top-level `action_style` across 5958 `runs` and 1100 `task_graphs` rows (6736 content-less bindings checked). A content-less binding ignores the key. |
| `Target::into_graph` | **deleted** | After the split its only production caller is `graph::load_graph`. `load_graph` asks `DefinitionLoader::resolve_step` directly and wraps a `SkillReference` in a one-step Graph, so no resolved `Skill` is loaded only to be discarded and recaptured. |

## Source of truth & affected surfaces

- **Canonical records:**
  - Persisted `runs.graph` / `task_graphs.graph` JSON (`CapturedGraph { steps: Vec<ConcreteStep> }`): unchanged table/column schema; no SQLite migration needed.
    - `CapturedSkill::Builtin` serializes strictly as `{"name": "...", "occurrence": ...}` (omitting `occurrence` when `None`).
    - `CapturedSkill::BuiltinExtension` serializes identically to PR #2553: `{"name": "...", "source": {..., "body": "..."}, "occurrence": ...}`.
    - `CapturedSkill::Frozen` serializes through `Skill`'s derive, identically to existing frozen rows (`content` always present). Deserialization picks the arm by shape: `content` present => `Frozen`; `source.body` present => `BuiltinExtension`; neither and no `source` => `Builtin`.
    - Deserialization rejects corrupt objects that have `source: Some(...)` with neither `content` nor `source.body` rather than silently treating them as `Builtin`.
  - `OccurrenceSettings.values`: carries validated Launch settings from `config::settings::metadata` plus optional string `"action_style"`.
    - `config::settings::resolve_with` already filters candidate maps with `catalog::definition(key).is_some()`, so `"action_style"` stays out of `Config`, `lf config show`, `lf config catalog`, and Desktop settings without error or warning.
    - `config::definitions::projection` and `host_preferences` call `metadata()`, so `"action_style"` stays local to the captured occurrence and does not change remote preference profiles or wire DTO schemas (`tests/fixtures/dto/server_schema.json`, `SettingsTargetPicker.swift`).
  - `SkillInvocation` (`--skill-input` and `AgentProcessRequest`):
    - Runtime Graph launches (`lf/commands/graph.rs`) write resolved `SkillInvocation` (always includes `"content": "..."`, even if empty `""`).
    - Exported native recipes (`skills/mod.rs::render_graph_export`) write `{"skill": {"name": ..., "occurrence": ...}, "arguments": ""}` (omitting `"content"`).
    - `SkillInvocation::read` distinguishes them by `content`: `Reference { name, occurrence }` => recipe, load `name` fresh from `repo` (builtin or custom), attach `occurrence`, apply `occurrence.action_style()`, apply `message`; `Resolved(Skill)` => runtime capture, used as written. `CapturedSkill` never appears in a `--skill-input` file.
  - `lf config show --graph <flow> --step <id> --json` prints `Inspection.occurrence`, so a step-level `action_style` becomes visible under `occurrence.values` there. Desktop decodes only `graph`, `id` and `address` from it (`SettingsTargetPicker.swift`).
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
- `Target::{Breakpoint, Command, Xor, Loop}` variants and `Target::into_graph` in `definition/mod.rs`, the unreachable `bail!` arm in `rust/loopflow/src/lf/navigation.rs`, and the `Target::Command(..).into_graph()` assertion in `rust/loopflow/tests/cli_discovery.rs`.
- **Exclusions:** No SQLite migration; no changes to `config::catalog::DEFINITIONS`, `server_schema.json`, or `swift/` UI; no changes to `docs/orchestration.md` (user-visible freeze semantics are unchanged).

## Passes

### Pass 1: Core types, occurrence `action_style`, and `loopflow-execution` cutover

Proves the type split compiles cleanly across the engine crate and eliminates every conflated state.

1. **`Skill`, `CapturedSkill`, `SkillReference`, `StepTarget`:**
   - Narrow `Skill` (`graph/mod.rs`) to `content: String` (always serialized, no `skip_serializing_if`) and make `Skill::named` `#[cfg(test)]`.
   - Remove `body` from `SkillOrigin` (`skills/catalog.rs`).
   - Define the `CapturedSkill` enum with custom `Serialize`/`Deserialize` matching the existing SQLite JSON shapes (`Frozen` delegates to `Skill`'s derive).
   - Move `resolved()` to `CapturedSkill::resolved(&self) -> Result<Skill, LoadError>`, applying `self.occurrence.as_deref().and_then(OccurrenceSettings::action_style)` uniformly across all three variants.
   - Narrow `definition::Target` to `{ Skill(Skill), Graph(GraphDefinition) }`, introduce `StepTarget` and `SkillReference` for `Step`, and have `DefinitionLoader` share name resolution between `resolve` (`-> Target`, loading skills directly) and `resolve_step` (`-> StepTarget`, keeping authored `SkillReference` under the selected catalog name, so compile captures the same source the parse selected). `graph::load_graph` calls `resolve_step` and `Target::into_graph` is deleted.
2. **Occurrence `action_style` & capture simplification:**
   - Update `SkillMapping` (`graph/mod.rs`) to parse `{ name, id, action_style, settings }` directly without deserializing `Skill`.
   - Replace `OccurrenceSettings::capture(..., &Skill)` with `OccurrenceSettings::capture_values(settings, action_style)` + `OccurrenceSettings::from_values(...)` + `OccurrenceSettings::action_style(&self) -> Option<&str>`.
   - Delete `resolve_skill_reference`; have `compile_steps` and `compile_branch` call `catalog.capture_skill(...)` directly and attach `OccurrenceSettings`.
3. **Update all `loopflow-execution` consumers & tests:**
   - Update `ConcreteSkill.skill`, `ConcreteXor.router`, `ResolvedGraphItem::Xor.router`, `task_graph::reachable_skills`, `task_graph::CapturedGraph::rebase_sources`, and `graph::instructions`.
   - Update `skills/mod.rs::render_graph_export` and `skills/invocation.rs::SkillInvocation::read` (via private `StoredSkillInvocation` with `Resolved(Skill) | Reference { name, occurrence }`, applying `occurrence.action_style()` on recipe loads).
   - Remove implicit `.resolved()` calls from `config/definitions.rs::candidates` and `prompt/process.rs::prepare_prompt`; resolve `CapturedSkill` explicitly in `engine/config.rs::graph_steps` and `ops/run/admission.rs::validate_agents`.
   - Remove the empty-tag branch in `prompt/mod.rs::format_skill_tag` (and `format_prompt_with_skill_no_content`) and the `"vendor_skill"` branch in `prompt/attribution.rs`.
   - Update `loopflow-execution` unit tests and `tests/support/mod.rs`.
4. **Focused check:**
   - Run `cargo test -p loopflow-execution --lib` on `graph::`, `skills::`, `config::`, `prompt::`, `task_graph::`, `definition::`.

### Pass 2: CLI crate cutover, compatibility tests, and final verification

1. **Update `rust/loopflow` callers and tests:**
   - `bin/lf.rs`: simplify `execute_target` match (`Target::Skill` / `Target::Graph`) and resolve `reachable_skills` before `check_launch_agents`.
   - `lf/commands/graph.rs`: resolve `reachable_skills` before `check_launch_agents`, verify `run_skill` passes `skill.skill.resolved()?`, update unit tests to `CapturedSkill::named`.
   - `lf/navigation.rs`: drop unreachable `Target` arm, read `skill.content` directly without `unwrap_or_default()`, update `landing_tests` assertions (`CapturedSkill::resolved()` / arm inspection).
   - `adapter_tests.rs`, `tests/cli_discovery.rs` (update line 1081 to serialize `compile_graph(&graph, ...)` and assert via `step.skill.resolved()`), `tests/work/graph_tests.rs` (`StepTarget`).
2. **Add regression coverage:**
   - Assert builtin capture with step-level `action_style` serializes strictly as `{"name": ..., "occurrence": ...}` (no top-level `action_style`), and resolves with `action_style` applied.
   - Assert custom/frozen skill with step-level `action_style` also resolves with the step-level override.
   - Assert malformed JSON (`source` present without `content` or `source.body`) fails deserialization cleanly.
   - Assert exported native recipe with step-level `action_style` retains that `action_style` through `SkillInvocation::read`, for a builtin step and for a repository Skill step.
   - Assert a Flow whose bare step names a Skill file with malformed frontmatter still fails `load_graph` + `compile_graph` with that file's error, and a bare step naming no definition still fails at parse with `TargetNotFound`.
3. **Verification:**
   - Run the acceptance check commands above plus `cargo fmt --check`, `uv run python scripts/check_architecture.py`, and `uv run python scripts/check_repo_rules.py`.

## Review targets

Set by the plan review (no code yet); the built review checks each.

- `CapturedSkill` is one enum with a `Frozen(Box<Skill>)` arm; no `FrozenSkill` or `SkillBinding` type exists, and no field or method on `CapturedSkill` returns Skill text without `resolved()`.
- `CapturedSkill` is named only by stored-Graph types (`ConcreteSkill`, `ConcreteXor`, `ResolvedGraphItem`, `CapturedGraph` walkers). `skills/invocation.rs` and `render_graph_export` do not mention it; a recipe input for a repository Skill loads that Skill from the launch repository.
- `lf run <skill>` through `graph::load_graph` on a shortcut name (`operate` → `repo-operate`, with and without `.lf/skills/repo-operate.md`) captures the same source `resolve_definition` selects. `Target::into_graph` is gone.
- A bare step naming a missing definition fails at Flow parse; a bare step naming a malformed Skill file fails at compile with that file's error.
- `CapturedSkill` deserialization has no top-level `action_style` fold.

## Deferred findings

- **`SkillReference.values` beside `occurrence.values` (note).** An authored step holds its overrides twice once `retain_origin` attaches the occurrence. Kept: parse has no Flow name to build an `OccurrenceSettings`, and inline graphs never pass through `retain_origin`. Alternative for `ship-review`: give the parser the Flow name so `SkillReference` is `{ name, occurrence }` and the recipe `Reference` shape is the same type.
- **`action_style` as a non-catalog key in `occurrence.values` (challenge to recorded direction, not acted on).** `values` becomes catalog settings plus one Skill declaration read by a dedicated accessor. Every other reader filters by the catalog, so it holds today; a second non-catalog step declaration would be the moment to give step declarations their own typed field.
- **`Step` / `StepTarget` derive `Serialize`/`Deserialize` though no authored Step is persisted** (only `CapturedGraph` is). Drop the derives if nothing else needs them once the split compiles.
