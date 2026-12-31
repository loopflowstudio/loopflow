# Resolved agent order on the wire; Desktop routing writes preferences

Indivisible change, one PR, on the `desktop` flow. Follow-up to #2519.

## Problem (observed at b35b777628)

- `lf config` prints the launch order with `(pinned)`/`(preferred)`, but computes it in
  `render` from `Inspection.config`, a `#[serde(skip)]` field. `lf config show --json` and
  `config.show` carry no order.
- Desktop's "Settings & Routing" table shows one agent per Skill and its Edit sheet writes
  `skill.<name>.agent` — a pin. Since #2519 a pin has no fallback, so every route saved
  from Desktop opts that Skill out of Fable → Opus.
- "Set by" comes from `ConfigExplain.winningLayer` (first set layer). Explain merges
  `agents`, `default_agent` and `agent` per layer, and a pin anywhere beats a preference
  above it (`settings.rs` test near line 1730), so "Set by" names the wrong layer when a
  repo-file pin sits under a Work preference.
- Opening the table costs `skill.ls` + one `config.explain` per Skill, sequentially:
  68 served reads here (67 Skills, ~1 KB each).

## What a person sees

Table: `Skill · Agent · Then · Set by · Turns · Tokens · Spend · Share · Fallbacks · Edit…`

- **Agent** is the first choice. **Then** lists the rest (`claude:opus, claude:sonnet,
  claude:haiku`), or the plain word `Pinned` when one exact choice is in force.
- **Set by** names the source that decided the first choice.
- Edit sheet "Route implement": one sentence of outcome ("Runs claude:fable, then
  claude:opus, then claude:sonnet." / "Pinned to pi by .lf/config.yaml."), the layer list,
  a field "Preferred agent (for example codex:sol)", and `Inherit · Cancel · Save Preference`.
- Save Preference puts the agent first at this Work and keeps the rest of the order
  behind it; a pin at the same Work is removed in the same edit. Inherit removes both.
- Pinned by another source: the sheet says "A preference here waits behind that pin."
  before saving. Pinned here: "Saving replaces the pin here with a preference."
- Desktop does not create pins (open question 1).

## Data structures

`loopflow-model::contract` (beside `ConfigExplain`), strict Swift mirrors in `SystemContract.swift`:

```rust
/// What a launch tries, first to last, after model ladders.
pub struct AgentOrder {
    pub order: Vec<String>,                 // harness[:model], never empty
    pub pinned: bool,                       // an `agent` choice is in force
    pub source: Option<ConfigLayerSource>,  // required-nullable; null = no declaration chose it
}

#[serde(tag = "kind", rename_all = "snake_case")] #[non_exhaustive]
pub enum SkillRoute {
    Resolved { agent_order: AgentOrder },
    Unselected,                             // nothing chosen, install ambiguous
    Invalid { error: String },              // this Skill's settings do not resolve
}
```

`Inspection` gains `agent_order: Option<AgentOrder>` (required-nullable; null is
"Not selected", resolution errors fail the read as they do today) and loses `config`.

## Key functions

- `ResolvedSettings::agent_order(&self) -> Result<Option<AgentOrder>, LoadError>` — the only
  place order, pinned and source are computed. `order` from `config.resolve_agents()`,
  `pinned` from `config.agent.is_some()`, `source` from the `selected` candidate of
  `settings["agent"]` through the candidate → `Position::layer_source()` lookup now inline
  in `explain` (extract it; both use it).
- `engine::config::routes(work: &WorkId) -> Result<BTreeMap<String, SkillRoute>>` — every
  catalog Skill at one Work, resolved through `SelectedWork` +
  `resolved_with_work_settings`, the path `config.explain` uses at `Destination::Work`,
  so a row and its sheet cannot disagree. Served as read `config.routes { work_id }`.
- Write `config.prefer { destination, skill, agent }` (`agent` required-nullable) →
  `SettingEdit::SkillPreference` on `skill.<skill>.default_agent`; returns `Declaration`.
  This is the matrix TUI's Enter/`u` edit, served. Rust quotes the agent; no YAML from Swift.
- `lf config` `render` reads `item.agent_order`; printed text unchanged.
- Swift `WorkTransport`: `routing(for:) -> [String: SkillRoute]` (one read) and
  `preferAgent(_ agent: String?, for skill: String, in work: WorkId)`; the sheet reads
  layers with the existing `setting("skill.<name>.agent", in:)` when it opens. After a
  save: `config.prefer`, re-read `config.routes`, dismiss.

## Constraints

- Wire `REVISION` 73 → 74 in `wire.rs` and `ServerProtocol.swift`; `MIN_REVISION` stays
  (additive). Regenerate `server_schema.json`.
- Fixtures: `tests/fixtures/dto/contract_agent_order.json` and
  `contract_config_routes.json` (all three `SkillRoute` kinds, one pinned), round-tripped
  and key-stripped in Rust and Swift. No Swift `Inspection` mirror: nothing in Swift
  would read it (see measurement).
- `lf config set skill.x.default_agent` keeps its meaning; only `config.prefer` clears a pin.
- Existing Desktop-written pins stay pins and now read `Pinned`; re-saving converts one.
  No migration, no upgrade step.

## Delete — do not maintain

- `Inspection.config` and the order/strength computation in `render`.
- Swift: the `agents.<skill>` pseudo-key (`configurationKey` mapping, `workSkillName`),
  `workAgent`'s array branch, `ConfigExplain.winningLayer` (wrong under pins; keep only
  if `RepositorySettings` still reads it), the `skill.ls` + N-explain loop in
  `LiveWorkTransport.routing`.
- `WorkFixtureTransport`'s synthesized `agents.*` explains and their `routeChanges`;
  rewrite `routingUsesPositionalProvenanceAndRendersProducerSpend` around `SkillRoute`.
- Survives: `setSetting`/`setting` for general keys (`RepositorySettings`),
  `WorkRoutingLayers`, the usage half of the table.

## Measurement

Table open: 68 sequential served reads (~70 KB) → 1 read. Rejected: one `config.show` per
Skill — 31,391 bytes each here (49 settings with candidates), ~2.1 MB for 67 Skills.

## Verify

```bash
cargo test -p loopflow-model --lib contract::
cargo test -p loopflow-execution --lib config::settings::
cargo test -p loopflow --test integration config_tests::
cargo test -p loopflow --test integration served_reads::
swift test --disable-sandbox --package-path swift --filter ContractFixtureTests
swift test --disable-sandbox --package-path swift --filter WorkDesktopTests
```

Expected new coverage: a repo-file pin under a Work preference yields
`pinned: true, source: repo_file`; `config.prefer` at a Work holding a pin leaves
`default_agent` set and no `agent` in that Work's settings, and `config.routes` then
starts with the preference and `pinned: false`; `lf config show --json` carries
`agent_order` equal to the printed order.

Demo: open a Task in Loopflow Desktop → Settings & Routing → `implement` reads
`claude:fable` / `claude:opus, claude:sonnet, claude:haiku`. Edit… → `codex` → Save
Preference → `codex` / `claude:fable, …`. `lf config get skill.implement.agent --work <id>`
prints `no skill.implement.agent`.

## Slices (riskiest first)

1. `AgentOrder` + `ResolvedSettings::agent_order` with the deciding source; `Inspection`
   field; `render` reads it; drop `Inspection.config`.
2. `config.routes` and `config.prefer`, served tests, revision, schema.
3. Swift mirrors, fixtures, live and fixture transports.
4. Table and sheet; screenshots.

## Visual Intent

- **Chrome budget.** None added. The table stays inside the existing "Settings & Routing"
  disclosure in Work detail; one column ("Then") is added, no header, toolbar or badge.
- **Hierarchy.** Skill name (`textStrong`) leads; Agent keeps its current mono token;
  Then and Set by recede in `meta`/`textSecondary`. `Pinned` is a plain word in the Then
  column — no capsule, color or icon. The sheet's outcome sentence sits under the title,
  above the layers.
- **Surfaces and themes.** Reuses `Grid`, `LoopflowButtonStyle` (`.accent` only on Save
  Preference), `InputField`, `InlineCallout`, the existing sheet padding. No new
  primitive, no green, nothing theme-specific.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots` with the
  disclosure expanded and the sheet open (add the scene if the catalog lacks one);
  inspect each PNG in Loopflow Dark, Loopflow Light and Terracotta before publishing.

## Follow-ups (not in this PR)

- Fold the matrix TUI's `Route { agent, source }` into `SkillRoute` and show the order in
  `lf config` matrix rows (changes `config_matrix.json`).
- Mark each explain layer as pin, preference or list so the sheet's layer list shows why
  a lower pin wins.
