# Assumptions made headless (LOO-956)

1. **`lf repo tracker connect` replaces unreleased `lf repo tracker claim`.**
   `lf wave plan connect` was retired in #2101 and split into repo-level `lf repo tracker claim` (#2238, unreleased after `v0.16.1`) and Work-level `lf work link add <work> <provider>:project`. Renaming `claim` → `connect` gives Linear and Asana one honest verb without carrying an unreleased alias or lying about "claiming" Asana teams.

2. **`.lf/config.yaml` stays strictly read-only to `lf`.**
   The original brief (from #1957) contrasted Linear auto-editing `.lf/config.yaml` with Asana hand-editing `planning.team`. Since then, Loopflow enforced `.lf/config.yaml` as strictly read-only to `lf` (`git_config_stays_byte_unchanged_across_mutating_cli`, #2238). Both trackers now use `lf repo tracker connect` to validate/create the team and print the canonical `repo.tracker.<provider>.team` YAML block to commit in Git, removing the separate Asana hand-edit path from `docs/work.md`.

3. **Positional `<PROVIDER>` (`linear` | `asana`) and no Asana-only `--organization` flag.**
   `lf repo tracker connect linear LOO` and `lf repo tracker connect asana <gid|url|name>` mirror `lf machine auth login linear|asana`, with bare `lf repo tracker connect` inferring the tracker already configured in `.lf/config.yaml`. For `connect asana --create <NAME>`, if the Asana account belongs to multiple organizations, the command lists them and asks to create the team in Asana and pass its GID/URL rather than adding an Asana-only CLI flag.

4. **Asana connect writes no team description marker.**
   Asana restricts `PUT /teams/{gid}` to team admins in many organizations, displays plain-text descriptions verbatim to teammates, rejects XML comments in `html_description`, and scopes repositories via per-repo team projects rather than 1:1 team ownership (aligned with parent LOO-980).
