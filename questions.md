# Assumptions made headless (LOO-956)

1. **`lf repo tracker connect` replaces unreleased `lf repo tracker claim`.**
   `lf wave plan connect` was retired in #2101 and split into repo-level `lf repo tracker claim` (#2238, unreleased after `v0.16.1`) and Work-level `lf work link add <work> <provider>:project`. Renaming `claim` → `connect` gives both trackers one verb without an alias.

2. **`.lf/config.yaml` stays strictly read-only to `lf`.**
   The brief (from #1957) contrasted Linear auto-editing `.lf/config.yaml` with Asana hand-editing `planning.team`. Since #2238 `lf` never writes that file (`git_config_stays_byte_unchanged_across_mutating_cli`), so both trackers end by committing a printed YAML block. The brief's "the hand-edit is gone" becomes "one setup path"; a paste remains for both.

3. **Positional `<PROVIDER>` (`linear` | `asana`).**
   `lf repo tracker connect linear LOO` and `lf repo tracker connect asana <url|gid>` mirror `lf machine auth login linear|asana`. Bare `connect` reads the tracker from `.lf/config.yaml`.

4. **Asana connect writes no team description marker.**
   Asana scopes a repository by its team project, not by owning the team (aligned with LOO-980).

5. **Asana takes a team URL or GID only; no name lookup, no `--create`** (concept review, replaces the kickoff plan's name lookup and sole-organization create).
   Linear matches key or ID, never name. Name lookup and create need organization listing and a walk of every team in each organization, with ambiguity and multi-organization errors, for a setup step done once per repository. Reversible: add later as its own Task (plan, Deferred findings 1).

6. **Output never says "Connected" before the YAML is committed.**
   Linear keeps `Claimed Linear Team …`; Asana prints `Found Asana team …` and the team project name Tasks will sync to.

7. **`repository` in the JSON is the repository's name in that tracker.**
   Linear: marker value `owner/repo`. Asana: team project name from `repository_name(repo)`, never `RepoId`, which would print `acme/app` for a project called `app`.

8. Linear config stores only the stable ID. Keep the existing ListTeams read to verify a supplied key against that ID before any write. Asana selectors and provider conflicts are resolved locally.
