# Open questions — b1d56c

Brief, quoted: "Expose resolved agent order (order, pinned) on Inspection with DTO fixture
and Swift mirror, and update Desktop's routing matrix (LiveWorkTransport.swift /
WorkRoutingMatrixView.swift) on the desktop flow to read it and write default_agent
preferences instead of agent pins."

1. **Does Desktop offer a pin at all?** Assumed no: one Save Preference action; pins stay
   a `lf config` (`p`) and file affair, and Desktop only reports them. Alternative: a quiet
   "Pin Exactly" beside Save Preference, matching the TUI's three actions.

2. **Desktop reads `AgentOrder` through `config.routes`, not through `Inspection`.** The
   brief names Inspection as what Desktop reads. Measured: one `config.show` per Skill is
   31 KB × 67 Skills ≈ 2.1 MB, against one small read. Assumed the brief wants the fact, not
   the envelope: Inspection carries `agent_order` for `lf config --json` / `config.show`,
   Desktop's table reads the same type per Work. This also means no Swift `Inspection`
   mirror (the Swift mirror is of `AgentOrder` and `SkillRoute`). Alternative if the
   envelope matters: add `work_id` to `config.show` and read it per Skill.

3. **`AgentOrder.source` goes beyond "(order, pinned)".** Added because "Set by" from
   `winningLayer` names the wrong layer once a lower pin beats a higher preference, and
   that error sits right beside the new `Pinned` word. Drop it and keep `winningLayer` if
   the smaller wire shape is preferred.

4. **`MIN_REVISION` stays at 73.** A revision-74 Desktop against a revision-73 `lf` shows
   "Routing unavailable" with Retry. Raise `MIN_REVISION` instead if mixed versions should
   refuse to connect.

5. **My Work scope.** `config.routes` resolves built-in Skills for a Work outside any
   repository, where Desktop shows no rows today. Assumed that is wanted.

Unverified in design (first things slice 1–2 must confirm): the candidate →
`ConfigLayerSource` lookup can be lifted out of `ResolvedSettings::explain` unchanged;
`SettingEdit::SkillPreference` clears the pin through `Destination::Work`
(`stored_declaration` reads as if it does); nothing but `render` reads `Inspection.config`.
