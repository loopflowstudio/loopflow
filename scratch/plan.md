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

## Design choice (made for review)

**Chosen:** Stop `sync_skills` from re-exporting any third-party skill (`SkillDialect::Claude` / `SkillDialect::Codex`) across harnesses, in addition to excluding `~/.claude/skills/synced/` and hidden directories from `SkillCatalog::load`.

**Passed over:** Keeping cross-harness re-export of user-installed third-party skills while only filtering `synced/` and `.system/`. Passed over because:
1. Third-party installers already target each harness they support; re-exporting into `~/.agents/skills` and `~/.claude/skills` double-loads skills in Codex (`workos`, `workos-widgets`, `rams`) and Claude (`gmail-triage`, `rams`) and lets a stale file in `~/.codex/skills/` hijack a Loopflow builtin (`advance`).
2. `sync_skills` copies raw native markdown without `SkillInvocation::ported_text` tool/argument translation, leaking Claude-specific frontmatter (`allowed-tools`, `context: fork`) into Codex/Pi/Antigravity.
3. Any future provider-managed subdirectory under `~/.claude/skills/` or `~/.codex/skills/` would immediately re-leak into every harness.
4. `docs/config.md` already describes `lf self sync-skills` as exporting Loopflow's skills and Graphs; `~/.lf/skills/` is the personal cross-harness skill directory, and `lf skill <name>` still runs any discovered third-party skill on any harness via `SkillCatalog` + `SkillInvocation`.

## Source of truth

1. **Discovery (`SkillCatalog::load` in `rust/loopflow-execution/src/skills/catalog.rs`):**
   - Continues walking the six roots per scope (`.lf/skills`, `<claude>/skills`, `<claude>/commands`, `.agents/skills`, `<codex>/skills`, `<codex>/prompts`) with unchanged precedence (repo > home > builtins) so `lf skill <name>`, `lf help <name>`, `lf list skill`, `extends: <native>`, and Graph steps keep resolving user-installed third-party skills.
   - In `SkillCatalog::collect`:
     - Skip any child entry whose filename starts with `.` (covers `~/.codex/skills/.system/`, `.git/`, `.DS_Store`, `.workos-skill-version`, `.bucket-*`, and hidden `.md` files across all roots; `root` itself is never checked, only its children).
     - When walking a Claude `skills` root (`dialect == SkillDialect::Claude && !files && dir == root`), skip a child directory named `synced` when it does not directly contain `SKILL.md` (`!crate::observe::is_file(&path.join("SKILL.md"))`). This excludes `~/.claude/skills/synced/<org>_<user>/*` and `$CLAUDE_CONFIG_DIR/skills/synced/*` (and `<repo>/.claude/skills/synced/*`) without breaking a hypothetical user skill bundle at `synced/SKILL.md`.

2. **Export set (`sync_skills` in `rust/loopflow-execution/src/skills/mod.rs`):**
   - Add `SkillCatalog::loopflow_sources(repo: Option<&Path>, home: Option<&Path>) -> Result<BTreeMap<String, SkillSource>, LoadError>` reusing `SkillCatalog::collect`:
     - When `repo` is `Some(repo)`: collects only `repo/.lf/skills` (`SkillDialect::Loopflow`, `files = true`).
     - When `repo` is `None`: collects `home/.lf/skills` (`SkillDialect::Loopflow`, `files = true`) and inserts `builtins::builtin_skill_names()` with `or_insert_with`.
   - `sync_skills` projects and exports only `loopflow_sources` (plus repo or builtin Graphs). Because `loopflow_sources` does not consult third-party roots, a third-party skill sharing a builtin name (e.g. `~/.claude/skills/research/SKILL.md` or stale `~/.codex/skills/advance/SKILL.md`) cannot suppress exporting Loopflow's builtin to other targets, while `writable_target` still skips and preserves the third-party file in the directory it occupies.
   - `sync_skills` still loads the full `SkillCatalog::load(...)` to:
     - resolve `extends:` chains in `render_skill` (e.g., `.lf/skills/my-audit.md` with `extends: audit` where `audit` lives in `.claude/skills/audit/SKILL.md`),
     - compile Graphs referencing any catalog skill, and
     - compute the reserved skill export names so a Graph export still yields when any skill in `catalog` (Loopflow or third-party, in any scope) owns that projected name (`portable_graph_export_yields_to_third_party_skills_in_any_scope`).
   - `prune_targets` continues scanning `target_root` via `generated_skill_files` (`is_generated`, i.e. `loopflow: true` YAML frontmatter). Previously generated flat (`artifact-emulator-8a32770f`, `system-openai-docs`, `workos`, `gmail-triage`) and legacy nested (`synced/<acct>/pdf`, `.system/openai-docs`) copies are no longer in `exports` or `blocked_sources`, so `prune: true` deletes them and prunes empty parent directories while leaving non-`loopflow: true` files untouched.

## Affected surfaces and consumers

- **`rust/loopflow-execution/src/skills/catalog.rs`**: `SkillCatalog::collect` exclusions + `SkillCatalog::loopflow_sources`. All callers benefit automatically:
  - `lf list skill` (`skills/listing.rs`) — drops `synced/*` and `.system/*` noise; wire DTO `Entry` is unchanged.
  - `lf help <skill>`, `lf skill <name>`, Graph compilation (`definition/mod.rs`, `graph/mod.rs`, `read_stream.rs`, `run.rs`) — unchanged for user-authored skills; no longer resolves provider-managed internal dirs.
  - `Derived::SkillCatalog` (`observe.rs`) — unchanged cache key; stops watching `~/.claude/skills/synced/` and `~/.codex/skills/.system/` so Claude Desktop `manifest.json` updates stop invalidating the catalog cache.
- **`rust/loopflow-execution/src/skills/mod.rs`**: `sync_skills` and `render_skill`.
  - `lf self sync-skills` (`rust/loopflow/src/lf/commands/ops/mod.rs`) and `lf install --sync-skills` (`install.rs`, `install/published.rs`, `rental.rs`) — unchanged CLI flags and summary format (`synced skills (W written, P pruned, S skipped)`).
- **All five harnesses (`HarnessKind::ALL`)**:
  - Claude Code (`~/.claude/skills`, `.claude/skills`): receives Loopflow skills + Graphs; third-party bundles and `synced/` preserved untouched; stale `loopflow: true` copies pruned.
  - Codex, OpenCode, Pi, Antigravity (`~/.agents/skills`, `.agents/skills`, plus `~/.gemini/config/skills.json` for Antigravity): receive Loopflow skills + Graphs; third-party bundles preserved untouched; stale `loopflow: true` copies pruned. `every_harness_reads_a_synced_skill` conformance test covers all five.
- **`docs/config.md`**: clarify under *Skill and Graph discovery* that discovery ignores hidden directories (such as `~/.codex/skills/.system`) and Claude's `synced/` cache, and that `lf self sync-skills` exports only Loopflow skills (`.lf/skills` and builtins) and Graphs without copying third-party skills between harnesses.

## Absent and error states

- Missing `~/.claude/skills`, `~/.codex/skills`, `~/.lf/skills`, or `synced/` / `.system/`: treated as empty (`is_dir` returns false), no error.
- `CLAUDE_CONFIG_DIR` / `CODEX_HOME` overrides: `collect_scope` already passes overridden roots as `claude` / `codex`, so `synced/` and `.system/` exclusions apply under overridden provider homes too.
- Genuine user bundle at `~/.claude/skills/synced/SKILL.md`: `is_file(synced/SKILL.md)` is true, so it is still discovered by `SkillCatalog` (and still not re-exported by `sync_skills`).
- `lf self sync-skills --no-prune`: keeps existing `loopflow: true` exports (including stale ones), does not write new exports for excluded/third-party skills.
- Symlinked provider directories or skill files: existing `writable_target` / `prune_targets` / `collect_skill_files` symlink guards stay intact; pruning never follows symlinks and never enters third-party bundles.

## Operational boundary

- `observe` stops recording directory/file dependencies under `~/.claude/skills/synced/` and `~/.codex/skills/.system/`, reducing catalog walk work and eliminating spurious cache invalidations when Claude Desktop or Codex updates its managed caches.
- `sync_skills` reads only Loopflow sources plus `target_root` `SKILL.md` files for pruning; idempotent repeat runs write 0 and prune 0 files.

## Security and privacy

No change to auth, credentials, telemetry, outbound data, or release publication. Symlink-escape and `loopflow: true` ownership checks in `writable_target`, `prune_targets`, and `collect_skill_files` remain intact, and the change shrinks the cross-directory write surface by no longer copying untrusted cloud-synced or third-party skill files across harnesses. `lf security-review` is not needed.

## Exclusions

- Do not delete non-`loopflow: true` files owned by other tools (for example, a user's stale `~/.codex/skills/advance/SKILL.md` stays untouched).
- Do not change `SkillCatalog` precedence or LOO-420's `lf <third-party-skill>` native/ported execution path (`skills/invocation.rs`).
- Do not touch Antigravity's `~/.gemini/antigravity-cli/builtin/skills` (never walked by Loopflow).

## What goes

- `rust/loopflow-execution/src/skills/mod.rs:532-555`: the `if skill.dialect != SkillDialect::Loopflow { ... }` frontmatter-forwarding branch in `render_skill` (dead once `sync_skills` exports only Loopflow skills) and the `declarations` variable it populated.
- `rust/loopflow-execution/src/skills/mod.rs:132-139`: the post-filter `if repo.as_ref().is_some_and(|repo| !skill.path...)` (replaced by `SkillCatalog::loopflow_sources` collecting only the active scope).
- `rust/loopflow-execution/src/skills/mod.rs:1131-1196`: `portable_exports_shorten_synced_names_and_preserve_resources` (which explicitly asserted exporting `.codex/skills/synced/<uuid>/pdf`), replaced by:
  1. a test verifying long/colliding/non-portable `.lf/skills/` names still shorten cleanly with stable hashes and preserve resource paths, and
  2. the LOO-1218 regression test verifying `~/.claude/skills/synced/<acct>/<skill>/SKILL.md` and `~/.codex/skills/.system/<skill>/SKILL.md` are never exported and their stale `loopflow: true` copies (flat and nested) are pruned.
- Cross-harness re-export assertions in `chat_recipes_preserve_native_user_only_controls` (`mod.rs:1023-1034`) and `sync_skills_preserves_third_party_collisions_and_original_bundles` (`mod.rs:1199-1232`), updated to assert third-party skills are preserved untouched and not re-exported (with stale `loopflow: true` copies pruned), while `.lf/skills/` skills extending a third-party skill still export cleanly.

## Pass

Single end-to-end pass:
1. Update `SkillCatalog::collect` to skip hidden entries and Claude's `synced/` container directory, and add `SkillCatalog::loopflow_sources` (`rust/loopflow-execution/src/skills/catalog.rs`).
2. Update `sync_skills` and `render_skill` to export only Loopflow-owned skills + Graphs while keeping full `SkillCatalog` for `extends:` resolution, Graph compilation, and Graph-vs-skill name reservation (`rust/loopflow-execution/src/skills/mod.rs`).
3. Update and add unit tests in `rust/loopflow-execution/src/skills/catalog.rs` and `rust/loopflow-execution/src/skills/mod.rs`.
4. Update `docs/config.md` skill discovery/sync notes.
5. Verify with focused tests and the throwaway-HOME acceptance check below.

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

## Done when

- `SkillCatalog::load` ignores `~/.claude/skills/synced/` (and `$CLAUDE_CONFIG_DIR/skills/synced/`) and hidden entries like `~/.codex/skills/.system/`, so `lf list skill` no longer surfaces provider-managed internal skills.
- `lf self sync-skills` exports only Loopflow skills (`.lf/skills` and builtins) and Graphs, never re-exporting provider-managed or third-party skills across harnesses.
- `lf self sync-skills` with pruning enabled removes previously generated `loopflow: true` copies of excluded and third-party skills while leaving all non-generated files untouched.
- Unit and integration tests cover `synced/`, `.system/`, third-party non-re-export, `extends:` on native skills, builtin-vs-third-party collisions, and stale export pruning.
