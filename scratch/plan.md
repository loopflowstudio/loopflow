# LOO-1218: Stop sync-skills from re-exporting provider-managed and third-party skills

## User-visible outcome

`lf self sync-skills` (and `lf install --sync-skills`) exports only Loopflow-owned skills (`.lf/skills` and builtins) and Graphs into each harness's skill directory (`~/.claude/skills`, `~/.agents/skills`, or their `--repo` equivalents). Provider-managed subtrees (`~/.claude/skills/synced/<org>_<user>/*` and hidden directories like `~/.codex/skills/.system/*`) are neither discovered by `SkillCatalog` nor exported by `sync_skills`, and third-party skills installed in one harness's directory are no longer copied into other harnesses' directories.

Running `lf self sync-skills --yes` (default pruning enabled) removes all previously exported `loopflow: true` copies of those skills — both flat hashed exports (`artifact-emulator-8a32770f`, `system-openai-docs`, etc.) and any legacy nested exports (`synced/<acct>/<skill>`, `.system/<skill>`) — plus stale cross-exported third-party copies (`workos`, `gmail-triage`, `rams`, etc.), while leaving every original third-party and provider-managed file untouched. `lf list skill` stops showing the 34 provider-managed entries (`synced/*` and `.system/*`).

## Why this happened (history)

Before LOO-420 (`cefcbea788`), `sync_skills` exported only builtins, `~/.lf/skills`, and `~/.claude/commands`. LOO-420 unified discovery into `SkillCatalog` across all six roots (`.lf/skills`, `.claude/skills`, `.claude/commands`, `.agents/skills`, `.codex/skills`, `.codex/prompts`) so `lf <skill>` could invoke native Claude/Codex skills on either harness, and rewired `sync_skills` to iterate `catalog.entries()`. When PR #1591 (`036008ec26`) hit Pi's 64-character skill name limit on Claude Desktop's `~/.claude/skills/synced/<uuid>_<uuid>/*` paths, it added hash-shortening (`export_name` + `portable_exports_shorten_synced_names_and_preserve_resources`) instead of excluding those directories.

Read-only audit of this Machine's home directories shows the concrete fallout:
- `~/.claude/skills/synced/` has two `<org>_<user>` buckets × 14 cloud-only Cowork skills = **28 duplicated skills** exported into both `~/.claude/skills/` and `~/.agents/skills/` (56 generated files).
- `~/.codex/skills/.system/` has **6 Codex system skills** (`create-statusline`, `imagegen`, `openai-docs`, `review-agent`, `skill-creator`, `skill-installer`) exported as `system-*` into both directories (12 generated files), causing Codex to load them twice and injecting Codex-only skills into Claude and Antigravity.
- Third-party skills installed per-harness were double-loaded by re-export: `workos` and `workos-widgets` (already in both `~/.claude/skills/` and `~/.codex/skills/`) were copied into `~/.agents/skills/`; `~/.claude/commands/{gmail-triage,rams}.md` were copied into `~/.claude/skills/` and `~/.agents/skills/` (duplicating them in Claude and, for `rams`, Codex); a stale `~/.codex/skills/advance/SKILL.md` overrode Loopflow's builtin `advance` in both export targets.

## Design choices (made for review)

**1. Export only Loopflow's skills.** `sync_skills` exports the catalog's `SkillDialect::Loopflow` entries (`.lf/skills`, `~/.lf/skills`, builtins) plus Graphs, and never copies a third-party Claude/Codex skill between harnesses. Passed over: keeping cross-harness copies of third-party skills and filtering only `synced/` and `.system/`, because installers already target each harness they support (copies double-load `workos`, `rams`, `gmail-triage`), the copies skip `SkillInvocation::ported_text` and leak Claude-only frontmatter into other harnesses, and every future vendor cache would leak the same way. `lf <name>` still runs any discovered third-party skill on any harness.

**2. A name Loopflow has always means Loopflow's skill (concept review, question 1 → 1a; reverses the kickoff's "do not change `SkillCatalog` precedence").** Collection order becomes repository `.lf/skills` > `~/.lf/skills` > builtins > repository native roots > home native roots. Native skills add names; they never replace one. Replacing a builtin stays `lf skill customize` / a file in `.lf/skills`. This makes `/advance` in a harness menu and `lf advance` / Graph steps the same text, removes the planned second collector `loopflow_sources`, and makes `docs/config.md`'s "repository > personal > builtins" true as written. On this Machine a September `~/.codex/skills/advance/SKILL.md` (old "Flow Session" text) currently runs as `lf advance`; after this it stays on disk (Loopflow deletes only files it wrote) and shows only in Codex's own menu.
   - Alternatives for ship-review: **1b** builtins beat home native but a repository's own `.claude/skills/<name>` still beats builtins (fixes `advance`, but the rule carries an exception); **1c** today's order (menu and launcher disagree on a name). Counterexample kept: a repository shipping `.claude/skills/qa/SKILL.md` and relying on `lf qa` running it now gets the builtin. The kickoff's fence was an agent choice, not recorded direction, so the headless run took the review's recommendation; it is reversible by reordering `walk`.

**3. A Claude `skills` root is read one level deep (concept review finding 2), if the check confirms Claude Code does the same.** `<claude>/skills/<name>/SKILL.md` is a skill; deeper paths are not. `synced/<org>_<user>/*` drops out with no vendor folder named in code. Hidden children (`.system`, `.git`, `.DS_Store`, `.workos-skill-version`) are skipped in every root. Evidence so far: this Machine's Claude Code menu lists flat exports and plugin skills but nothing from `~/.claude/skills/synced/<acct>/<skill>`, and `~/.claude/skills` has no other nested skill. That does not rule out Claude Code skipping `synced` by name, so the build step checks first: a throwaway project with `.claude/skills/team/audit/SKILL.md` and `.claude/skills/flat/SKILL.md`, then ask `claude -p` which skills it has. If nested skills load, fall back to the kickoff rule (skip a child named `synced` without its own `SKILL.md`). Either way, `namespaces_and_symlink_cycles_terminate_without_exposing_assets` and the `team/ship` fixture move nested Claude skills to `.lf/skills` or a Codex root if the one-level rule lands; namespaces under `.lf/skills` and Claude `commands` stay.

**4. `export_name`'s 64-character branch goes (concept review finding 3).** #1591 added it only for `synced/<uuid>_<uuid>/…` names, which no longer reach export. No planned test for a 65-character `.lf/skills` name. Collision handling in `project_names` (`team/check` beside `team-check`) stays. Alternative: keep the guard for Pi's 64-character limit at ~5 lines; passed over because no Loopflow skill name comes close.

## The change

`rust/loopflow-execution/src/skills/catalog.rs`
- `walk`: collect Loopflow roots (repo, then home), then builtins, then native roots (repo, then home, each in today's order: `.claude/skills`, `.claude/commands`, `.agents/skills`, `.codex/skills`, `.codex/prompts`). `CLAUDE_CONFIG_DIR` / `CODEX_HOME` overrides apply to home native roots as today.
- `collect`: skip children whose name starts with `.`; Claude `skills` roots read one level deep (or the `synced` fallback, per choice 3).
- `precedence_bundles_and_generated_exports_share_one_selection` changes to assert the new order: repo `.lf` > home `.lf` > builtin > repo native > home native.

`rust/loopflow-execution/src/skills/mod.rs`
- `sync_skills` exports `catalog.entries().filter(|s| s.dialect == SkillDialect::Loopflow)` for the active scope (repo `.lf/skills` with `--repo`; home `.lf/skills` + builtins otherwise) plus Graphs. It keeps the full catalog for `extends:` chains onto native skills, Graph compilation, and Graph export-name reservation against every skill (`portable_graph_export_yields_to_third_party_skills_in_any_scope`).
- Delete: the non-Loopflow frontmatter-forwarding branch in `render_skill` and its `declarations`; the repo path post-filter in `sync_skills`; `export_name`'s length branch; `portable_exports_shorten_synced_names_and_preserve_resources`.
- Pruning is unchanged: stale `loopflow: true` copies (flat `pdf-0ba5634c`, `system-openai-docs`, `workos`, `gmail-triage`, and nested `synced/<acct>/…`, `.system/…`) are no longer in `exports`, so `prune` removes them and empty parents; non-generated files are never touched.
- Tests: `chat_recipes_preserve_native_user_only_controls` and `sync_skills_preserves_third_party_collisions_and_original_bundles` assert third-party skills are left in place and not copied; one LOO-1218 regression test covers `synced/<acct>/<skill>` and `.codex/skills/.system/<skill>` (not discovered, not exported, stale copies pruned) and a third-party `advance` not displacing the builtin.

`docs/config.md` (*Skill and Graph discovery*) — written in place: documents the Loopflow-first precedence (`repository .lf/skills > personal ~/.lf/skills > builtins`), native skills adding non-colliding names, ignored hidden directories and nested `.claude/skills` cache folders (tighten to any nested `.claude/skills` directory if choice 3 confirms one-level-deep), Loopflow-only `lf self sync-skills` exports, and pruning of previously generated third-party/provider-managed copies while keeping originals.

Unchanged surfaces: CLI flags and summary format of `lf self sync-skills` / `lf install --sync-skills`; the `lf list skill` wire DTO; `Derived::SkillCatalog` key (it stops watching provider caches, so Claude Desktop manifest updates stop invalidating it). `every_harness_reads_a_synced_skill` covers all five harnesses. No auth, telemetry or outbound change; symlink and `loopflow: true` ownership checks stay.

## Review targets

- `lf advance`, a Graph step `advance`, and the exported `/advance` resolve to the builtin when `~/.codex/skills/advance/SKILL.md` exists; `lf workos` still runs the native skill.
- `lf list skill` in a home with `~/.claude/skills/synced/<acct>/pdf` and `~/.codex/skills/.system/openai-docs` lists neither.
- `lf self sync-skills --yes` writes only Loopflow skills and Graphs, prunes the five stale copies in the acceptance home below, and a repeat run prints `0 written, 0 pruned, 0 skipped`.
- The catalog has one collector (no `loopflow_sources`), and `render_skill` has no native-dialect branch.
- `docs/config.md` states the order the code follows.

## Deferred findings

- `lf list skill` does not name a native file that lost to a Loopflow skill of the same name; the catalog keeps only the winner. Would take keeping shadowed sources in `SkillCatalog` and a listing line. Matters for the kept counterexample (repo `.claude/skills/qa`).
- Rename `lf self sync-skills` to `lf self export-skills` (and `lf install --export-skills`, summary "exported skills (…)"): names the one-way action, stops sharing a word with Claude Desktop's `synced/`. Separate Task; touches Clap, `install/published.rs`, `rental.rs`, docs.
- `lf skill .system/imagegen` stops resolving. Codex loads those itself; nobody is known to run them through `lf`.
- `SkillDialect::Codex` also covers `.agents/skills`; after this the useful split is Loopflow vs not, and Claude/Codex matters only to `invocation.rs` porting. Leave it.
- Record the real prune count from this Machine's next `lf install` beside the throwaway-home "5 pruned".

## Pass

One end-to-end pass: choice-3 check, catalog order and collection rules, export filter and deletions, tests, docs, then the acceptance check below. It teaches whether the one-level Claude rule holds and how many fixtures lean on native-over-builtin precedence.

## Demo and acceptance check

### Focused unit & integration tests
```bash
cargo test -p loopflow-execution --lib skills::
cargo test -p loopflow-execution --lib every_harness_reads_a_synced_skill
cargo test -p loopflow --test global_commands global_skill_sync_summarizes_native_exports_and_skips
cargo test -p loopflow --test discovery_tests
```

### Headless CLI acceptance check (throwaway `HOME`)
```bash
tmp=$(mktemp -d /tmp/lf-loo1218-XXXXXX)
mkdir -p "$tmp/.claude/skills/synced/acct1/pdf" \
         "$tmp/.claude/skills/synced/acct2/pdf" \
         "$tmp/.codex/skills/.system/openai-docs" \
         "$tmp/.claude/skills/workos" \
         "$tmp/.lf/skills" \
         "$tmp/.claude/skills/pdf-0ba5634c" \
         "$tmp/.agents/skills/pdf-0ba5634c" \
         "$tmp/.claude/skills/system-openai-docs" \
         "$tmp/.agents/skills/system-openai-docs" \
         "$tmp/.agents/skills/workos"
printf -- '---\nname: pdf\ndescription: Cloud PDF\n---\nCloud.\n' > "$tmp/.claude/skills/synced/acct1/pdf/SKILL.md"
printf -- '---\nname: pdf\ndescription: Cloud PDF\n---\nCloud.\n' > "$tmp/.claude/skills/synced/acct2/pdf/SKILL.md"
printf -- '---\nname: openai-docs\ndescription: Codex system\n---\nSystem.\n' > "$tmp/.codex/skills/.system/openai-docs/SKILL.md"
printf -- '---\nname: workos\ndescription: Third-party\n---\nWorkOS.\n' > "$tmp/.claude/skills/workos/SKILL.md"
printf -- 'Personal helper.\n' > "$tmp/.lf/skills/mine.md"
for stale in \
  "$tmp/.claude/skills/pdf-0ba5634c/SKILL.md" \
  "$tmp/.agents/skills/pdf-0ba5634c/SKILL.md" \
  "$tmp/.claude/skills/system-openai-docs/SKILL.md" \
  "$tmp/.agents/skills/system-openai-docs/SKILL.md" \
  "$tmp/.agents/skills/workos/SKILL.md"; do
  printf -- '---\nloopflow: true\n---\nStale.\n' > "$stale"
done

env -u LF_HOME -u CLAUDE_CONFIG_DIR -u CODEX_HOME HOME="$tmp" cargo run -p loopflow --bin lf -- self sync-skills --yes < /dev/null
env -u LF_HOME -u CLAUDE_CONFIG_DIR -u CODEX_HOME HOME="$tmp" cargo run -p loopflow --bin lf -- list skill
```

Expected result:
- `synced skills (... written, 5 pruned, 0 skipped)` (all 5 stale generated copies removed; repeat run prints `0 written, 0 pruned, 0 skipped`).
- `$tmp/.claude/skills/mine/SKILL.md` and `$tmp/.agents/skills/mine/SKILL.md` exist (plus builtins and builtin Graphs).
- No `pdf-*`, `system-openai-docs`, or `$tmp/.agents/skills/workos` exists.
- Originals under `$tmp/.claude/skills/synced/`, `$tmp/.codex/skills/.system/`, and `$tmp/.claude/skills/workos/SKILL.md` are intact.
- `lf list skill` lists `mine` and `workos`, and does NOT list `synced/...` or `.system/...`.
- Adding `$tmp/.codex/skills/advance/SKILL.md` leaves `lf list skill` showing `advance` as builtin.

## Done when

- `SkillCatalog::load` ignores `~/.claude/skills/synced/` (and `$CLAUDE_CONFIG_DIR/skills/synced/`) and hidden entries like `~/.codex/skills/.system/`, so `lf list skill` no longer surfaces provider-managed internal skills.
- `lf self sync-skills` exports only Loopflow skills (`.lf/skills` and builtins) and Graphs, never re-exporting provider-managed or third-party skills across harnesses.
- A skill name Loopflow has (repository `.lf/skills`, `~/.lf/skills`, builtin) resolves to Loopflow's skill for `lf <name>`, Graph steps and the export alike; native skills only add names.
- `lf self sync-skills` with pruning enabled removes previously generated `loopflow: true` copies of excluded and third-party skills while leaving all non-generated files untouched.
- Unit and integration tests cover `synced/`, `.system/`, third-party non-re-export, `extends:` on native skills, builtin-vs-third-party collisions, and stale export pruning.
