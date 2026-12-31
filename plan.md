# Resolved agent order on the wire; Desktop routing writes preferences

Single PR on the `desktop` flow. Follow-up to #2519 (LOO-834).

## Outcome & demo

**User-visible outcome**
- `lf config show --json` and served `config.show` carry `agent_order` (`order`, `pinned`) on every `Inspection`, computed once in `Config::agent_order` instead of in the CLI renderer.
- Loopflow Desktop's "Settings & Routing" table loads all catalog Skills for a Work in one `config.routes` read (down from 68 sequential reads) — the same `engine::config::routes` table `lf config` prints — and shows the first choice (`Agent`), the fallback list or plain `Pinned` (`Then`), and the actual deciding source (`Set by`).
- Saving from Desktop's routing edit sheet writes a `default_agent` preference via `config.prefer` and clears any same-scope `agent` pin in the same transaction instead of writing a fallback-disabling `agent` pin.

**Headless acceptance check (demo)**
```bash
# 1. Inspection exposes resolved agent_order matching CLI output
lf config show --skill implement --json | jq '.[0].agent_order'
# => {"order":["claude:fable","claude:opus","claude:sonnet","claude:haiku"],"pinned":false}

# 2. Served config.routes + config.prefer round-trip on a Work with an existing pin:
#    - Precondition: work has skill.implement.agent = "pi"
#    - config.routes { destination: {"kind":"work","work_id":"..."} } -> routes.implement = {"kind":"resolved","agent_order":{"order":["pi"],"pinned":true},"source":{"kind":"work_setting","work_id":"..."}}
#    - config.prefer { destination: {"kind":"work","work_id":"..."}, skill: "implement", agent: "codex" }
#    - lf config get skill.implement.agent --work <id>       => no skill.implement.agent
#    - lf config get skill.implement.default_agent --work <id> => codex
#    - config.routes { destination } -> routes.implement = {"kind":"resolved","agent_order":{"order":["codex",...],"pinned":false},"source":{"kind":"work_setting","work_id":"..."}}

# 3. The terminal matrix prints the same table
lf config --work <id> --json | jq '.routes.implement'
# => identical to the config.routes value above
```

**Interactive Desktop check**
Open a Task in Loopflow Desktop → expand **Settings & Routing** → `implement` displays `claude:fable` in **Agent** and `claude:opus, claude:sonnet, claude:haiku` in **Then**. Click **Edit…** → enter `codex` → **Save Preference** → row updates to `codex` / `claude:fable, …` and `lf config get skill.implement.agent --work <id>` prints `no skill.implement.agent`.

## Noun inventory

| Noun | Status | Rationale / distinct behavior |
|---|---|---|
| `AgentOrder` (`loopflow-model::contract`, Swift mirror) | **survives** | Wire value carrying launch `order: Vec<String>` and `pinned: bool` — a fact of one resolved `Config`. Shared by `Inspection` (`config.show`) and `SkillRoute` (`config.routes`, `lf config --json`). No `source`: `Inspection.settings.agent.candidates` already names the deciding candidate, and nothing would read a second copy there. |
| `SkillRoute` (`loopflow-model::contract`, Swift mirror) | **survives** | Tagged enum (`resolved { agent_order, source }`, `unselected`, `invalid { error }`); `source: Option<ConfigLayerSource>` is the deciding layer, a fact of the destination's lineage rather than of the order. Also distinguishing ambiguous/absent installs from broken per-Skill config inside a bulk `config.routes` map. |
| `Inspection.agent_order` | **survives** | Required-nullable `Option<AgentOrder>` on `Inspection` (`null` = unselected; invalid config fails the read as today). |
| `Inspection.config` | **deleted** | `#[serde(skip)]` field read solely by `lf config` `render`; replaced by `Inspection.agent_order`. |
| `Config::agent_order` | **survives** (new meaning) | Sole computation of `AgentOrder` from `Config::resolve_agents()` and `self.agent.is_some()`. Lives on `Config` because both inputs do. |
| `Config::agent_order` (today: authored entries before the model ladder) | **renamed** `agent_entries` | Two `agent_order`s one field access apart with different meanings is the overloaded name this plan would otherwise add. Called only by `resolve_agents` and tests in `config.rs` / `settings.rs`. |
| `ResolvedSettings::agent_source` | **survives** | `settings["agent"].selected()` through `candidate_layer_source` (extracted from `explain`); read only by `engine::config::routes`. |
| `engine::config::routes(&Destination)` / `config.routes { destination }` | **survives** | The one route table: `BTreeMap<String, SkillRoute>` for every catalog Skill at a `Destination` — the same "where" `config.explain`, `config.set` and `config.prefer` take. Desktop sends `{kind: work}`; `lf config` sends its scope's destination. Replaces `skill.ls` + N× `config.explain` (68 reads → 1) and avoiding N× `config.show` (~2.1 MB for 67 Skills). |
| `config.prefer` (served write) | **survives** | Serves `SettingEdit::SkillPreference` (`{ destination, skill, agent }`), atomically setting/clearing `skills.<skill>.default_agent` and clearing `skills.<skill>.agent` with Rust-side validation and YAML quoting. |
| `ConfigExplain` & `config.explain` | **survives** | Continues to serve general setting provenance (`RepositorySettings`) and the per-layer breakdown (`WorkRoutingLayers`) inside the routing edit sheet. |
| `ConfigExplain.winningLayer` (Swift) | **survives** (moved) | Still read by `RepositorySettings` and `RepositorySetup` for general settings (`agent`, `machine.tasks`). Moved out of `WorkRoutingMatrixView.swift` into `RepositorySettings.swift`; removed from routing table rows where it misattributes pins under preferences. |
| `matrix::Route { agent, source, error }` and the resolve loop in `Matrix::read` (`rust/loopflow/src/lf/commands/config/matrix.rs`) | **deleted** | A second route table in the CLI crate: first choice only, no pin/preference, `origin()` strings for source. `Matrix.routes` becomes `BTreeMap<String, SkillRoute>` from `engine::config::routes`; `config_matrix.json` is regenerated. |
| `agents.<skill>` pseudo-key (`configurationKey`, `workSkillName`, `workAgent` array branch) | **deleted** | Desktop-only translation layer that turned skill rows into `skill.<name>.agent` pin writes. Replaced by plain Skill names from `config.routes` + `config.prefer` / `setting("skill.<name>.agent", in:)`. |
| Swift `Inspection` mirror | **deleted** (not created) | Nothing in Swift reads `config.show`; Desktop consumes `AgentOrder` and `SkillRoute` via `config.routes`. |
| `WorkFixtureTransport` synthesized `agents.*` explains | **deleted** | Replaced by `SkillRoute` fixture state + `preferAgent` mutation in `WorkFixtureTransport`. |

**Migration-only pieces:** None. Existing Desktop-written `skill.<name>.agent` pins remain valid pins and now render `Pinned`; re-saving from Desktop replaces the same-scope pin with a `default_agent` preference. No SQLite schema change, no migration, no upgrade doc.

## Source of truth & affected surfaces

**Canonical computation**
- `Config::agent_order(&self) -> Result<Option<AgentOrder>, LoadError>` in `rust/loopflow-execution/src/config.rs` (the existing authored-entries method of that name becomes `agent_entries`):
  - Calls `self.resolve_agents()`:
    - `Err(LoadError::AgentSelection)` → `Ok(None)` (unselected / ambiguous install).
    - Other `Err(e)` (e.g. `InvalidAgent`, `InvalidSetting`) → `Err(e)`.
    - `Ok((first, rest))` → `order` is `[first, rest...]` formatted via `Agent::to_string()` (never empty); `pinned = self.agent.is_some()`.
- `ResolvedSettings::agent_source(&self) -> Option<ConfigLayerSource>` in `config/settings.rs`: `self.settings.get("agent").and_then(EffectiveSetting::selected)` passed through `candidate_layer_source(&self, candidate: &SettingCandidate)`, extracted from `ResolvedSettings::explain`.
  - **Probe confirmed:** `settings["agent"].candidates` appends `agents`, then `default_agent`, then `agent`. A repo-file `agent` pin under a Work `default_agent` preference receives `reason == "selected"` while `default_agent` receives `"fallback: an applicable agent choice wins"`, so `selected()` names the deciding pin layer (`RepoFile`). An outranking `agents` list clears `config.default_agent` and receives `"selected"`. On an unregistered checkout, `Position::RepoGit(_, None)` / `Position::Work(_, None)` yields `None`.
- `engine::config::routes(destination: &Destination) -> Result<BTreeMap<String, SkillRoute>>` positions exactly as `explain_with_context` does (`Destination::Work` → `SelectedWork` + `resolved_with_work_settings`; otherwise `destination.repository()` + `resolved(repo, destination.wave())`), then per catalog Skill pairs `config.agent_order()` with `agent_source()`. `lf config`'s `Matrix::read` and served `config.routes` both call it; neither resolves agents itself.

**Wire contract (`loopflow-model::contract::system` & `swift/Loopflow/Models/Contract/SystemContract.swift`)**
```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentOrder {
    pub order: Vec<String>,
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum SkillRoute {
    Resolved {
        agent_order: AgentOrder,
        #[serde(deserialize_with = "Option::deserialize")]
        source: Option<ConfigLayerSource>,
    },
    Unselected,
    Invalid { error: String },
}
```
- Wire `REVISION`: `73 → 74` in `rust/loopflow-execution/src/machine/wire.rs` and `swift/Loopflow/Services/ServerProtocol.swift`. `MIN_REVISION` stays `73` (additive; revision-74 Desktop against revision-73 `lf` displays the existing "Routing unavailable" callout with **Retry**).
- Regenerate `tests/fixtures/dto/server_schema.json` via `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json`.
- New DTO fixtures:
  - `tests/fixtures/dto/contract_agent_order.json`
  - `tests/fixtures/dto/contract_config_routes.json` (covering `resolved` preferred, `resolved` pinned, `resolved` with `source: null`, `unselected`, and `invalid`)
  - `tests/fixtures/dto/config_matrix.json` regenerated: `routes.<skill>` is a `SkillRoute`.
  - Server request fixtures `rust/loopflow-execution/tests/fixtures/dto/server/config_routes.json` and `config_prefer.json`, wired into `schema.rs` and `ServerProtocolTests.swift`.

**Consumers & absent/error states**
1. **`lf config show` & served `config.show`** (`rust/loopflow-execution/src/engine/config.rs`, `rust/loopflow/src/lf/commands/config.rs`):
   - `Inspection` carries `pub agent_order: Option<AgentOrder>`.
   - `agent_order: None` renders `"Not selected"` + `LoadError::AgentSelection` hint; `Some(order)` renders `<order joined by ", then "> (pinned|preferred)`. Resolution errors fail the read as before.
2. **`engine::config::routes`, served as `config.routes { destination }` and printed by `lf config`** (`engine/config.rs`, `read.rs`, `server/catalog.rs`, `commands/config/matrix.rs`):
   - For `Destination::Work`, loads `SelectedWork::load(Path::new("/"), work_id.as_str(), false)?` and discovers the catalog via `SkillCatalog::discover(work.checkout.as_deref())?` (built-in Skills when `checkout` is `None`, e.g. My Work or a repo without a local checkout). Other destinations use `destination.repository()`. Base layers and `outside` are resolved once, then `settings::resolve_with` per Skill.
   - A missing Work fails the read; per-Skill resolution failures return `SkillRoute::Invalid { error }` without failing other rows; ambiguous/absent harness returns `SkillRoute::Unselected`.
   - `lf config` (`Matrix::read`): `routes: engine::config::routes(&scope.destination(repo))?`. The table's **Agent** cell is `order[0]`, with ` (pinned)` appended when pinned; **Source** labels `source` with the `ConfigLayerSource` labels `render_explanation` already uses (lift that match into one function), `—` when `None`. `Invalid skill` / `Not selected` / `Not in catalog` cells stay. The `x` detail leads with the full order (`a, then b (preferred)`), the same string `lf config show` prints — one formatter in `commands/config.rs`.
   - **Check during pass 2:** on an unregistered checkout whose shared `.lf/config.yaml` sets the agent, today's table says `Shared project` and `source` is `None`. If that Source cell goes blank, record it under `## Deferred findings` with what the row shows; do not add a second source vocabulary to `SkillRoute` to cover it.
3. **Served `config.prefer { destination, skill, agent }`** (`engine::config::prefer`, `write.rs`, `server/catalog.rs`), returning the `default_agent` `Declaration` like `config.set`:
   - `agent: Option<String>` (required-nullable). `Some(agent)` sets `skills.<skill>.default_agent` and clears `skills.<skill>.agent`; `None` clears both.
   - **Probe finding:** `stored_declaration` (`Destination::Work`, `PersonalGlobal`) already clears `skills.<skill>.agent` on `SettingEdit::SkillPreference`, whereas `file_declaration` (`PersonalRepository`, `PersonalWave`) does not. Update `file_declaration` to clear the sibling pin in the same `files::update`, reusing `stored_declaration`'s `["skills", skill, "default_agent"]` destructure, so `SkillPreference` means one thing at every editable `Destination`.
   - `Destination::SharedRepository` rejects with `.lf/config.yaml is read-only to lf; edit the file in Git`.
4. **Loopflow Desktop** (`WorkTransport.swift`, `LiveWorkTransport.swift`, `RegistryQuery.swift`, `ServerProtocol.swift`, `WorkRoutingMatrixView.swift`):
   - `WorkTransport`:
     - `func routing(for work: WorkId) async throws -> [String: SkillRoute]` (one `config.routes` read with the `work` destination)
     - `func preferAgent(_ agent: String?, for skill: String, in work: WorkId) async throws` (`config.prefer` with `work` destination)
   - `WorkRoutingTable`: columns `Skill · Agent · Then · Set by · Turns · Tokens · Spend · Share · Fallbacks · Edit…`
     - `resolved(agentOrder:source:)`: **Agent** = `agentOrder.order[0]` (`mono`), **Then** = `Pinned` when `agentOrder.pinned` else `agentOrder.order.dropFirst().joined(separator: ", ")` (blank when single non-pinned agent), **Set by** = `source.map(routingSource) ?? ""`.
     - `unselected`: **Agent** = `"Not selected"`, **Then** & **Set by** blank.
     - `invalid(error:)`: **Agent** = `"Invalid"`, **Then** = `error`, **Set by** blank.
     - Usage-only Skill absent from `routes`: blank routing cells and no **Edit…** button.
   - `WorkRoutingEditSheet`:
     - Loads layer breakdown on open with `setting("skill.<skill>.agent", in: scope)` (if that read fails, show error inside sheet without blocking the outcome sentence from `SkillRoute`).
     - Outcome sentence under `"Route <skill>"`:
       - Pinned: `"Pinned to <first> by <source>."` (or `"Pinned to <first>."` if `source == nil`).
       - Preferred with fallbacks: `"Runs <first>, then <rest joined by ", then ">."`
       - Preferred single: `"Runs <first>."`
     - Pin warning before saving:
       - Pinned at this scope (`source == .workSetting(workId: scope)` or `source == .personalRoot && work(scope)?.kind == .personalRoot`): `"Saving replaces the pin here with a preference."`
       - Pinned elsewhere (including `.localWorkSetting(workId: scope)`, `.repoFile`, ancestor Work, `.invocation`): `"A preference here waits behind that pin."`
     - Input placeholder `"Preferred agent (for example codex:sol)"`; actions `Inherit · Cancel · Save Preference`.
     - On save: calls `preferAgent(agent, for: skill, in: scope)`, re-reads `routing(for: scope)`, dismisses.

**Sibling harnesses & launch modes trace**
- **Harnesses (`HarnessKind::ALL`):** `Config::resolve_agents()` queries `harness.model_rungs()`. Claude expands `fable → opus → sonnet → haiku` on bare `claude` or implicit ladder (`agent == None && agents.is_empty()`); Codex, Gemini, OpenCode, and Pi have empty `model_rungs()` and produce exact entries. `AgentOrder` carries no harness-specific fields.
- **Chat vs Work/Flow launches:** Both resolve through `ResolvedSettings` → `Config::resolve_agents()`. `config.show` inspects one checkout target (general, skill, or flow step); `config.routes` and `lf config` inspect all catalog Skills at a `Destination`. No launch path diverges from `Config::agent_order`.

## Boundaries & security

- **Latency / scale:** Opening Desktop's routing matrix drops from 68 sequential server round-trips (~70 KB) to 1 `config.routes` read (~10 KB for 67 Skills). Computing `FileLayers` and `Outside` once per `config.routes` avoids 67 redundant SQLite/YAML/PATH probes.
- **Input validation & YAML safety:**
  - `engine::config::prefer` adds no Skill-name validator. Any served client can already `config.set` any key, so a character filter guards nothing; a name containing `.` fails the `["skills", skill, "default_agent"]` destructure that `stored_declaration` and (after this change) `file_declaration` share, with `expected a Skill preference`.
  - `engine::config::prefer` quotes `agent` in Rust (`serde_json::to_string(agent)`) before passing to `SettingEdit::SkillPreference`, so Swift passes plain strings and YAML metacharacters (`:`, `#`, `true`, `null`) cannot alter structure or types; `validate_value` still rejects unknown harnesses.
  - Read-only `.lf/config.yaml` enforcement is verified for `config.prefer` on `Destination::SharedRepository` in `config_tests.rs`.
- **Recovery / mixed versions:** `MIN_REVISION` stays 73; against a revision-73 server, `config.routes` returns an unknown-operation error surfaced cleanly by `InlineCallout("Routing unavailable", …)` with Retry.
- **Security review:** Not required (`lf security-review` not needed — no auth, secrets, credential forwarding, outbound network, or release publishing changes).

## What goes

**Deleted in this PR**
- `rust/loopflow-execution/src/engine/config.rs`: `Inspection.config` field.
- `rust/loopflow/src/lf/commands/config.rs`: inline `item.config.resolve_agents()` / `item.config.agent.is_some()` computation in `render`.
- `rust/loopflow/src/lf/commands/config/matrix.rs`: `struct Route` and the per-Skill `settings::resolve` loop in `Matrix::read`.
- `swift/LoopflowMac/Work/LiveWorkTransport.swift`: `configurationKey(_:)` mapping `agents.<skill> → skill.<skill>.agent`, and the `workDetail` + `repositoryPath` + `skillLs` + N× `setting` loop in `routing(for:)`.
- `swift/LoopflowMac/Work/WorkRoutingMatrixView.swift`: `workSkillName(_:)`, `workAgent(_:)` array branch, and `ConfigExplain.winningLayer` extension (moved to `RepositorySettings.swift`).
- `swift/LoopflowTests/WorkFixtureTransport.swift`: `agents.*` special-casing in `routing(for:)` and `setting(_:in:)`.
- `swift/LoopflowTests/RepositoriesTests.swift` & `ServerProtocolTests.swift`: stale `"agents.implement"` test keys updated to `"skill.implement.agent"`.

**Exclusions (not in this PR)**
- Annotating each `ConfigExplain` layer with pin/preference/list kind.
- Offering a "Pin Exactly" button in Desktop (pins stay in `lf config` and YAML files).

## Visual Intent

- **Chrome budget.** Zero chrome added. The matrix stays inside the existing "Settings & Routing" disclosure in Work detail; one table column (**Then**) is added, with no new header, toolbar, pill, or badge. Existing `WindowHeader` and `PaneHeader` budgets are untouched.
- **Hierarchy.** Skill name (`Typography.textStrong`) leads each row; **Agent** keeps `Typography.mono`; **Then** and **Set by** recede in `Typography.meta` / `palette.textSecondary`. `Pinned` is plain secondary text in the **Then** column — no `Capsule()`, color tint, or icon. Inside the sheet, `"Route <skill>"` (`Typography.lede`) leads, followed by the one-sentence outcome, any pin note, the layer grid, `InputField`, and footer buttons.
- **Surfaces and themes.** Reuses `Grid`, `LoopflowButtonStyle` (`.accent` solely on **Save Preference**), `InputField`, `InlineCallout`, and existing sheet padding (`Spacing.xl`). No new `LoopflowDesign` primitives, no green accents, no theme-specific branches; works across all 24 bundled themes.
- **Visual verification.** Add Desktop snapshot scenes to `OffscreenSnapshotHarnessTests.swift` for (1) the expanded **Settings & Routing** table showing preferred order, `Pinned`, and unselected rows, and (2) the **Route** edit sheet showing the outcome sentence, pin note, and layers (alongside the existing `routing-failure` scene). Render with `uv run python scripts/loopflow-dev.py screenshots` and inspect every generated PNG across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Passes

1. **Core Rust model & `Inspection.agent_order` (riskiest first)**
   - Add `AgentOrder` and `SkillRoute` to `rust/loopflow-model/src/contract/system.rs` and re-export in `contract/mod.rs`.
   - Rename `Config::agent_order` → `agent_entries`; add `Config::agent_order() -> Result<Option<AgentOrder>, LoadError>` in `config.rs`. Extract `candidate_layer_source` from `ResolvedSettings::explain` and add `ResolvedSettings::agent_source` in `config/settings.rs`.
   - Add `agent_order: Option<AgentOrder>` to `Inspection`, remove `Inspection.config`, and update `lf config` `render` to read `item.agent_order`.
   - Unit tests: repo-file pin under Work preference (`pinned: true`, `agent_source() == RepoFile`), outranking `agents` list, implicit Claude ladder (`pinned: false`), unselected (`Ok(None)`), invalid agent (`Err`), and `lf config show --json` matching printed output.
2. **Served `config.routes` & `config.prefer`, wire revision 74, schema**
   - Implement `engine::config::routes(&Destination)` (layers and `Outside` resolved once across Skills) and `engine::config::prefer(destination, skill, agent)` (Rust YAML quoting, and `file_declaration` pin-clearing on `SettingEdit::SkillPreference`).
   - Point `Matrix::read` at `engine::config::routes`, delete `matrix::Route`, share the order formatter and `ConfigLayerSource` labels with `commands/config.rs`, regenerate `config_matrix.json`, and update `config_matrix_joins_scoped_rollups_and_edits_the_same_route_in_a_terminal`.
   - Register `Read::ConfigRoutes` (`config.routes`) and `Write::ConfigPrefer` (`config.prefer`) in `read.rs`, `write.rs`, and `server/catalog.rs`.
   - Bump `REVISION` 73 → 74 in `wire.rs`; add contract fixtures (`contract_agent_order.json`, `contract_config_routes.json`) and server request fixtures (`config_routes.json`, `config_prefer.json`); regenerate `tests/fixtures/dto/server_schema.json`.
   - Integration tests in `served_reads.rs` and `config_tests.rs` (including Work pin replacement, a `PersonalRepository` pin replacement through `file_declaration`, My Work without checkout, read-only `.lf/config.yaml` rejection, and `lf config --work <id> --json` `.routes` equal to served `config.routes` for the same Work).
3. **Swift contract mirrors, fixtures, and transports**
   - Mirror `AgentOrder` and `SkillRoute` in `SystemContract.swift` (strict decoding, zero defaults, required-nullable `source` on `resolved`).
   - Bump `ServerProtocol.revision` 73 → 74; add `.configRoutes` to `ServedRead` (`RegistryQuery.swift`) and `.configPrefer` to `ConfigOperation` (`ServerProtocol.swift`).
   - Update `WorkTransport`, `LiveWorkTransport` (delete `agents.*` mapping and N-read loop), and `WorkFixtureTransport`.
   - Add round-trip & key-stripping tests in `ContractFixtureTests.swift`, request-encoding tests in `ServerProtocolTests.swift`, and live transport coverage in `LiveWorkTransportTests.swift`.
4. **Desktop routing table, edit sheet, tests & screenshots**
   - Move `ConfigExplain.winningLayer` to `RepositorySettings.swift`; update `RepositoriesTests.swift` away from `agents.implement`.
   - Update `WorkRoutingMatrixView.swift`: **Then** column, `AgentOrder.source` for **Set by**, `WorkRoutingEditSheet` outcome sentence / pin notices / `"Preferred agent …"` / **Save Preference** calling `preferAgent` + refreshing `routes`.
   - Rewrite `WorkDesktopTests.routingUsesPositionalProvenanceAndRendersProducerSpend` around `SkillRoute` + `preferAgent`.
   - Add expanded routing table & edit sheet snapshot scenes to `OffscreenSnapshotHarnessTests.swift`, run `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'`, render and visually inspect Dark / Light / Terracotta screenshots.

## Verify

```bash
cargo test -p loopflow-model --lib contract::
cargo test -p loopflow-execution --lib config::settings::
cargo test -p loopflow --test integration config_tests::
cargo test -p loopflow --test integration served_reads::
swift test --disable-sandbox --package-path swift --filter 'ContractFixtureTests|ServerProtocolTests|WorkDesktopTests|RepositoriesTests'
scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'
uv run python scripts/loopflow-dev.py screenshots
```

## User docs

Updated in place for this change:
- `docs/config.md` (`lf config` matrix table/source labels/JSON `SkillRoute` shape, `x` explain launch order, and `lf config show --json` `agent_order`)
- `docs/server.md` (protocol revision 74 with `x-min-revision: 73`, `config.*` summary, and `config.routes` / `config.prefer` request & response reference)
- `docs/surfaces.md` (Desktop **Brief → Settings & Routing** columns, `Pinned` / fallback display, and **Save Preference** / pin-warning edit sheet behavior)

## Deferred findings

For `ship-review`; none blocks the outcome.

- **Pin-here predicate lives in Swift.** The sheet decides "Saving replaces the pin here" from `source == .workSetting(scope)` (plus the My Work case) — knowledge of which store `config.prefer` clears. `lf config`'s `p`/Enter prompt has no such notice. If the terminal grows one, the predicate moves to Rust (a `replaces_pin` fact on the route for a destination) rather than being written twice. Cost: one wire field + fixture.
- **`Then` holds two kinds of thing.** A fallback list, or the word `Pinned`. Reads acceptably in screenshots or it doesn't; if `claude:fable · Pinned` reads as "then Pinned", put `Pinned` in **Set by** (`Pinned · .lf/config.yaml`) and leave **Then** blank. Judge on the rendered PNGs.
- **`lf config` reads and writes the repository scope in different stores.** `Scope::destination` (used for `x` explain and now `routes`) is `PersonalRepository` (a file); `Scope::edit` writes the repository Work's synced settings via `work_declaration(repo, None, …)`. Existing behavior, untouched here; both resolve into the same launch, so the table stays right. Separate outcome if it ever misreports.
- **`ConfigExplain` layers still merge pin, preference and list into one value per layer.** The sheet's layer grid cannot say which layer holds the pin; the outcome sentence above it carries that. Annotating layers stays excluded.
- **Unregistered-checkout Source** — see the pass 2 check under consumer 2.
