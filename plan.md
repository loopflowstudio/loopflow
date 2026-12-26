# Connect Linear and Asana through `lf repo tracker connect`

## Outcome & demo

Both Linear and Asana use one repository setup flow:

```bash
lf machine auth login linear                    # or: lf machine auth login asana
lf repo tracker connect linear LOO              # or: lf repo tracker connect asana <gid-url-or-name>
```

`lf repo tracker connect` replaces the unreleased, Linear-only `lf repo tracker claim` (#2238) and fills the role of the retired `lf wave plan connect` (#2101) under the current Work-tree architecture (where Work-level Project links already use `lf work link add <work> <provider>:project`). For either tracker, `lf repo tracker connect` runs on the plan hub, verifies credentials, resolves or creates the team via the tracker API, never edits `.lf/config.yaml` (preserving the repo's read-only shared-config invariant), prints the canonical `repo.tracker.<provider>.team` YAML block to commit in Git, and returns the same `--json` contract. `docs/work.md` and `docs/lf-reference.md` show one setup path for either tracker with the Asana-only hand-edit section removed.

**Demo (headless acceptance check):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test machine_credentials tracker_connect < /dev/null
```

This runs the real `lf` binary against local HTTP stand-ins for both Linear and Asana (`LF_TEST_MACHINE_LINEAR_URL` / `LF_TEST_MACHINE_ASANA_URL`), proving:
- First-time Linear connect (`lf repo tracker connect linear fix --json`) claims the Team and prints canonical `repo.tracker.linear.team` YAML without creating `.lf/config.yaml`.
- First-time Asana connect by GID, team URL, and team name (`lf repo tracker connect asana <gid|url|name> --json`), plus `--create <NAME>`, verifies/creates the team in Asana without writing any team description marker and prints canonical `repo.tracker.asana.team` YAML (normalized to the numeric GID) without touching `.lf/config.yaml`.
- Re-running bare `lf repo tracker connect` with either tracker committed in `.lf/config.yaml` validates the configured team and reports `configured: true` without printing the YAML snippet.
- Switching trackers or teams while `.lf/config.yaml` is already bound, running on a spoke Machine, or passing mismatched flags (`--key` on Asana, missing `--key` on Linear `--create`) all fail before mutating the tracker.

## Noun inventory

| Noun | Fate | Notes |
| --- | --- | --- |
| `lf wave plan connect` | **deleted** (already retired in #2101) | Split into repo-level `lf repo tracker connect` and Work-level `lf work link add <work> <provider>:project`. |
| `lf repo tracker claim` / `TrackerCommand::Claim` | **collapsed** → `lf repo tracker connect` / `TrackerCommand::Connect` | Unreleased (#2238, after `v0.16.1`), zero server routes or Swift production callers. `connect` fits both trackers honestly and stays accurate when LOO-980 drops Linear's 1:1 Team marker. |
| `LinearTeamClaimResult` / `tests/fixtures/dto/linear_team_claim.json` | **collapsed** → `TrackerConnectResult` / `tests/fixtures/dto/tracker_connect.json` | One wire DTO for both trackers (`tracker`, `team_id`, `team_name`, `key: Option<String>`, `repository`, `configured`, `config_yaml`). |
| `ops::linear::claim_team` / `TeamClaim` | **collapsed** → `ops::tracker::connect_team` / `TeamConnect` | One public ops entry point dispatching to Linear claim/create and Asana resolve/create; `ops::linear::claim_team_async` remains internal to Linear's claim flow. |
| `ops::linear::team_config` | **collapsed** → `ops::tracker::team_config(TrackerKind, &str)` | Emits canonical `repo.tracker.<provider>.team` YAML for both Linear and Asana. |
| `TrackerKind` (`linear` \| `asana`) | **survives** | Reused directly for CLI `<PROVIDER>` parsing and `TrackerConnectResult.tracker` serialization — no new provider enum. |
| `AsanaTeam` (internal struct in `asana/mod.rs`) | **survives** | Distinct REST payload for `GET /teams/{gid}`, `GET /workspaces/{org}/teams`, and `POST /teams` (`gid`, `name`, `organization`). |
| `AsanaWorkspace` (internal struct in `asana/mod.rs`) | **survives** | Distinct REST payload for `GET /workspaces` (`gid`, `name`, `is_organization`) needed to restrict team listing/creation to Asana organizations (non-org workspaces return HTTP 400 on `/teams`). |
| `LF_TEST_MACHINE_ASANA_URL` (`#[cfg(feature = "test-support")]`) | **survives** | Mirrors `LF_TEST_MACHINE_LINEAR_URL` in `LinearClient::new` so CLI binary tests exercise Asana over loopback HTTP without mocking internal wiring. |
| Asana team description claim marker | **deleted** (not built) | Asana locks `PUT /teams/{gid}` to team admins in many orgs, renders plain-text markers visibly to coworkers, rejects XML comments in `html_description`, and scopes repos by per-repo team project rather than 1:1 team ownership. |
| `--organization` CLI flag for Asana `--create` | **deleted** (not built) | Avoids a tracker-specific flag: `--create <NAME>` uses the account's sole organization and fails clearly listing orgs when multiple exist (directing to create in Asana and pass its GID/URL). |

Migration-only pieces: **none** (no SQLite schema or migration changes; `lf repo tracker claim` is unreleased).

## Source of truth & affected surfaces

- **Canonical repository binding:** `.lf/config.yaml` (`repo.tracker.linear.team` or `repo.tracker.asana.team`, while continuing to read legacy `tracker.*`, `planning.*`, `linear.team` spellings). `.lf/config.yaml` remains strictly read-only to `lf` across all commands (`git_config_stays_byte_unchanged_across_mutating_cli`).
- **Canonical remote team truth:**
  - **Linear:** `ListTeams`, `UpdateTeamDescription` (`<!-- loopflow-repository: owner/repo -->`), `CreateTeam` via `LinearClient`. Requires a Git `origin` (`RepoId::discover`) to write/verify the claim marker.
  - **Asana:**
    - Numeric GID or `https://app.asana.com/...` URL → `GET /teams/{gid}?opt_fields=gid,name,organization.gid,organization.name,permalink_url` (read-only; never creates a team or repository project).
    - Non-numeric team name → `GET /workspaces?opt_fields=gid,name,is_organization`, filter `is_organization == true`, then paginated `GET /workspaces/{org_gid}/teams?opt_fields=...` and exact case-insensitive name match (errors on 0 or >1 matches, listing candidates with org name and GID).
    - `--create <NAME>` → lists organizations; requires exactly 1 organization; checks existing teams in that organization for case-insensitive name collision before calling `POST /teams` with `{"name": name, "organization": org_gid}`.
    - Uses `RepoId::discover` when a Git `origin` exists, falling back to `repository_name(repo)` (matching `ops/tracker.rs`) so an Asana repository without a remote yet can still connect.
- **CLI surface (`rust/loopflow/src/lf/mod.rs`, `rust/loopflow/src/lf/commands/tracker.rs`):**
  - `lf repo tracker connect [<PROVIDER>] [<TEAM> | --create <NAME> [--key <KEY>]] [--json]`
  - `PROVIDER`: optional `linear` or `asana` (parsed with `TrackerKind::parse`).
    - When omitted: inferred from `.lf/config.yaml`; if unconfigured, errors with both `linear` and `asana` examples.
    - When specified while `.lf/config.yaml` binds the other tracker: refuses without contacting the API.
  - `--create <NAME>`:
    - Refuses if `.lf/config.yaml` already binds any tracker team.
    - For Linear: requires `--key <KEY>`.
    - For Asana: rejects `--key <KEY>` (Asana teams have no issue prefix).
  - Plain-text output:
    - Linear: `Connected Linear Team <KEY> (<ID>) for <REPO>.` (+ YAML block when `!configured`).
    - Asana: `Connected Asana team <NAME> (<GID>) for <REPO>.` (+ YAML block when `!configured`).
- **Wire DTO (`--json`):** `TrackerConnectResult` (`#[serde(deny_unknown_fields)]`, zero defaults):
  - `tracker`: `"linear"` | `"asana"`
  - `team_id`: `String` (Linear UUID or normalized numeric Asana GID)
  - `team_name`: `String`
  - `key`: `Option<String>` with `#[serde(deserialize_with = "Option::deserialize")]` (`Some` for Linear, `null` for Asana)
  - `repository`: `String`
  - `configured`: `bool` (true when `.lf/config.yaml` already resolves to this tracker and team)
  - `config_yaml`: `String` (`repo:\n  tracker:\n    <provider>:\n      team: "<team_id>"`)
  - Pinned in `tests/fixtures/dto/tracker_connect.json` (array or pair covering both Linear and Asana, tested for round-trip and required-key rejection in Rust and `swift/LoopflowTests/DTOFixtureTests.swift`).
- **Error & absence states:**
  - Not on plan hub → fails via `require_authority` before network calls.
  - Missing/expired provider credential → `No <Provider> credential found. Run \`doppler run -- lf machine auth login <provider>\`.`
  - Unknown team / 404 → `no Linear Team with ID or key ...` / `no Asana team with GID ...` / `no Asana team named ...` (never creates on typo).
  - Ambiguous Asana team name across orgs → lists matching teams with org name and GID and instructs passing the GID or URL.
  - Asana URL without numeric GID → fails locally before any HTTP call.
  - Non-organization Asana account on `--create` or name lookup with 0 orgs → explains Asana teams require an organization workspace.
  - Multiple Asana organizations on `--create` → lists org names & GIDs and instructs creating in Asana and passing its GID/URL.
- **Documentation & error strings:**
  - `docs/work.md` (`### Linear or Asana (two-way sync)`): one unified setup section for both trackers; remove the separate Asana hand-edit YAML block and "refuses" note.
  - `docs/lf-reference.md`: update `lf repo tracker claim` line to `lf repo tracker connect`.
  - `docs/config.md` (line 454): align tracker config snippet wording with `repo.tracker.<provider>.team` and link to unified setup.
  - `rust/loopflow-execution/src/linear/mod.rs` (`MISSING_TEAM`, `create_team`, `validate_team_claim`) and `ops/linear.rs`: update error hints from `lf repo tracker claim` to `lf repo tracker connect`.
- **Unchanged sibling surfaces:**
  - `lf machine auth login linear|asana` (already symmetric).
  - `lf work link add <work> linear:project|asana:project [<selector>]` (already symmetric).
  - `lf repo tracker` status / `--subscribe` / `--requests` (unchanged).
  - `ops/linear.rs::connect` (test-only legacy Wave helper; still calls internal `claim_team_async`, untouched scope).

## Boundaries & security

- **HTTP timeouts & pagination:** Reuses the shared pooled `http_client()` (5s connect timeout, 15s per-request timeout) and `AsanaClient::pages` (100 items/page). `AsanaClient::request` must route `opt_fields` by endpoint (`/workspaces` → `WORKSPACE_FIELDS`, `/teams` and `/teams/{gid}` and `/workspaces/{gid}/teams` → `TEAM_FIELDS`, `/stories` → `STORY_FIELDS`, `/projects` → `PROJECT_FIELDS`, else `TASK_FIELDS`) so team/workspace calls do not send `TASK_FIELDS`.
- **Path validation:** Before interpolating any team or workspace GID into `/teams/{gid}` or `/workspaces/{gid}/teams`, require non-empty ASCII digits so malformed user input or URLs cannot traverse API paths.
- **Read-only guarantees:** Connecting an existing Asana team sends only `GET` requests (never creates teams or repository projects); `.lf/config.yaml` is never modified on disk by `lf`.
- **Credentials & secrets:** Reuses `resolve_planning_token(Provider::Linear | Provider::Asana)` and `require_authority`; tokens never appear in stdout, stderr, or JSON output.
- **Security review:** `lf security-review` is not needed — no new credential store, auth flow, remote forwarding, server route, or untrusted execution boundary is introduced.

## What goes

Deleted/replaced in the same change:
- `TrackerCommand::Claim` in `rust/loopflow/src/lf/mod.rs` (replaced by `TrackerCommand::Connect`).
- `commands::tracker::claim` in `rust/loopflow/src/lf/commands/tracker.rs` (replaced by `commands::tracker::connect`).
- `LinearTeamClaimResult`, `TeamClaim`, `ops::linear::claim_team`, and `ops::linear::team_config` in `rust/loopflow-execution/src/ops/linear.rs` (replaced by `TrackerConnectResult`, `TeamConnect`, `ops::tracker::connect_team`, and `ops::tracker::team_config`).
- `tests/fixtures/dto/linear_team_claim.json` and the `linearTeamClaimRoundTrips` test in `swift/LoopflowTests/DTOFixtureTests.swift` (replaced by `tests/fixtures/dto/tracker_connect.json` and `trackerConnectRoundTrips`).
- The `"Asana teams do not require claiming"` refusal branch in `ops/linear.rs` and its refusal assertion in `rust/loopflow/tests/machine_credentials.rs`.
- The separate Asana hand-edit YAML block and refusal note in `docs/work.md`.

Explicitly excluded:
- Removing Linear's `<!-- loopflow-repository: ... -->` Team claim marker (belongs to parent LOO-980).
- Making `.lf/config.yaml` writable by `lf` (violates repo-wide read-only invariant).
- Adding `--organization` or Asana-only flags to `lf repo tracker connect`.
- Retiring test-only `ops::linear::connect` / `LinearInitOptions` helpers in `task_planning_tests.rs`.

## Passes

### Pass 1 — Asana team API & unified `ops::tracker::connect_team` (de-risks Asana API + config guards)
- Add `WORKSPACE_FIELDS` / `TEAM_FIELDS` routing to `AsanaClient::request`, add `#[cfg(feature = "test-support")]` `LF_TEST_MACHINE_ASANA_URL` support to `AsanaClient::new`, and add `AsanaClient::for_account`, `resolve_team(selector)` (strict GID/URL vs org-scoped name lookup), and `create_team(name)` (sole-org + duplicate check) in `rust/loopflow-execution/src/asana/mod.rs`.
- Add `name: String` to `linear::TeamBinding` (already returned by `ListTeams`) and update Linear's claim error messages to reference `lf repo tracker connect`.
- Implement `TeamConnect`, `TrackerConnectResult`, `team_config`, and `connect_team` in `rust/loopflow-execution/src/ops/tracker.rs`, replacing `LinearTeamClaimResult` / `TeamClaim` / `ops::linear::claim_team`.
- Unit tests in `asana/mod.rs` and `ops/tracker.rs` covering GID/URL/name lookup, ambiguous/missing teams, non-org and multi-org `--create`, duplicate create refusal, Linear + Asana config conflict guards, and `TrackerConnectResult` fixture round-trips.

### Pass 2 — CLI `lf repo tracker connect`, DTO fixtures, Swift test, and docs
- Replace `TrackerCommand::Claim` with `TrackerCommand::Connect` (`provider`, `team`, `--create`, `--key`) in `rust/loopflow/src/lf/mod.rs` and wire `commands::tracker::connect` in `rust/loopflow/src/lf/commands/tracker.rs` + `rust/loopflow/src/bin/lf.rs`.
- Replace `tests/fixtures/dto/linear_team_claim.json` with `tests/fixtures/dto/tracker_connect.json` (covering both Linear and Asana wire shapes) and update `swift/LoopflowTests/DTOFixtureTests.swift`.
- Expand `rust/loopflow/tests/machine_credentials.rs` (`tracker_connect_*`) to test the real `lf` binary end-to-end for both Linear and Asana (existing by GID/URL/name, `--create`, configured idempotency, conflict/spoke/flag refusals, and `.lf/config.yaml` untouched).
- Update `docs/work.md`, `docs/lf-reference.md`, and `docs/config.md` to present one unified setup path for Linear and Asana with the Asana hand-edit section removed.
- Run focused Rust tests (`loopflow-execution`, `loopflow` CLI/unit tests, `machine_credentials`), `cargo fmt --check`, and `scripts/check_repo_rules.py` / `scripts/check_architecture.py`.
