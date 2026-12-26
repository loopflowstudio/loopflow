# Connect Linear and Asana through `lf repo tracker connect`

## Outcome & demo

Both Linear and Asana use one repository setup flow:

```bash
lf machine auth login linear                    # or: lf machine auth login asana
lf repo tracker connect linear LOO              # or: lf repo tracker connect asana <team-url-or-gid>
# merge the printed repo.tracker.<provider>.team block into .lf/config.yaml and commit
```

`lf repo tracker connect` replaces the unreleased, Linear-only `lf repo tracker claim` (#2238) and fills the role of the retired `lf wave plan connect` (#2101). The command is the repository's first contact with its tracker team: on the plan hub it checks the credential, resolves the team through the tracker API, and prints the canonical `repo.tracker.<provider>.team` YAML. The binding itself stays the committed line in `.lf/config.yaml`, which `lf` never edits. `docs/work.md` and `docs/lf-reference.md` show one setup path for either tracker; the separate Asana hand-edit section goes.

What the command does to the tracker differs, and the output says so:

| | Linear | Asana |
| --- | --- | --- |
| Selector | Team key or ID | Team URL or GID |
| Remote effect | Writes the `loopflow-repository:` marker (existing behavior) | None: one `GET /teams/{gid}` |
| `--create` | `--create <NAME> --key <KEY>` (existing behavior) | Refused locally: create the team in Asana and pass its URL |
| Sentence | `Claimed Linear Team FIX (team-1) for acme/app.` (unchanged) | `Found Asana team Design (1200123).` + `Tasks sync to its project "app".` |

Neither sentence says "Connected" while `configured` is false: nothing syncs until the YAML is committed.

**Demo (headless acceptance check):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test integration machine_credentials::tracker_connect < /dev/null
```

This runs the real `lf` binary against local HTTP stand-ins for both trackers (`LF_TEST_MACHINE_LINEAR_URL` / `LF_TEST_MACHINE_ASANA_URL`), proving:
- First-time Linear connect (`lf repo tracker connect linear fix --json`) claims the Team and prints `repo.tracker.linear.team` YAML without creating `.lf/config.yaml`.
- First-time Asana connect by GID and by team URL prints `repo.tracker.asana.team` YAML normalized to the numeric GID, sends only `GET /teams/{gid}`, and leaves `.lf/config.yaml` absent.
- Bare `lf repo tracker connect` with either tracker committed validates the configured team and reports `configured: true` without the YAML snippet. An Asana config holding a team URL counts as the same team as its GID.
- Refusals that happen before any tracker request: the other tracker or another team is already bound; `--create` on Asana; an Asana selector with no numeric GID; a spoke Machine.
- An unknown Asana GID fails with `no Asana team with GID …`, not the client's default `Asana task is unavailable`.

## Noun inventory

| Noun | Fate | Notes |
| --- | --- | --- |
| `lf wave plan connect` | **deleted** (already retired in #2101) | Split into repo-level `lf repo tracker connect` and Work-level `lf work link add <work> <provider>:project`. |
| `lf repo tracker claim` / `TrackerCommand::Claim` | **collapsed** → `lf repo tracker connect` / `TrackerCommand::Connect` | Unreleased (#2238), no server route or Swift production caller. "Claim" survives only as what Linear's connect does to the Team. |
| `LinearTeamClaimResult` / `tests/fixtures/dto/linear_team_claim.json` | **collapsed** → `TrackerConnectResult` / `tests/fixtures/dto/tracker_connect.json` | One wire DTO for both trackers. |
| `ops::linear::claim_team` / `TeamClaim` | **collapsed** → `ops::tracker::connect_team` / `TeamConnect` | One public entry point. `ops::linear::claim_team_async` stays internal to Linear. |
| `ops::linear::team_config` | **collapsed** → `ops::tracker::team_config(TrackerKind, &str)` | One YAML printer. |
| `TrackerKind` | **survives** | CLI `<PROVIDER>` parsing and `TrackerConnectResult.tracker`; no new provider enum. |
| `AsanaTeam` (private, `asana/mod.rs`) | **survives**, two fields | `gid`, `name` from `GET /teams/{gid}`. |
| `AsanaWorkspace`, organization listing, team-name lookup | **deleted** (not built) | Only name lookup and `--create` needed them. See Deferred findings 1. |
| Asana `--create` | **deleted** (not built) | Linear's `--create` exists to write the marker and pick a key at creation; Asana has neither. |
| `repository` in the result | **survives**, one meaning | The name this repository goes by in the tracker: Linear's marker value (`owner/repo`), Asana's team project name (`repository_name(repo)`, the string `AsanaClient` already receives). Never `RepoId` for Asana. |
| `LF_TEST_MACHINE_ASANA_URL` (`#[cfg(feature = "test-support")]`) | **survives** | Mirrors `LF_TEST_MACHINE_LINEAR_URL` so the binary test reaches Asana over loopback. |
| Asana team description marker | **deleted** (not built) | Asana scopes a repository by its team project, not by owning the team. |
| `ops::linear::connect` / `LinearInitOptions` | **survives, out of scope** | Test-only callers in `task_planning_tests.rs`. See Deferred findings 2. |

Migration-only pieces: none.

## Source of truth & affected surfaces

- **Binding:** `.lf/config.yaml` (`repo.tracker.linear.team` or `repo.tracker.asana.team`; legacy `tracker.*`, `planning.*`, `linear.team` spellings still read). Read-only to `lf` (`git_config_stays_byte_unchanged_across_mutating_cli`).
- **Linear team truth:** unchanged. `ListTeams`, `UpdateTeamDescription`, `CreateTeam`; needs a Git `origin`.
- **Asana team truth:** `GET /teams/{gid}?opt_fields=gid,name`. The selector goes through `asana::team_gid`; a result that is not ASCII digits fails locally with a hint to open the team in Asana and copy its address. The configured team is compared after the same normalization. No `origin` needed, matching Asana sync.
- **CLI (`rust/loopflow/src/lf/mod.rs`, `commands/tracker.rs`):** `lf repo tracker connect [<PROVIDER>] [<TEAM> | --create <NAME> --key <KEY>] [--json]`
  - `PROVIDER` parses with `TrackerKind::parse`. Omitted: taken from `.lf/config.yaml`; with nothing configured, the error shows one Linear and one Asana example.
  - A provider or team that differs from the committed binding is refused before any request.
  - `--create` keeps clap's `requires = "key"`; with `asana` it is refused at runtime.
- **Wire DTO (`--json`):** `TrackerConnectResult` (`deny_unknown_fields`, no defaults): `tracker`, `team_id`, `team_name`, `key` (required-nullable, `null` for Asana), `repository`, `configured`, `config_yaml`. Pinned in `tests/fixtures/dto/tracker_connect.json` with one Linear and one Asana value; round-trip and required-key tests in Rust and `swift/LoopflowTests/DTOFixtureTests.swift`.
- **Errors:**
  - Not the plan hub → `require_authority`, before network.
  - Missing credential → the existing `lf machine auth login <provider>` hint.
  - Unknown team → `no Linear Team with ID or key …` / `no Asana team with GID …`. `connect_team` maps `AsanaFailure::NotFound` itself.
- **Docs & error strings:**
  - `docs/work.md` (`### Linear or Asana (two-way sync)`): one setup section; the Asana YAML block and "refuses" note go.
  - `docs/lf-reference.md`: `claim` line → `connect`.
  - `docs/config.md` quick reference: `repo.tracker.<provider>.team`, linking to the setup section.
  - `linear/mod.rs` (`MISSING_TEAM`, `create_team`, `validate_team_claim`) and `ops/linear.rs`: hints name `lf repo tracker connect linear …`.
- **Unchanged:** `lf machine auth login`, `lf work link add <work> <provider>:project`, `lf repo tracker` status / `--subscribe` / `--requests`.

## Boundaries & security

- Asana connect sends one `GET`; it never creates a team or the repository's team project (first sync still does that).
- `AsanaClient::request` gains one `opt_fields` case for `/teams/{gid}` so the call does not send `TASK_FIELDS`.
- Only ASCII digits are interpolated into `/teams/{gid}`.
- Tokens come from `resolve_planning_token`; none reach stdout, stderr, or JSON.
- No `lf security-review`: no new credential store, auth flow, route, or execution boundary.

## What goes

- `TrackerCommand::Claim`, `commands::tracker::claim`.
- `LinearTeamClaimResult`, `TeamClaim`, `ops::linear::claim_team`, `ops::linear::team_config`.
- `tests/fixtures/dto/linear_team_claim.json` and `linearTeamClaimRoundTrips`.
- The `"Asana teams do not require claiming"` branch and its test assertion.
- The Asana hand-edit block in `docs/work.md`.

Excluded: removing Linear's Team marker (LOO-980); making `.lf/config.yaml` writable; Asana team creation or name lookup; retiring `ops::linear::connect`.

## Passes

Passes 1 and 2 built in 4fe8fdcd2. Both CLI tests and the Rust and isolated Swift wire fixtures passed. Linear key matching requires ListTeams before rejecting a mismatch. The integration test target is corrected above.

Built concept review of 4fe8fdcd2: code matches every row above, the demo command passed (2 tests), no Review targets raised. New below-bar items are Deferred findings 5–7.

## Deferred findings

For `ship-review`. None blocks this work.

1. **Asana team by name, and `--create` for Asana** (separate outcome, roughly this change again in size). Both need `GET /workspaces`, a filter to organizations, and a paginated walk of every team in each one, plus ambiguity and multi-organization errors. Linear matches key or ID only, never name, so URL or GID is the equal offer. Revisit if people ask for `connect asana Engineering`.
2. **`ops::linear::connect` is a second "connect"** (separate outcome, small). The retired Wave connect survives as a `pub` function only `task_planning_tests.rs` calls, beside the new `ops::tracker::connect_team`. Rename or fold it into the test module.
3. **Setup still ends in a hand edit** (challenged constraint, not this work). The Task asked for the hand-edit to disappear; the read-only `.lf/config.yaml` rule (#2238) means both trackers now end with pasting a YAML block. One path, but not zero edits. Changing that means revisiting the rule.
4. **Asana first-sync failure is not checked at connect** (note). A team holding several projects named after the repository still fails at first sync, not here. Connect could list `/teams/{gid}/projects` and report it; more behavior, unasked.
5. **CLI sentence branches on `key`, not `tracker`** (this work, one line). `commands/tracker.rs:41` picks Linear's sentence when `result.key` is present. Match on `result.tracker` so a third tracker fails to compile instead of printing Asana's sentence. Found in the built concept review; below the bar for another pass.
6. **`asana::team_gid` no longer guesses** (note). It reads only the segment after `/team/`; the old last-numeric-segment fallback is gone so `…/team/Design` is refused instead of resolving to `0`. Sync shares the function, so a committed address with a GID but no `/team/` would stop resolving. No such team address found; both tested forms carry `/team/`.
7. **`lf repo tracker connect LOO` reads the team as a tracker** (note). Fails in argument parsing with `unknown tracker LOO`. A hint could name `linear` and `asana`.

