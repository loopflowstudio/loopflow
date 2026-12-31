# Open questions & probe notes — b1d56c

Brief, quoted: "Expose resolved agent order (order, pinned) on Inspection with DTO fixture
and Swift mirror, and update Desktop's routing matrix (LiveWorkTransport.swift /
WorkRoutingMatrixView.swift) on the desktop flow to read it and write default_agent
preferences instead of agent pins."

## Decisions (headless defaults; reversible)

1. **Desktop does not create pins.** One **Save Preference** action; pins stay in `lf config`
   (`p`) and YAML files, and Desktop reports them (plain `Pinned` + sheet notice).
   Passed over: adding a secondary "Pin Exactly" button beside Save Preference.

2. **Desktop reads `AgentOrder` via `config.routes`, not `config.show`.** One `config.show`
   per Skill is ~31 KB × 67 Skills ≈ 2.1 MB vs one `config.routes` read (~10 KB). `Inspection`
   carries `agent_order` for `lf config show --json` / `config.show`, and `config.routes`
   serves the same `AgentOrder` (wrapped in `SkillRoute`) per Work. No Swift `Inspection`
   mirror is added because nothing in Swift reads `config.show`.
   Passed over: adding `work_id` to `config.show` and reading it per Skill.

3. **The deciding `source` rides on `SkillRoute::Resolved`, not on `AgentOrder`** (concept
   review). Desktop's "Set by" still names the deciding layer when a lower repo-file pin beats
   a higher Work preference. `AgentOrder` stays `(order, pinned)` as briefed: on `Inspection`
   a `source` would duplicate `settings.agent.candidates` and have no reader.
   Passed over: `source` inside `AgentOrder`; omitting it and keeping `winningLayer`.

4. **`MIN_REVISION` stays at 73 (revision 73 → 74).** Additive change; a revision-74 Desktop
   against a revision-73 server shows "Routing unavailable" with Retry.
   Passed over: bumping `MIN_REVISION` to 74 to refuse mixed-version connections.

5. **My Work scope resolves built-in Skills.** `config.routes` calls
   `SkillCatalog::discover(work.checkout.as_deref())`, so My Work (or a repo without a local
   checkout) shows built-in Skills rather than an empty table.

6. **One route table for `lf config` and Desktop** (concept review). `engine::config::routes`
   takes a `Destination`; `lf config`'s `Matrix::read` calls it and its private `Route` type
   goes. `lf config --json` `.routes.<skill>` changes from `{agent, source}` to a `SkillRoute`
   and the Source column uses `ConfigLayerSource` labels (`.lf/config.yaml`, Work titles)
   instead of `origin()` strings (`Shared project`). Nothing in Swift or scripts reads
   `config_matrix.json`'s routes.
   Passed over: leaving the terminal matrix on its own computation (kickoff's exclusion), which
   keeps a table that offers "Enter prefer / p pin" yet cannot show which one is in force.
   Open: on an unregistered checkout the deciding shared-file source may print `—`; pass 2
   checks and records what the row shows.

7. **`Config::agent_order` is renamed `agent_entries`**; the name goes to the method that
   returns the wire `AgentOrder`. Passed over: `ResolvedSettings::agent_order` beside it.

8. **No Skill-name validator in `config.prefer`.** A served client can already `config.set`
   any key; the existing `["skills", skill, "default_agent"]` destructure rejects dotted names.

## Probe results (verified during kickoff)

- **Candidate → `ConfigLayerSource` lookup (`settings.rs`):** Confirmed liftable out of
  `ResolvedSettings::explain`. Under a repo-file pin below a Work preference, `agent`
  candidates sit after `default_agent`, so `settings["agent"].selected()` returns the pin
  candidate (`RepoFile`). Under an outranking `agents` list, `config.default_agent` is
  cleared and the `agents` candidate gets `"selected"`. On unregistered checkouts
  (`config.show`), `Position::RepoGit(_, None)` / `Position::Work(_, None)` returns `None`,
  which fits required-nullable `AgentOrder.source`.
- **`SettingEdit::SkillPreference` (`engine/config.rs`):** Confirmed `stored_declaration`
  (`Destination::Work`, `PersonalGlobal`) clears `skills.<skill>.agent` in the same SQLite
  transaction, **but `file_declaration` (`PersonalRepository`, `PersonalWave`) does not**.
  Pass 2 will add pin clearing to `file_declaration` as well so `config.prefer` works
  uniformly across every editable `Destination`.
- **`Inspection.config`:** Confirmed via codebase search that only
  `rust/loopflow/src/lf/commands/config.rs::render` reads it. Safe to delete.
- **`ConfigExplain.winningLayer` (Swift):** Confirmed still used by
  `RepositorySettings.swift` and `RepositorySetup.swift` (and tested in
  `RepositoriesTests.swift`), so it moves to `RepositorySettings.swift` rather than being
  deleted; `RepositoriesTests.swift:424` and `ServerProtocolTests.swift:998` drop their
  stale `"agents.implement"` keys.
- **Desktop screenshots (`OffscreenSnapshotHarnessTests.swift`):** Confirmed only
  `routing-failure` exists today; Pass 4 will add expanded routing table and edit sheet
  scenes so Dark / Light / Terracotta PNGs can be inspected.

## Implementation decisions — pass 1

- Keep authored entries in launcher availability diagnostics and scope previews. Both read the old `agent_order()` too. Only resolved inspection and routing use the new `AgentOrder`.
- Preserve launch semantics for a bare `agent: claude` pin. It pins the harness, but the existing resolver can still return lower Claude models. Report the full order and `pinned: true` together. Desktop should still show `Pinned` per the plan.
- Pin the two contract fixtures with the Rust types so pass 3 can consume the same examples. Refresh the inspection response schema from the test binary before adding pass 2's operations.

## Implementation decisions — pass 2

- Return the table and ignored private file diagnostic together inside the engine. Only the table goes over config.routes. This keeps the CLI notice without loading the layers twice.
- Use Destination::Work for selected Work in the terminal matrix and its explanation. Both now use the same registered checkout and lineage as Desktop. The repository and global scopes keep their original destinations.
- config.routes is a one-shot answer with no subscription. Cache CLI Work labels by ID for the table and wrap long terminal detail lines at the screen width.
- In an isolated checkout a bare claude entry starts with claude. Set claude.model to fable in the served test for the explicit four-model example.

## Implementation decisions — pass 3

- Move the routing table, sheet, and their tests with the transport signature so Desktop compiles without a second API. Reserve pass 4 for the screenshot scenes, rendered review, and design checks.
- Refresh routes in the parent after a successful save. A refresh error belongs in Routing unavailable with Retry, so the sheet cannot invite a duplicate save.

## Implementation decisions — pass 4

- The record-run Task shows no usage, so the expanded table capture uses its parent Delivery. Delivery keeps the same repository pin and Studio preference and adds spend, a usage-only Skill and an unpriced row. The sheet stays on record-run. Keep Pinned in Then since it reads clearly beside the deciding source in all three themes.
- Locally limited the screenshot harness to the three routing scenes for the focused render. The committed harness keeps the full set of scenes.

## Compress

- Keep the launch API, wire shapes, terminal layout and Desktop presentation. Borrow authored entries until the actual launch choices are built. Keep inheritance checks on live transport so the fixture doesn't need to resolve settings like the server.
