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

**3. Keep nested Claude skills.** Claude Code 2.1.335 advertised a flat bundle, a nested bundle, and a nested `synced/` fixture in a disposable project's request to a local stand-in. Use the planned fallback: exclude the top-level Claude `skills/synced/` namespace when it has no `SKILL.md` of its own. Skip hidden entries in every root. Keep other Claude skill namespaces and the symlink-cycle fixture.

**4. Keep portable names within 64 characters.** Installed Pi validates exported names against this limit. A Loopflow skill under a long namespace still needs the existing shortening rule, even after excluding synced provider skills. Keep collision handling in `project_names` (`team/check` beside `team-check`).

## The change

`rust/loopflow-execution/src/skills/catalog.rs`
- `walk`: collect Loopflow roots (repo, then home), then builtins, then native roots (repo, then home, each in today's order: `.claude/skills`, `.claude/commands`, `.agents/skills`, `.codex/skills`, `.codex/prompts`). `CLAUDE_CONFIG_DIR` / `CODEX_HOME` overrides apply to home native roots as today.
- `collect`: skip children whose name starts with `.`; Skip the Claude `skills/synced/` namespace when it has no bundle of its own.
- `precedence_bundles_and_generated_exports_share_one_selection` changes to assert the new order: repo `.lf` > home `.lf` > builtin > repo native > home native.

`rust/loopflow-execution/src/skills/mod.rs`
- `sync_skills` exports the Loopflow catalog entries for the active scope (repo `.lf/skills` with `--repo`; home `.lf/skills` + builtins otherwise) plus Graphs. It keeps the full catalog for `extends:` chains onto native skills and Graph compilation. A Graph yields to menu names projected from Loopflow skills in the catalog or emitted by the current scope.
- Delete: the non-Loopflow frontmatter-forwarding branch in `render_skill` and its `declarations`; the repo path post-filter in `sync_skills`; `portable_exports_shorten_synced_names_and_preserve_resources`.
- Pruning is unchanged: stale `loopflow: true` copies (flat `pdf-0ba5634c`, `system-openai-docs`, `workos`, `gmail-triage`, and nested `synced/<acct>/…`, `.system/…`) are no longer in `exports`, so `prune` removes them and empty parents; non-generated files are never touched.
- Tests: `sync_skills_preserves_third_party_collisions_and_original_bundles` asserts native bundles are left in place. The prune and CLI fixtures cover `synced/<acct>/<skill>` and `.codex/skills/.system/<skill>` (not discovered, not exported, stale copies pruned) and a third-party `advance` not displacing the builtin.

`docs/config.md` (*Skill and Graph discovery*) — written in place: documents the Loopflow-first precedence (`repository .lf/skills > personal ~/.lf/skills > builtins`), native skills adding non-colliding names, ignored hidden directories and the `.claude/skills/synced/` cache, Loopflow-only `lf self sync-skills` exports, and pruning of previously generated third-party/provider-managed copies while keeping originals.

Unchanged surfaces: CLI flags and summary format of `lf self sync-skills` / `lf install --sync-skills`; the `lf list skill` wire DTO; `Derived::SkillCatalog` key (it stops watching provider caches, so Claude Desktop manifest updates stop invalidating it). `every_harness_reads_a_synced_skill` covers all five harnesses. No auth, telemetry or outbound change; symlink and `loopflow: true` ownership checks stay.

## Review targets

All met at `a8f132222a` (concept review, `scratch/concept-review.html`): on a copy of this Machine's homes, 66 skills listed, `31 written, 74 pruned, 0 skipped`, repeat `0/0/0`; `research`/`deep-clean` Graphs yield to the builtins uncounted; a third-party `plan` in `~/.claude/skills` is kept (1 skipped) and the Graph stays in `~/.agents/skills`. No target remains for this Task.

## Deferred findings

Each is a separate outcome; the concept review recommends filing Tasks for 1–3. None filed.

1. **Harness menus carry the builtin where a repository customized it** (review Q1, recommended 1a: file a Task). Older than this branch. This repository customizes 13 builtins (e.g. `.lf/skills/qa.md` adds a Desktop section); in a Task worktree `/qa` is the builtin export while `lf qa` runs the repository's. Sketch, not designed: the exported file points the agent at the resolved skill (`lf help <name>`) instead of carrying a copy. Counterexample: `lf` not on PATH. Would take a design, a check of each harness's home-vs-project ranking, and `every_harness_reads_a_synced_skill` extended to a customized name.
2. **Rename `lf self sync-skills` → `lf self export-skills`** (Q2; `lf install --export-skills`, summary line). Touches Clap, `install/published.rs`, `rental.rs`, docs. Do it with item 1 if that changes what the export is.
3. **`lf list skill` doesn't name a native file a Loopflow name hides** (Q3, recommended 3a). Before this branch it printed `replaces builtin`. Would take `SkillCatalog` keeping losing sources and one listing phrase. No checkout under `~/src` has such a collision; only the stale home `advance`.
- `lf skill .system/imagegen` stops resolving; Codex loads those itself.
- `SkillDialect::Codex` also covers `.agents/skills`; the split that matters is Loopflow or not. Leave it.
- The `synced/SKILL.md` exception in `collect` has half a test; harmless.
- `reserved` unions two name projections for a `team/ship-ready` + `team-ship/ready` case nobody has; one projection filtered by scope would also do. Not worth a pass.
- Unchecked: whether a Graph or a native skill of the same name wins a bare `lf <name>` (a manabot worktree has `.claude/commands/optimize.md` beside the builtin `optimize` Graph).
- Record the real prune count from this Machine's next `lf install`.

## Pass

Pass 1 (export only Loopflow's, Loopflow names win) is built in `1ad3ed9c04`, docs in `20e9c45a88`. The skills and harness checks passed (45 tests), as did the CLI acceptance, discovery and documented-command checks (18 tests). The CLI fixture used a disposable home, pruned five stale copies, kept the originals, and made no writes or prunes on repeat.

Pass 2 passed 44 skills tests, the CLI acceptance test, and four documented-command tests. On a fresh copy of this Machine's skill directories, 66 skills resolved and `advance` came from the builtins. Sync wrote 31 files, pruned 74 and skipped zero, retaining the bytes of all 34 provider originals. Repeat sync reported zero across all counts. Replacing the Claude menu's `plan` export with a third-party file yielded one skip, kept that file, and left the Graph in `.agents/skills`.

## Demo and acceptance check

### Focused unit & integration tests
```bash
cargo test -p loopflow-execution --lib skills::
cargo test -p loopflow-execution --lib every_harness_reads_a_synced_skill
cargo test -p loopflow --test global_commands global_skill_sync_exports_loopflow_and_prunes_native_copies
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
- `synced skills (... written, 5 pruned, 0 skipped)`. Repeat prints `0 written, 0 pruned, 0 skipped`.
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
